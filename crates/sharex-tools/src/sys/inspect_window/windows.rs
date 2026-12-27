//! Inspect window on Windows: `InspectWindowService` and the parts of `WindowInfo` and `NativeMethods` it uses.

use crate::inspect_window::{Handle, ListedWindow, Rect, WindowDetails};
use image::RgbaImage;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Globalization::{CompareStringEx, CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, NORM_IGNORECASE, NORM_LINGUISTIC_CASING};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HBITMAP,
};
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassLongPtrW, GetClassNameW, GetClientRect, GetIconInfo, GetLayeredWindowAttributes, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SendMessageTimeoutW, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, WindowFromPoint, GA_ROOT, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, GWL_STYLE, HICON, HWND_NOTOPMOST,
    HWND_TOPMOST, ICONINFO, ICON_BIG, ICON_SMALL, ICON_SMALL2, LWA_ALPHA, SMTO_ABORTIFHUNG, SWP_NOMOVE, SWP_NOSIZE, WM_GETICON,
    WM_QUERYDRAGICON, WS_EX_LAYERED, WS_EX_TOPMOST,
};

fn hwnd(handle: Handle) -> HWND {
    handle as HWND
}

/// `NativeMethods.GetWindowText`.
fn text(h: HWND) -> String {
    let length = unsafe { GetWindowTextLengthW(h) };
    if length <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; length as usize + 1];
    let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// `NativeMethods.GetClassName` (class names are at most 256 characters).
fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 257];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_id(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    pid
}

/// The full path of a process's executable (`Process.MainModule.FileName`).
fn process_path(pid: u32) -> Option<std::path::PathBuf> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]).into())
    }
}

fn rect(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

/// `CaptureHelpers.GetWindowRectangle`: the DWM frame bounds, else `GetWindowRect`.
fn window_rectangle(h: HWND) -> Rect {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32) } == 0;
    if ok && !rect(r).is_empty() {
        return rect(r);
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(h, &mut r) };
    rect(r)
}

/// `NativeMethods.GetClientRect`: the client area moved to desktop pixels.
fn client_rectangle(h: HWND) -> Rect {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(h, &mut r) };
    let mut p = POINT { x: r.left, y: r.top };
    unsafe { ClientToScreen(h, &mut p) };
    Rect { x: p.x, y: p.y, width: r.right - r.left, height: r.bottom - r.top }
}

fn is_cloaked(h: HWND) -> bool {
    let mut cloaked = 0u32;
    let ok = unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut _, 4) } == 0;
    ok && cloaked != 0
}

fn style(h: HWND) -> u32 {
    unsafe { GetWindowLongPtrW(h, GWL_STYLE) as u32 }
}

fn ex_style(h: HWND) -> u32 {
    unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 }
}

/// `WindowInfo.Opacity`: the layered window's alpha, 255 when it is not layered or has no alpha set.
fn opacity(h: HWND) -> u8 {
    if ex_style(h) & WS_EX_LAYERED == 0 {
        return 255;
    }
    let mut alpha = 255u8;
    let ok = unsafe { GetLayeredWindowAttributes(h, std::ptr::null_mut(), &mut alpha, std::ptr::null_mut()) } != 0;
    if ok { alpha } else { 255 }
}

/// `IgnoredClasses`.
const IGNORED_CLASSES: [&str; 2] = ["Progman", "Button"];

struct ListState {
    ignored: Handle,
    out: Vec<ListedWindow>,
}

unsafe extern "system" fn enum_window(h: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam as *mut ListState) };
    let handle = h as Handle;
    if handle == state.ignored {
        return 1;
    }
    let title = text(h);
    let r = window_rectangle(h);
    let class = class_name(h);
    if unsafe { IsWindowVisible(h) } != 0
        && !is_cloaked(h)
        && !title.trim().is_empty()
        && r.width > 0
        && r.height > 0
        && !IGNORED_CLASSES.iter().any(|c| c.eq_ignore_ascii_case(&class))
    {
        let process_name = process_path(process_id(h)).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
        state.out.push(ListedWindow { handle, title, process_name, icon: icon(handle) });
    }
    1
}

pub fn visible_windows(ignored: Handle) -> Vec<ListedWindow> {
    let mut state = ListState { ignored, out: Vec::new() };
    unsafe { EnumWindows(Some(enum_window), &mut state as *mut ListState as LPARAM) };
    let mut windows = state.out;
    windows.sort_by(|a, b| compare_text(&a.title, &b.title));
    windows
}

/// `StringComparer.CurrentCultureIgnoreCase`: compares in the user's locale, ignoring case.
fn compare_text(a: &str, b: &str) -> std::cmp::Ordering {
    let (a16, b16): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
    let result = unsafe {
        CompareStringEx(
            std::ptr::null(),
            // The flags .NET passes for `CompareOptions.IgnoreCase` (`CompareInfo.Nls.cs`).
            NORM_IGNORECASE | NORM_LINGUISTIC_CASING,
            a16.as_ptr(),
            a16.len() as i32,
            b16.as_ptr(),
            b16.len() as i32,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    match result {
        CSTR_LESS_THAN => std::cmp::Ordering::Less,
        CSTR_GREATER_THAN => std::cmp::Ordering::Greater,
        CSTR_EQUAL => std::cmp::Ordering::Equal,
        _ => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

/// `ignored` (the Inspect window) is hidden while picking, so `WindowFromPoint` never finds it.
pub fn window_at_point(x: i32, y: i32, top_level: bool, _ignored: Handle) -> Handle {
    let h = unsafe { WindowFromPoint(POINT { x, y }) };
    if top_level && !h.is_null() { unsafe { GetAncestor(h, GA_ROOT) as Handle } } else { h as Handle }
}

pub fn details(handle: Handle) -> WindowDetails {
    let h = hwnd(handle);
    let pid = process_id(h);
    let path = process_path(pid);
    let ex_style = ex_style(h);
    WindowDetails {
        handle,
        title: text(h),
        class_name: class_name(h),
        process_name: path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        process_file_name: path.as_ref().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        process_id: (pid != 0).then_some(pid),
        rectangle: window_rectangle(h),
        client_rectangle: client_rectangle(h),
        style: style(h),
        ex_style,
        top_most: ex_style & WS_EX_TOPMOST != 0,
        opacity: opacity(h),
        ..Default::default()
    }
}

pub fn set_top_most(handle: Handle, top_most: bool) -> anyhow::Result<()> {
    let after = if top_most { HWND_TOPMOST } else { HWND_NOTOPMOST };
    if unsafe { SetWindowPos(hwnd(handle), after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE) } == 0 {
        anyhow::bail!("SetWindowPos failed: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn set_opacity(handle: Handle, alpha: u8) -> anyhow::Result<()> {
    let h = hwnd(handle);
    let ex = ex_style(h);
    if alpha < 255 {
        unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as isize) };
        if unsafe { SetLayeredWindowAttributes(h, 0, alpha, LWA_ALPHA) } == 0 {
            anyhow::bail!("SetLayeredWindowAttributes failed: {}", std::io::Error::last_os_error());
        }
    } else {
        unsafe { SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !WS_EX_LAYERED) as isize) };
    }
    Ok(())
}

fn send_icon_message(h: HWND, message: u32, wparam: u32) -> HICON {
    let mut result = 0usize;
    unsafe { SendMessageTimeoutW(h, message, wparam as usize, 0, SMTO_ABORTIFHUNG, 1000, &mut result) };
    result as HICON
}

/// `GetSmallApplicationIcon` ?? `GetBigApplicationIcon`.
fn application_icon(h: HWND) -> HICON {
    let class_icon = |index| unsafe { GetClassLongPtrW(h, index) as HICON };
    // Tried in order until one gives an icon.
    let sources: [&dyn Fn() -> HICON; 6] = [
        &|| send_icon_message(h, WM_GETICON, ICON_SMALL2),
        &|| send_icon_message(h, WM_GETICON, ICON_SMALL),
        &|| class_icon(GCLP_HICONSM),
        &|| send_icon_message(h, WM_QUERYDRAGICON, 0),
        &|| send_icon_message(h, WM_GETICON, ICON_BIG),
        &|| class_icon(GCLP_HICON),
    ];
    sources.iter().map(|f| f()).find(|i| !i.is_null()).unwrap_or(std::ptr::null_mut())
}

pub fn icon(handle: Handle) -> Option<RgbaImage> {
    let icon = application_icon(hwnd(handle));
    if icon.is_null() { None } else { icon_to_rgba(icon) }
}

/// The 32-bit pixels of a bitmap, top row first, as BGRA.
fn bitmap_bits(bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..unsafe { std::mem::zeroed() }
    };
    let mut bits = vec![0u8; width as usize * height as usize * 4];
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let lines = GetDIBits(dc, bitmap, 0, height as u32, bits.as_mut_ptr() as *mut _, &mut info, DIB_RGB_COLORS);
        DeleteDC(dc);
        (lines == height).then_some(bits)
    }
}

/// `WindowsImageInterop.FromIcon`: a color icon's pixels, with the mask as alpha when the icon has no alpha channel.
fn icon_to_rgba(icon: HICON) -> Option<RgbaImage> {
    let mut info = ICONINFO::default();
    if unsafe { GetIconInfo(icon, &mut info) } == 0 {
        return None;
    }
    let image = (|| {
        if info.hbmColor.is_null() {
            return None;
        }
        let mut bitmap: BITMAP = unsafe { std::mem::zeroed() };
        if unsafe { GetObjectW(info.hbmColor, std::mem::size_of::<BITMAP>() as i32, &mut bitmap as *mut BITMAP as *mut _) } == 0 {
            return None;
        }
        let (w, h) = (bitmap.bmWidth, bitmap.bmHeight);
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return None;
        }
        let mut bgra = bitmap_bits(info.hbmColor, w, h)?;
        if bgra.chunks_exact(4).all(|p| p[3] == 0) {
            let mask = bitmap_bits(info.hbmMask, w, h)?;
            for (p, m) in bgra.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                p[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        for p in bgra.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        RgbaImage::from_raw(w as u32, h as u32, bgra)
    })();
    unsafe {
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
    }
    image
}

/// `CaptureHelpers.IsActiveWindowFullscreen`: the foreground window covers its whole monitor, the desktop itself
/// (`Progman`, `WorkerW`) left out.
pub fn is_active_window_fullscreen() -> Option<bool> {
    Some(foreground_covers_monitor())
}

fn foreground_covers_monitor() -> bool {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let h = unsafe { GetForegroundWindow() };
    if h.is_null() {
        return false;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(h, &mut r) } == 0 {
        return false;
    }
    let monitor = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..unsafe { std::mem::zeroed() } };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return false;
    }
    crate::inspect_window::covers_monitor(&class_name(h), rect(r), rect(info.rcMonitor))
}
