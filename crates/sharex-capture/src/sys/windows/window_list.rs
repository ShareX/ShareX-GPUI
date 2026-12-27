//! Window detection on Windows, following `WindowsRectangleList` of ShareX: visible, uncloaked top-level windows
//! in z-order, each preceded by its client area when that differs from the window, and optionally its child
//! controls clipped to the window. ShareX's own windows are listed too: ShareX skips only the Region Capture
//! window, which here is not open yet when the list is made.

use super::wide;
use crate::{PixelRect, WindowInfo, WindowKind};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetClientRect, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

struct State {
    out: Vec<WindowInfo>,
    include_controls: bool,
}

fn rect(r: RECT) -> PixelRect {
    PixelRect { x: r.left, y: r.top, width: (r.right - r.left).max(0) as u32, height: (r.bottom - r.top).max(0) as u32 }
}

fn text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// Whether DWM hides the window although it counts as visible (another virtual desktop, a suspended app).
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut _, 4) };
    cloaked != 0
}

/// `CaptureHelpers.GetWindowRectangle`: the DWM frame bounds (without invisible resize borders).
fn window_rect(hwnd: HWND) -> PixelRect {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32)
    } == 0;
    if !ok || r.right <= r.left {
        unsafe { GetWindowRect(hwnd, &mut r) };
    }
    rect(r)
}

fn client_rect(hwnd: HWND) -> Option<PixelRect> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetClientRect(hwnd, &mut r) } == 0 {
        return None;
    }
    let mut p = POINT { x: 0, y: 0 };
    unsafe { ClientToScreen(hwnd, &mut p) };
    Some(rect(r).offset(p.x, p.y)).filter(|r| r.width > 0 && r.height > 0)
}

/// `IsSameAsWindowRectangle`: within 8px of the window on every side (a thin border, not a title bar).
fn same_as_window(client: &PixelRect, window: &PixelRect) -> bool {
    const TOLERANCE: i32 = 8;
    match client.intersect(window) {
        Some(v) => v.x - window.x <= TOLERANCE && v.y - window.y <= TOLERANCE && window.right() - v.right() <= TOLERANCE && window.bottom() - v.bottom() <= TOLERANCE,
        None => false,
    }
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam as *mut State) };
    if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return 1;
    }
    if is_cloaked(hwnd) {
        return 1;
    }
    let class = class_name(hwnd);
    if class.eq_ignore_ascii_case("CEF-OSC-WIDGET") {
        return 1;
    }
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if ex_style & WS_EX_TOOLWINDOW != 0 && ex_style & WS_EX_NOACTIVATE != 0 {
        return 1;
    }
    // Clicks go through it to the window under it, so that is the one the pointer is on: a watermark or screen
    // protection over the whole screen would hide every other window.
    if ex_style & WS_EX_TRANSPARENT != 0 && ex_style & WS_EX_LAYERED != 0 {
        return 1;
    }
    let window_pid = pid(hwnd);
    let bounds = window_rect(hwnd);
    if bounds.width == 0 || bounds.height == 0 {
        return 1;
    }
    let title = text(hwnd);

    if state.include_controls {
        let mut controls = ControlState { clip: bounds, out: Vec::new(), pid: window_pid };
        unsafe { EnumChildWindows(hwnd, Some(enum_control), &mut controls as *mut ControlState as LPARAM) };
        // A control hidden inside a rectangle found before it is not reachable (`GetWindowInfoList`).
        for c in controls.out {
            if !state.out.iter().any(|w| w.bounds.contains_rect(&c.bounds)) {
                state.out.push(c);
            }
        }
    }
    if let Some(client) = client_rect(hwnd)
        && !same_as_window(&client, &bounds)
    {
        state.out.push(WindowInfo { title: title.clone(), app_name: String::new(), pid: window_pid, bounds: client, handle: hwnd as u64, kind: WindowKind::ClientArea });
    }
    state.out.push(WindowInfo { title, app_name: String::new(), pid: window_pid, bounds, handle: hwnd as u64, kind: WindowKind::Window });
    1
}

struct ControlState {
    clip: PixelRect,
    out: Vec<WindowInfo>,
    pid: u32,
}

unsafe extern "system" fn enum_control(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam as *mut ControlState) };
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(hwnd, &mut r) };
    if let Some(bounds) = rect(r).intersect(&state.clip) {
        state.out.push(WindowInfo { title: text(hwnd), app_name: String::new(), pid: state.pid, bounds, handle: hwnd as u64, kind: WindowKind::Control });
    }
    1
}

/// Window and control rectangles under which the pointer can select, topmost first.
pub fn window_rectangles(include_controls: bool) -> Vec<WindowInfo> {
    let mut state = State { out: Vec::new(), include_controls };
    unsafe { EnumWindows(Some(enum_window), &mut state as *mut State as LPARAM) };
    state.out
}

/// The executable name of a process without extension (`Process.ProcessName`).
pub fn process_name(pid: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(handle);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// The foreground window (`GetForegroundWindow`) with its frame bounds and client area.
pub fn foreground_window() -> Option<(WindowInfo, PixelRect)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    window_info(unsafe { GetForegroundWindow() } as u64)
}

/// The pointer position in desktop pixels.
pub fn cursor_position() -> Option<(i32, i32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

/// The mouse buttons that are down: 1 the left, 2 the right, 4 the middle one, as they are on the mouse.
pub fn pressed_buttons() -> u8 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    let down = |key: u16| u8::from((unsafe { GetAsyncKeyState(i32::from(key)) } as u16 & 0x8000) != 0);
    down(VK_LBUTTON) | down(VK_RBUTTON) << 1 | down(VK_MBUTTON) << 2
}

/// Moves the pointer to a desktop pixel (`CaptureHelpers.SetCursorPosition`).
pub fn set_cursor_position(x: i32, y: i32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;
    unsafe { SetCursorPos(x, y) != 0 }
}

/// A window's frame bounds and client area by its handle, `None` when it is gone.
pub fn window_info(handle: u64) -> Option<(WindowInfo, PixelRect)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    let hwnd = handle as HWND;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return None;
    }
    let bounds = window_rect(hwnd);
    let client = client_rect(hwnd).unwrap_or(bounds);
    let window_pid = pid(hwnd);
    Some((WindowInfo { title: text(hwnd), app_name: process_name(window_pid), pid: window_pid, bounds, handle, kind: WindowKind::Window }, client))
}

/// Whether a window is there, visible and not minimized.
pub fn is_shown(handle: u64) -> bool {
    let hwnd = handle as HWND;
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

/// `NativeMethods.SetTaskbarVisibilityIfIntersect(false, rect)`: hides the taskbar (`Shell_TrayWnd`) when it overlaps
/// `rect`. Whether it was hidden, for [`show_taskbar`] afterwards.
pub fn hide_taskbar_if_intersects(rect: PixelRect) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_HIDE};
    let class = wide("Shell_TrayWnd");
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        return false;
    }
    let mut r: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 || rect.intersect(&self::rect(r)).is_none() {
        return false;
    }
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    true
}

/// `NativeMethods.SetTaskbarVisibility(true)`.
pub fn show_taskbar() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_SHOW};
    let class = wide("Shell_TrayWnd");
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if !hwnd.is_null() {
        unsafe { ShowWindow(hwnd, SW_SHOW) };
    }
}

/// `NativeMethods.SearchWindow`: the window titled exactly `title` (`FindWindow`), else the first visible top-level
/// window in z-order whose title contains it, ignoring case. ShareX looks through the processes' main windows in
/// process order instead, so with several matches it can pick another one.
pub fn find_window(title: &str) -> Option<u64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let wide_title = wide(title);
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide_title.as_ptr()) };
    if !hwnd.is_null() {
        return Some(hwnd as u64);
    }
    let needle = title.to_lowercase();
    // Minimized windows count: the capture restores them.
    visible_windows().into_iter().find(|w| w.title.to_lowercase().contains(&needle)).map(|w| w.handle)
}

/// `WindowInfo.IsMinimized`, `Restore`, `IsActive` and `Activate`: restores a minimized window and brings it to the
/// front. Returns (was minimized, was active).
pub fn restore_and_activate(handle: u64) -> (bool, bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    let hwnd = handle as HWND;
    unsafe {
        let minimized = IsIconic(hwnd) != 0;
        if minimized {
            ShowWindow(hwnd, SW_RESTORE);
        }
        let active = GetForegroundWindow() == hwnd;
        if !active {
            SetForegroundWindow(hwnd);
        }
        (minimized, active)
    }
}

/// `MakeActiveWindowTopMost`: turns the foreground window's topmost state over (`WindowInfo.TopMost`). Returns whether
/// there was a window.
pub fn toggle_foreground_topmost() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        WS_EX_TOPMOST,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let topmost = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        let after = if topmost { HWND_NOTOPMOST } else { HWND_TOPMOST };
        SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) != 0
    }
}

unsafe extern "system" fn enum_visible(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lparam as *mut Vec<WindowInfo>) };
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    let title = text(hwnd);
    let class = class_name(hwnd);
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(hwnd, &mut r) };
    let bounds = rect(r);
    if is_cloaked(hwnd) || title.is_empty() || class.eq_ignore_ascii_case("Progman") || class.eq_ignore_ascii_case("Button") || bounds.width == 0 || bounds.height == 0 {
        return 1;
    }
    out.push(WindowInfo { title, app_name: String::new(), pid: pid(hwnd), bounds, handle: hwnd as u64, kind: WindowKind::Window });
    1
}

/// `WindowsList.GetVisibleWindowsList`: visible, uncloaked top-level windows with a title, in z-order, minimized ones
/// and ShareX's own included, without the desktop (`Progman`) and `Button` windows.
pub fn visible_windows() -> Vec<WindowInfo> {
    let mut out: Vec<WindowInfo> = Vec::new();
    unsafe { EnumWindows(Some(enum_visible), &mut out as *mut Vec<WindowInfo> as LPARAM) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOWNOACTIVATE, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
    };

    /// A visible window of this process far off every monitor, so nothing on the desktop flashes or loses focus.
    struct OwnWindow(HWND);

    impl OwnWindow {
        fn open() -> Self {
            Self::with_style(WS_EX_NOACTIVATE)
        }

        fn with_style(ex_style: u32) -> Self {
            let class = wide("STATIC");
            let title = wide("sharex-capture own window test");
            let hwnd = unsafe {
                CreateWindowExW(ex_style, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, -20000, -20000, 300, 200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
            };
            assert!(!hwnd.is_null(), "CreateWindowExW failed");
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            OwnWindow(hwnd)
        }
    }

    impl Drop for OwnWindow {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn sharex_own_windows_can_be_selected() {
        let own = OwnWindow::open();
        let list = window_rectangles(false);
        let found = list.iter().find(|w| w.handle == own.0 as u64).expect("ShareX's own window is in the list");
        assert_eq!(found.pid, std::process::id());
        assert_eq!(found.title, "sharex-capture own window test");
    }

    #[test]
    fn a_window_that_clicks_go_through_cannot_be_selected() {
        let overlay = OwnWindow::with_style(WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT);
        let layered = OwnWindow::with_style(WS_EX_NOACTIVATE | WS_EX_LAYERED);
        let list = window_rectangles(false);
        let listed = |w: &OwnWindow| list.iter().any(|l| l.handle == w.0 as u64);
        assert!(!listed(&overlay) && listed(&layered));
    }
}
