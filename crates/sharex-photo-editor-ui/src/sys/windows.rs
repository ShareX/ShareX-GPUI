//! Windows: the window states GPUI has no call for (its zoom only maximizes).

use windows_sys::Win32::UI::WindowsAndMessaging::{IsZoomed, ShowWindow, SW_RESTORE};

fn hwnd(window: &gpui::Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    let handle = sharex_ui::native::native_handle(window);
    (handle != 0).then_some(handle as windows_sys::Win32::Foundation::HWND)
}

/// Gives a maximized window its normal size and place back (`WindowState.Normal`).
pub fn restore(window: &mut gpui::Window) {
    let Some(h) = hwnd(window) else { return };
    // SAFETY: `h` is this window's own handle.
    unsafe {
        if IsZoomed(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
    }
}
