//! Windows that open without DWM's open animation (`DWMWA_TRANSITIONS_FORCEDISABLED`, as ShareX's
//! `RegionCaptureWindow` does). GPUI shows a window as it opens, before the caller can see its handle, so a hook on this
//! thread's window messages sets the attribute when the window is created, before it is first shown.

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetWindowLongW, IsWindowVisible, SetWindowsHookExW, UnhookWindowsHookEx, CWPSTRUCT, GWL_STYLE, HC_ACTION, HHOOK,
    WH_CALLWNDPROC, WM_CREATE, WM_SHOWWINDOW, WS_CHILD,
};

/// Turns off the open, close and minimize animations of one window.
fn disable_transitions(hwnd: HWND) -> bool {
    let on: i32 = 1;
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, &on as *const i32 as _, size_of::<i32>() as u32) >= 0 }
}

/// `WH_CALLWNDPROC`: sees `WM_CREATE` and `WM_SHOWWINDOW` before the window procedure, while the window is still
/// hidden. Setting the attribute twice is harmless.
unsafe extern "system" fn on_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam != 0 {
        let _ = sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let message = unsafe { &*(lparam as *const CWPSTRUCT) };
            if (message.message == WM_CREATE || (message.message == WM_SHOWWINDOW && message.wParam != 0))
                && (unsafe { GetWindowLongW(message.hwnd, GWL_STYLE) } as u32 & WS_CHILD) == 0
            {
                let visible = unsafe { IsWindowVisible(message.hwnd) } != 0;
                let ok = disable_transitions(message.hwnd);
                if message.message == WM_CREATE {
                    crate::profile::mark_with(|| format!("window: open animation disabled (ok: {ok}, already visible: {visible})"));
                }
            }
        }));
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// The hook, installed for this thread until it is dropped: every window created here meanwhile opens without
/// animation.
pub(crate) struct OpenAnimationOff(HHOOK);

impl Drop for OpenAnimationOff {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { UnhookWindowsHookEx(self.0) };
        }
    }
}

pub(crate) fn open_animation_off() -> OpenAnimationOff {
    OpenAnimationOff(unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(on_message), std::ptr::null_mut(), GetCurrentThreadId()) })
}
