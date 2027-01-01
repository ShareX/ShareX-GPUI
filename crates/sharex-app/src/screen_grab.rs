//! Reading the screen without freezing the app.
//!
//! On Windows, macOS and X11 a capture takes milliseconds and runs right where it was asked for. On Wayland it may go
//! through the desktop portal, which takes a second or more on GNOME and can wait for the user's answer, so there it
//! runs on a thread of its own and the app goes on once it has the picture.

use gpui::App;
use std::sync::{Mutex, PoisonError};

/// One capture at a time, in the order they were asked for as far as the lock keeps it: the portal turns a second
/// request away while one is out.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The captures on their way, from the request until their `then` has run.
#[derive(Default)]
struct Pending {
    count: usize,
    /// What [`after_pending`] put off until there are none.
    put_off: Option<fn(&mut App)>,
}

impl gpui::Global for Pending {}

/// Whether a capture is on its way. Never where a capture can't wait.
pub(crate) fn pending(cx: &App) -> bool {
    cx.try_global::<Pending>().is_some_and(|p| p.count > 0)
}

/// Puts `what` off until no capture is on its way, and says whether it did; with none on its way it is left to the
/// caller. What was put off runs once, however often it was asked for.
pub(crate) fn after_pending(cx: &mut App, what: fn(&mut App)) -> bool {
    let waits = pending(cx);
    if waits {
        cx.global_mut::<Pending>().put_off = Some(what);
    }
    waits
}

/// Runs `grab` and hands what it got to `then` on the UI thread: before this returns where a capture can't wait
/// ([`sharex_capture::capture_may_wait`]), later where it can.
pub(crate) fn grab<T: Send + 'static>(
    cx: &mut App,
    grab: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    then: impl FnOnce(anyhow::Result<T>, &mut App) + 'static,
) {
    grab_on(sharex_capture::capture_may_wait(), cx, grab, then);
}

fn grab_on<T: Send + 'static>(
    own_thread: bool,
    cx: &mut App,
    grab: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    then: impl FnOnce(anyhow::Result<T>, &mut App) + 'static,
) {
    if !own_thread {
        let grabbed = grab();
        return then(grabbed, cx);
    }
    cx.default_global::<Pending>().count += 1;
    let work = sharex_ui::large_stack::spawn("screen-grab", move || {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        grab()
    });
    cx.spawn(async move |cx| {
        let grabbed = work.await.unwrap_or_else(|e| Err(e.into()));
        cx.update(|cx| {
            then(grabbed, cx);
            let pending = cx.default_global::<Pending>();
            pending.count -= 1;
            if pending.count == 0
                && let Some(put_off) = pending.put_off.take()
            {
                put_off(cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc;

    #[gpui::test]
    fn a_capture_that_cant_wait_is_done_on_return(cx: &mut TestAppContext) {
        let got = Rc::new(RefCell::new(None));
        let seen = got.clone();
        cx.update(|cx| {
            grab_on(false, cx, || Ok(std::thread::current().id()), move |id, _| *seen.borrow_mut() = id.ok());
            assert_eq!(*got.borrow(), Some(std::thread::current().id()));
        });
    }

    #[gpui::test]
    async fn the_app_goes_on_while_a_capture_waits(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (answer, portal) = mpsc::channel();
        let (done, finished) = async_channel::bounded(1);
        // Were the capture made here, this would never return: its answer comes after it.
        cx.update(|cx| grab_on(true, cx, move || Ok(portal.recv()?), move |got, _| done.try_send(got.ok()).unwrap()));
        assert!(finished.is_empty());
        answer.send(7).unwrap();
        assert_eq!(finished.recv().await.unwrap(), Some(7));
    }

    #[derive(Default)]
    struct Ran(usize);
    impl gpui::Global for Ran {}

    #[gpui::test]
    async fn what_is_put_off_runs_once_after_the_last_capture(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        fn ran(cx: &mut App) {
            assert!(!pending(cx));
            cx.default_global::<Ran>().0 += 1;
        }
        // The last one fails: nothing else would come to run what was put off.
        for last_works in [true, false] {
            cx.update(|cx| cx.set_global(Ran(0)));
            assert!(!cx.update(|cx| after_pending(cx, ran)), "nothing to wait for");
            let (done, finished) = async_channel::bounded(2);
            let mut answers = Vec::new();
            for _ in 0..2 {
                let (answer, portal) = mpsc::channel::<bool>();
                answers.push(answer);
                let done = done.clone();
                let grab = move || if portal.recv()? { Ok(()) } else { anyhow::bail!("refused") };
                cx.update(|cx| grab_on(true, cx, grab, move |_, _| done.try_send(()).unwrap()));
            }
            cx.update(|cx| assert!(after_pending(cx, ran) && after_pending(cx, ran)));
            // Either may hold the lock first, so both are answered and the order is left open.
            answers[0].send(true).unwrap();
            answers[1].send(last_works).unwrap();
            finished.recv().await.unwrap();
            finished.recv().await.unwrap();
            cx.run_until_parked();
            cx.update(|cx| assert_eq!((cx.global::<Ran>().0, pending(cx)), (1, false)));
        }
    }

    #[gpui::test]
    async fn a_failure_and_a_panic_both_come_back(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (done, finished) = async_channel::bounded(2);
        let first = done.clone();
        cx.update(|cx| grab_on::<()>(true, cx, || anyhow::bail!("refused"), move |got, _| first.try_send(got.is_err()).unwrap()));
        assert!(finished.recv().await.unwrap());
        cx.update(|cx| grab_on::<()>(true, cx, || panic!("a test's panic"), move |got, _| done.try_send(got.is_err()).unwrap()));
        assert!(finished.recv().await.unwrap());
    }
}
