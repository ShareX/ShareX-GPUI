//! Gives back the memory ShareX doesn't use while it waits in the tray (Windows, `sys::trim_working_set`). Measured on
//! Windows, a release build started silent sat at 13.4 MB private working set, and at 19.6 MB once its main window had
//! been opened and hidden again; a trim takes it to about 1 MB, and the pages it touches while idle bring it back to
//! about 4.5 MB. Opening the main window after a trim showed no measurable delay (27 ms with or without).
//!
//! The trim runs [`IDLE_DELAY`] after ShareX last went idle: after it started without a window, a window closed, the
//! main window hid in the tray, or the last task finished. A window shown, a task running or a recording when the time
//! comes skips it; the next close schedules it again.
//!
//! A debug build never trims ([`ENABLED`]): its numbers aren't the ones a user sees, and a trimmed debug build pays
//! for every page it touches again while someone is testing or debugging it.

use std::time::Duration;

use gpui::{App, Global, Subscription};

/// Trims only in a release build of a system that takes the pages back ([`crate::sys::TRIMS_WORKING_SET`]).
const ENABLED: bool = crate::sys::TRIMS_WORKING_SET && !cfg!(debug_assertions);

/// Long enough that a window closed and opened again, or a capture right after a close, doesn't pay for the pages
/// coming back.
const IDLE_DELAY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct IdleTrim {
    /// Bumped by every [`schedule`], so only the last one trims.
    generation: u64,
    _window_closed: Option<Subscription>,
}

impl Global for IdleTrim {}

/// Schedules a trim now and after every window that closes. Called once ShareX has started.
pub fn init(cx: &mut App) {
    if !ENABLED {
        return;
    }
    let subscription = cx.on_window_closed(|cx, _| schedule(cx));
    cx.default_global::<IdleTrim>()._window_closed = Some(subscription);
    schedule(cx);
}

/// Trims the working set [`IDLE_DELAY`] from now, if ShareX is still idle then and nothing scheduled another trim since.
pub fn schedule(cx: &mut App) {
    if !ENABLED {
        return;
    }
    let state = cx.default_global::<IdleTrim>();
    state.generation += 1;
    let generation = state.generation;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(IDLE_DELAY).await;
        cx.update(|cx| {
            let current = cx.try_global::<IdleTrim>().map_or(0, |s| s.generation);
            let busy = crate::tasks::any_busy(cx) || crate::screen_recording::manager::is_recording_active(cx);
            if should_trim(generation, current, busy, crate::sys::has_visible_window) {
                cx.background_executor().spawn(async { crate::sys::trim_working_set() }).detach();
            }
        });
    })
    .detach();
}

/// Only the last scheduled trim runs, and only while ShareX has nothing running and no window shown. The window check
/// asks the system, so it comes last.
fn should_trim(scheduled: u64, current: u64, busy: bool, has_visible_window: impl FnOnce() -> bool) -> bool {
    scheduled == current && !busy && !has_visible_window()
}

#[cfg(test)]
mod tests {
    use super::should_trim;

    #[test]
    fn only_the_last_idle_schedule_trims() {
        assert!(should_trim(3, 3, false, || false));
        // A later close scheduled another trim, which runs instead.
        assert!(!should_trim(2, 3, false, || false));
        // A task, a recording or a shown window keeps the pages.
        assert!(!should_trim(3, 3, true, || false));
        assert!(!should_trim(3, 3, false, || true));
        // The windows aren't asked about when the answer is already no.
        assert!(!should_trim(2, 3, false, || unreachable!()));
        assert!(!should_trim(3, 3, true, || unreachable!()));
    }
}
