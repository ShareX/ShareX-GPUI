//! Borderless window: the window calls of `BorderlessWindowManager`. `cfg(target_os)` picks the backend; ShareX has
//! them on Windows only.

use crate::borderless_window::Backend;
use crate::inspect_window::Handle;

#[cfg(target_os = "windows")]
pub fn backend() -> Option<&'static dyn Backend> {
    static WIN32: windows::Win32 = windows::Win32;
    Some(&WIN32)
}

#[cfg(not(target_os = "windows"))]
pub fn backend() -> Option<&'static dyn Backend> {
    None
}

#[cfg(target_os = "windows")]
pub fn foreground_window() -> Handle {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as Handle }
}

#[cfg(not(target_os = "windows"))]
pub fn foreground_window() -> Handle {
    0
}

#[cfg(target_os = "windows")]
mod windows {
    use crate::borderless_window::Backend;
    use crate::inspect_window::{Handle, Rect};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowLongPtrW, GetWindowRect, IsIconic, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE,
        SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE,
    };

    pub struct Win32;

    fn hwnd(h: Handle) -> HWND {
        h as HWND
    }

    fn rect(r: RECT) -> Rect {
        Rect { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }
    }

    impl Backend for Win32 {
        fn is_minimized(&self, h: Handle) -> bool {
            unsafe { IsIconic(hwnd(h)) != 0 }
        }

        fn restore(&self, h: Handle) {
            unsafe { ShowWindow(hwnd(h), SW_RESTORE) };
        }

        fn styles(&self, h: Handle) -> (u32, u32) {
            unsafe { (GetWindowLongPtrW(hwnd(h), GWL_STYLE) as u32, GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32) }
        }

        fn set_styles(&self, h: Handle, style: u32, ex_style: u32) {
            unsafe {
                SetWindowLongPtrW(hwnd(h), GWL_STYLE, style as isize);
                SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex_style as isize);
            }
        }

        fn window_rect(&self, h: Handle) -> Rect {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe { GetWindowRect(hwnd(h), &mut r) };
            rect(r)
        }

        fn monitor_rect(&self, h: Handle, working_area: bool) -> Rect {
            let monitor = unsafe { MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST) };
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..unsafe { std::mem::zeroed() } };
            if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
                return Rect::default();
            }
            rect(if working_area { info.rcWork } else { info.rcMonitor })
        }

        fn set_window_pos(&self, h: Handle, r: Option<Rect>) -> anyhow::Result<()> {
            let mut flags = SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_NOZORDER;
            let r = r.unwrap_or_else(|| {
                flags |= SWP_NOMOVE | SWP_NOSIZE;
                Rect::default()
            });
            if unsafe { SetWindowPos(hwnd(h), std::ptr::null_mut(), r.x, r.y, r.width, r.height, flags) } == 0 {
                anyhow::bail!("{}", std::io::Error::last_os_error());
            }
            Ok(())
        }

        fn search_window(&self, title: &str) -> Handle {
            let wide = crate::sys::windows::wide(title);
            let found = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
            if !found.is_null() {
                return found as Handle;
            }
            // `Process.MainWindowTitle.Contains(title, InvariantCultureIgnoreCase)`: the visible windows' titles.
            let needle = title.to_lowercase();
            crate::inspect_window::visible_windows(0).into_iter().find(|w| w.title.to_lowercase().contains(&needle)).map_or(0, |w| w.handle)
        }
    }
}
