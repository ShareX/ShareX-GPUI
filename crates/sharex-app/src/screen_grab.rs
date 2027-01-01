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
    let work = sharex_ui::large_stack::spawn("screen-grab", move || {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        grab()
    });
    cx.spawn(async move |cx| {
        let grabbed = work.await.unwrap_or_else(|e| Err(e.into()));
        cx.update(|cx| then(grabbed, cx));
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
