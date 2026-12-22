//! Bringing the windows a tray menu item opened to the front on macOS.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Activates the `opened` windows that are shown in the usual way, and makes ShareX the active app
/// (`Window.Activate`): the tray icon and its menu don't activate ShareX, and macOS leaves a window ordered in for an
/// app that isn't active behind the active app's, without the keyboard. A window that is hidden, minimized or can't
/// take the keyboard is left as it is, and ShareX isn't activated for it. (One opened without the focus never gets
/// here: Scrolling capture's isn't minimized yet when the menu closes, and GPUI's activation would bring it back over
/// the window to pick.)
pub(crate) fn bring_opened_windows_forward(opened: &[gpui::AnyWindowHandle], cx: &mut gpui::App) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let shown: Vec<_> = opened
        .iter()
        .copied()
        .filter(|w| w.update(cx, |_, window, _| ns_window(window, mtm).is_some_and(|w| is_shown(&w))).unwrap_or(false))
        .collect();
    if shown.is_empty() {
        return;
    }
    for window in shown {
        let _ = window.update(cx, |_, window, _| window.activate_window());
    }
    super::bring_app_forward(cx);
}

fn is_shown(window: &NSWindow) -> bool {
    window.isVisible() && !window.isMiniaturized() && window.canBecomeKeyWindow()
}

/// The `NSWindow` of a GPUI window.
pub(super) fn ns_window(window: &gpui::Window, _mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    // `Window` has a `window_handle` of its own (GPUI's handle), so the trait's is named.
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: `_mtm` proves this runs on the AppKit main thread, and `handle.ns_view` comes from GPUI's live `Window`
    // borrow for the duration of this call; it is only borrowed to retain its owning `NSWindow`.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

/// Leaves `window` out of native recordings (`sharex_record::sys::macos`), instead of the one named before: only the
/// recording window asks for it, and a closed one's number means nothing any more.
pub fn exclude_from_capture(window: &gpui::Window) {
    use sharex_record::sys::macos::ExcludedWindowGuard;
    static EXCLUDED: std::sync::Mutex<Option<ExcludedWindowGuard>> = std::sync::Mutex::new(None);
    let Some(number) = MainThreadMarker::new().and_then(|mtm| ns_window(window, mtm)).map(|w| w.windowNumber()) else { return };
    let mut excluded = EXCLUDED.lock().unwrap_or_else(|e| e.into_inner());
    // The old guard goes first, or it would take the same window's number out again.
    *excluded = None;
    *excluded = u64::try_from(number).ok().map(ExcludedWindowGuard::new);
}
