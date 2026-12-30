//! Window operations GPUI does not offer: hiding and showing a window, popups and notifications. Owners, keeping a
//! window on top and its place in desktop pixels are in `sharex_ui::native`, re-exported here.

use gpui::{App, Window};

#[cfg(target_os = "windows")]
fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as windows_sys::Win32::Foundation::HWND),
        _ => None,
    }
}

pub use sharex_ui::native::{
    native_handle, owner, owner_rect, placed_owner, placed_window_rect, set_modeless_owner, set_owner, set_placed_window_rect, set_topmost,
    set_window_rect, system_handle, window_rect, Owner,
};

/// The windows opened without the focus (`WindowOptions::focus` false: Scrolling capture's, toasts, the After
/// upload window, the recording's border), which nothing brings to the front for having just opened
/// (`tray_menu::bring_new_windows_forward`).
#[derive(Default)]
struct OpenedWithoutFocus(Vec<gpui::WindowId>);
impl gpui::Global for OpenedWithoutFocus {}

/// Records that `window`, being opened, was opened without the focus.
pub fn note_opened_without_focus(window: &Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let open: Vec<_> = cx.windows().iter().map(|w| w.window_id()).collect();
    let noted = &mut cx.default_global::<OpenedWithoutFocus>().0;
    noted.retain(|w| open.contains(w));
    noted.push(id);
}

/// Whether the window was opened without the focus ([`note_opened_without_focus`]).
pub fn opened_without_focus(window: gpui::WindowId, cx: &App) -> bool {
    cx.try_global::<OpenedWithoutFocus>().is_some_and(|noted| noted.0.contains(&window))
}

/// Shows or hides a window without closing it. Returns whether the window was visible before hiding. On Windows the
/// window shows or hides right after the current app update (`sys::show_later`, #1039).
pub fn set_window_visible(window: &mut Window, visible: bool, cx: &App) -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        let Some(h) = hwnd(window) else { return false };
        let was_visible = unsafe { IsWindowVisible(h) } != 0;
        crate::sys::show_later(h as isize, if visible { crate::sys::Visibility::Shown } else { crate::sys::Visibility::Hidden }, cx);
        was_visible
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cx;
        // Elsewhere the window is minimized instead, which also takes it out of the screenshot.
        if !visible {
            sharex_ui::native::release_modeless_dialogs(window);
            window.minimize_window();
            true
        } else {
            // At once where the window manager didn't minimize it (i3); elsewhere when it is active again (main window).
            sharex_ui::native::restore_modeless_dialogs(window);
            window.activate_window();
            false
        }
    }
}

/// Shows a window hidden with [`set_window_visible`] again, and restores it when it is minimized
/// (`MainWindowIntegration.Activate`). On Windows that happens right after the current app update (`sys::show_later`,
/// #1039), before an activation asked for in the same update (GPUI's `activate_window` also waits for the update).
pub fn show_window(window: &mut Window, cx: &App) {
    #[cfg(target_os = "windows")]
    {
        let Some(h) = hwnd(window) else { return };
        crate::sys::show_later(h as isize, crate::sys::Visibility::Restored, cx);
    }
    #[cfg(not(target_os = "windows"))]
    {
        set_window_visible(window, true, cx);
    }
}

/// `CaptureHelpers.IsActiveWindowFullscreen`: whether the window in front covers its whole monitor, as a game or a
/// video in full screen does.
pub fn is_active_window_fullscreen() -> bool {
    sharex_tools::inspect_window::is_active_window_fullscreen().unwrap_or_else(|| {
        let Some((window, _)) = sharex_capture::active_window() else { return false };
        let monitors = sharex_capture::monitors().unwrap_or_default();
        monitors.iter().any(|m| {
            // macOS keeps a full screen window below a MacBook's camera housing.
            let obscured = (sharex_ui::native::obscured_top(m.id) * m.pixels_per_point()).ceil() as i32;
            covers_monitor(window.bounds, m.bounds, obscured)
        })
    })
}

/// Whether `window` covers `monitor`, or all of it below the `obscured` pixels at its top.
fn covers_monitor(window: sharex_capture::PixelRect, monitor: sharex_capture::PixelRect, obscured: i32) -> bool {
    window.x <= monitor.x && window.y <= monitor.y + obscured && window.right() >= monitor.right() && window.bottom() >= monitor.bottom()
}

/// On Hyprland, focuses our own mapped window with the exact `title` via IPC when a tray menu click or tokenless
/// activation cannot raise it. Runs off the UI thread with one 50 ms retry for freshly mapped windows.
/// No-op outside Hyprland.
pub fn focus_own_window_in_compositor(title: String, cx: &App) {
    focus_own_window_in_compositor_inner(title, false, cx);
}

/// Like [`focus_own_window_in_compositor`], matching the main window's stable base title with an optional
/// ` - <percentage>%` upload progress suffix so a changing percentage cannot strand the request.
pub fn focus_own_main_window_in_compositor(base_title: String, cx: &App) {
    focus_own_window_in_compositor_inner(base_title, true, cx);
}

fn focus_own_window_in_compositor_inner(title: String, allow_progress: bool, cx: &App) {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if title.is_empty() || !sharex_capture::hyprland_focus_available() {
            return;
        }
        let executor = cx.background_executor().clone();
        let focus = move || {
            if allow_progress {
                sharex_capture::focus_own_main_window_by_title(&title)
            } else {
                sharex_capture::focus_own_window_by_title(&title)
            }
        };
        executor
            .clone()
            .spawn(async move {
                if focus() {
                    return;
                }
                executor.timer(std::time::Duration::from_millis(50)).await;
                let _ = focus();
            })
            .detach();
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = (title, allow_progress, cx);
    }
}

/// Makes a window a plain popup without any frame (GPUI's popups are overlapped windows, which Windows gives a
/// border), without Windows 11's border, rounded corners and shadow, and brings it to the front. `rect` (desktop
/// pixels: x, y, width, height) places it exactly; otherwise it stays where its visible frame was. The new frame and
/// place take effect right after the current app update (`sys::place_popup`, #416); open the window on the display
/// that holds `rect` (`display_id`) so it starts out close to it.
pub fn make_menu_popup(window: &mut Window, activate: bool, rect: Option<(i32, i32, i32, i32)>, cx: &App) {
    make_popup(window, activate, rect, true, cx);
}

/// [`make_menu_popup`] for a popup that is top-most only when `topmost` (the Actions toolbar and a pinned image with
/// Stay on top off): on Windows the deferred move puts it `HWND_NOTOPMOST` instead, which a [`set_topmost`] call
/// inside the update would lose, as the move comes after it. Elsewhere `topmost` is left to [`set_topmost`].
pub fn make_popup(window: &mut Window, activate: bool, rect: Option<(i32, i32, i32, i32)>, topmost: bool, cx: &App) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWL_STYLE, WS_POPUP, WS_VISIBLE};
        let Some(h) = hwnd(window) else { return };
        let none: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        let corners = DWMWCP_DONOTROUND;
        let policy = DWMNCRP_DISABLED;
        unsafe {
            // GPUI placed the visible frame of an overlapped window (its invisible resize borders lie outside);
            // a popup has no such borders, so it goes back to where the frame was.
            let mut visible = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let have = windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                h,
                windows_sys::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                &mut visible as *mut _ as _,
                std::mem::size_of::<windows_sys::Win32::Foundation::RECT>() as u32,
            ) == 0;
            // Keep the visibility it has: a window created hidden must not appear here, even for a moment (Windows
            // shows the wait cursor over a new window whose thread is still busy creating it).
            let visible_bit = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_VISIBLE;
            SetWindowLongPtrW(h, GWL_STYLE, (WS_POPUP | visible_bit) as isize);
            let rect = rect.or(have.then(|| (visible.left, visible.top, visible.right - visible.left, visible.bottom - visible.top)));
            // Activated with the move: an activation reports the modifier keys to GPUI, which fails inside the update.
            crate::sys::place_popup(h as isize, rect, activate, topmost, cx);
            DwmSetWindowAttribute(h, DWMWA_NCRENDERING_POLICY as u32, &policy as *const _ as _, 4);
            DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR as u32, &none as *const u32 as _, 4);
            DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &corners as *const _ as _, 4);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, activate, rect, topmost, cx);
}

/// Makes a window a notification: a plain topmost popup at `rect` (desktop pixels: x, y, width, height) that never
/// takes the focus and stays out of the taskbar and Alt+Tab (`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`). Elsewhere GPUI's
/// popup window already is one.
pub fn make_notification_window(window: &mut Window, rect: (i32, i32, i32, i32), cx: &App) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWLP_WNDPROC, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };
        if let Some(h) = hwnd(window) {
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
                SetWindowLongPtrW(h, GWL_EXSTYLE, (ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
                // GPUI answers WM_MOUSEACTIVATE with MA_ACTIVATE, which activates a window even with
                // WS_EX_NOACTIVATE; a click on the notification must leave the focus where it is.
                let ours = no_activate_proc as *const () as isize;
                let previous = GetWindowLongPtrW(h, GWLP_WNDPROC);
                if previous != 0 && previous != ours {
                    GPUI_WNDPROC.store(previous, std::sync::atomic::Ordering::Relaxed);
                    SetWindowLongPtrW(h, GWLP_WNDPROC, ours);
                }
            }
        }
        make_menu_popup(window, false, Some(rect), cx);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (window, rect, cx);
}

/// GPUI's window procedure, which every GPUI window shares, called by [`no_activate_proc`] for everything else.
#[cfg(target_os = "windows")]
static GPUI_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(target_os = "windows")]
unsafe extern "system" fn no_activate_proc(
    h: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, MA_NOACTIVATE, WM_MOUSEACTIVATE, WNDPROC};
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as _;
    }
    let previous = GPUI_WNDPROC.load(std::sync::atomic::Ordering::Relaxed);
    if previous == 0 {
        return unsafe { DefWindowProcW(h, msg, wparam, lparam) };
    }
    // SAFETY: `previous` is GPUI's window procedure, read with `GetWindowLongPtrW` from a GPUI window.
    let proc: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(previous) };
    unsafe { CallWindowProcW(proc, h, msg, wparam, lparam) }
}

/// Hides a window at once (Windows), before GPUI destroys it later, so a capture that starts right away does not see
/// it. Elsewhere closing the window is enough. Only for a window that is going: hiding it inside an app update is safe
/// with `SetWindowPos` (it never sends the `WM_SIZE` and `WM_MOVE` that the first `ShowWindow` of a window shown as a
/// popup does, #1039), but a window still in use is hidden with [`set_window_visible`].
pub fn hide_window_now(window: &mut Window) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        };
        if let Some(h) = hwnd(window) {
            unsafe {
                SetWindowPos(h, std::ptr::null_mut(), 0, 0, 0, 0, SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

/// Moves a hidden popup over `rect` (desktop pixels: x, y, width, height), shows it in front of everything and
/// activates it. On Windows that happens right after the current app update (`sys::show_popup_at`, #416, #1039).
pub fn show_popup(window: &mut Window, rect: (i32, i32, i32, i32), cx: &App) {
    #[cfg(target_os = "windows")]
    {
        let native = native_handle(window);
        cx.foreground_executor()
            .spawn(async move {
                crate::sys::show_popup_at(native, Some(rect), true);
            })
            .detach();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = rect;
        set_window_visible(window, true, cx);
        window.activate_window();
    }
}

/// Lets the user move a window by dragging it with the left button held (`BeginMoveDrag`), for a left button press on
/// an element marked as `WindowControlArea::Drag`. On Windows that mark alone moves the window: Windows runs its move
/// loop when the press is left unhandled (GPUI's `start_window_move` does nothing there). Elsewhere the move starts
/// here.
pub fn begin_move_drag(window: &mut Window) {
    #[cfg(not(target_os = "windows"))]
    window.start_window_move();
    #[cfg(target_os = "windows")]
    let _ = window;
}

/// Whether GPUI can report an element as hovered while the pointer is not there. On Linux it can: a window keeps the
/// pointer's last place after the pointer has left, a new window starts with the last place seen in any ShareX window,
/// and the next paint hovers whatever lies there. A hover then needs a real pointer move.
pub fn paint_hover_is_stale() -> bool {
    cfg!(target_os = "linux")
}

/// A pointer event on an element: a move over it, or its hover changing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Moved,
    Hover(bool),
}

/// Whether `event` says the pointer is over the element (`Some(true)`) or has left it (`Some(false)`); `None` for a
/// hover that a paint may have made up (`stale`, see [`paint_hover_is_stale`]).
pub fn pointer_over(event: Pointer, stale: bool) -> Option<bool> {
    match event {
        Pointer::Moved => Some(true),
        Pointer::Hover(false) => Some(false),
        Pointer::Hover(true) => (!stale).then_some(true),
    }
}

/// The usable area (without the taskbar) of the monitor under the pointer, in desktop pixels (x, y, width, height)
/// (`CaptureHelpers.GetActiveScreenWorkingArea`). On X11: the monitor under the pointer cut to the desktop's work area
/// (`_NET_WORKAREA`, which spans every monitor). `None` where the pointer isn't known (Wayland).
pub fn active_work_area() -> Option<(i32, i32, i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        unsafe {
            let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            (GetMonitorInfoW(monitor, &mut info) != 0).then(|| {
                let r = info.rcWork;
                (r.left, r.top, r.right - r.left, r.bottom - r.top)
            })
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        work_area_at(sharex_capture::cursor_position().or_else(sharex_ui::native::pointer_position)?)
    }
}

/// The usable area of the monitor that holds the desktop pixel `point`, from the monitor list and the desktop's work
/// area where it is read ([`sharex_ui::native::work_area`], X11); the whole monitor without one. Off Windows only
/// ([`active_work_area`]).
#[cfg_attr(windows, allow(dead_code))]
pub fn work_area_at(point: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let monitors = sharex_capture::monitors().ok()?;
    let monitor = monitors.iter().find(|m| m.bounds.contains(point.0, point.1))?.bounds;
    let monitor = (monitor.x, monitor.y, monitor.width as i32, monitor.height as i32);
    Some(work_area_on(monitor, sharex_ui::native::work_area()))
}

/// The part of `monitor` inside the desktop's work area `work` (both x, y, width, height), or the whole monitor
/// when there is no work area or it misses the monitor.
pub fn work_area_on(monitor: (i32, i32, i32, i32), work: Option<(i32, i32, i32, i32)>) -> (i32, i32, i32, i32) {
    let Some((wx, wy, ww, wh)) = work else { return monitor };
    let (mx, my, mw, mh) = monitor;
    let (left, top) = (mx.max(wx), my.max(wy));
    let (right, bottom) = ((mx + mw).min(wx + ww), (my + mh).min(wy + wh));
    if right > left && bottom > top { (left, top, right - left, bottom - top) } else { monitor }
}

/// The work area of `monitor` in GPUI's logical pixels, for a window that places itself in it (the notification, the
/// Drag and drop window): GPUI's `visible_bounds` is the whole screen on X11, so a bottom panel covers what is placed
/// against the edge. In the monitor's own logical coordinates: GPUI's X11 display is the whole screen, so its origin is
/// not the monitor's. `None` where the desktop gives no work area (Windows and macOS, whose `visible_bounds` is it
/// already; Wayland) or the monitor has no panel: the caller keeps the display's own.
pub fn logical_work_area(monitor: &sharex_capture::MonitorInfo) -> Option<gpui::Bounds<gpui::Pixels>> {
    let work = sharex_ui::native::work_area()?;
    let bounds = (monitor.bounds.x, monitor.bounds.y, monitor.bounds.width as i32, monitor.bounds.height as i32);
    let origin = gpui::point(gpui::px(monitor.logical.0), gpui::px(monitor.logical.1));
    logical_area(bounds, work_area_on(bounds, Some(work)), origin, monitor.scale_factor)
        .map(|(x, y, w, h)| gpui::Bounds::new(gpui::point(gpui::px(x), gpui::px(y)), gpui::size(gpui::px(w), gpui::px(h))))
}

/// [`logical_work_area`] of the primary monitor; nothing is enumerated where the desktop gives no work area.
pub fn primary_logical_work_area() -> Option<gpui::Bounds<gpui::Pixels>> {
    sharex_ui::native::work_area()?;
    let monitors = sharex_region::overlay::gpui_monitors().ok()?;
    monitors.iter().find(|m| m.primary).or(monitors.first()).and_then(logical_work_area)
}

/// `work`, a part of the monitor `bounds` in desktop pixels, in logical pixels from the display's `origin`; `None`
/// when it is the whole monitor.
fn logical_area(bounds: (i32, i32, i32, i32), work: (i32, i32, i32, i32), origin: gpui::Point<gpui::Pixels>, scale: f32) -> Option<(f32, f32, f32, f32)> {
    if work == bounds {
        return None;
    }
    let scale = scale.max(0.1);
    Some((
        f32::from(origin.x) + (work.0 - bounds.0) as f32 / scale,
        f32::from(origin.y) + (work.1 - bounds.1) as f32 / scale,
        work.2 as f32 / scale,
        work.3 as f32 / scale,
    ))
}

/// Whether a mouse button is down right now (Windows and X11), for closing menus on a click anywhere.
pub fn any_mouse_button_down() -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
        unsafe { [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| (GetAsyncKeyState(*k as i32) as u16 & 0x8000) != 0) }
    }
    #[cfg(not(target_os = "windows"))]
    {
        sharex_ui::native::mouse_button_down().unwrap_or(false)
    }
}

/// The size of a small icon, as the tray draws it (`SM_CXSMICON`, `SM_CYSMICON` on Windows, 16 elsewhere).
pub fn small_icon_size() -> (u32, u32) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON, SM_CYSMICON};
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
        if w > 0 && h > 0 {
            return (w as u32, h as u32);
        }
    }
    (16, 16)
}

#[cfg(test)]
mod tests {
    use super::{covers_monitor, logical_area, work_area_on};
    use gpui::{point, px};
    use sharex_capture::PixelRect;

    #[test]
    fn a_window_in_full_screen_covers_its_monitor() {
        let rect = |x, y, width, height| PixelRect { x, y, width, height };
        let monitor = rect(1920, 0, 3024, 1964);
        assert!(covers_monitor(monitor, monitor, 0));
        // Not a maximized one, below a menu bar or a panel, nor the same area of another monitor.
        assert!(!covers_monitor(rect(1920, 74, 3024, 1890), monitor, 0));
        assert!(!covers_monitor(rect(0, 0, 1920, 1964), monitor, 0));
        // Below the camera housing of a MacBook, whose menu bar is taller.
        assert!(covers_monitor(rect(1920, 64, 3024, 1900), monitor, 64));
        assert!(!covers_monitor(rect(1920, 74, 3024, 1890), monitor, 64));
    }

    #[test]
    fn a_work_area_in_logical_pixels_starts_where_the_display_does() {
        // One 1920x1080 screen with a 25 px panel along the bottom (the openbox margin of the issue): the toast's
        // bottom edge must end at 1055, not 1080.
        assert_eq!(logical_area((0, 0, 1920, 1080), (0, 0, 1920, 1055), point(px(0.0), px(0.0)), 1.0), Some((0.0, 0.0, 1920.0, 1055.0)));
        // The second of two monitors of different sizes: the work area is cut to it and shifted by its display's origin.
        assert_eq!(logical_area((1920, 0, 1280, 1024), (1920, 30, 1280, 994), point(px(1920.0), px(0.0)), 1.0), Some((1920.0, 30.0, 1280.0, 994.0)));
        // At 2x the display's logical pixels are half the desktop pixels.
        assert_eq!(logical_area((0, 0, 3840, 2160), (0, 0, 3840, 2110), point(px(0.0), px(0.0)), 2.0), Some((0.0, 0.0, 1920.0, 1055.0)));
        // No panel on this monitor (or no work area at all): the display's own area stays.
        assert_eq!(logical_area((0, 0, 1920, 1080), (0, 0, 1920, 1080), point(px(0.0), px(0.0)), 1.0), None);
    }

    #[test]
    fn the_work_area_is_cut_to_the_monitor() {
        // Two 1920x1080 monitors side by side, a 30 px panel along the top of the desktop.
        let work = Some((0, 30, 3840, 1050));
        assert_eq!(work_area_on((0, 0, 1920, 1080), work), (0, 30, 1920, 1050));
        assert_eq!(work_area_on((1920, 0, 1920, 1080), work), (1920, 30, 1920, 1050));
        // No work area, or one that misses the monitor: the whole monitor.
        assert_eq!(work_area_on((0, 0, 1920, 1080), None), (0, 0, 1920, 1080));
        assert_eq!(work_area_on((3840, 0, 1920, 1080), work), (3840, 0, 1920, 1080));
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;

    #[test]
    fn a_painted_hover_does_not_count_where_it_can_be_stale() {
        assert_eq!(pointer_over(Pointer::Hover(true), true), None);
        assert_eq!(pointer_over(Pointer::Moved, true), Some(true));
        assert_eq!(pointer_over(Pointer::Hover(false), true), Some(false));
        // Elsewhere the hover events are taken as they are.
        assert_eq!(pointer_over(Pointer::Hover(true), false), Some(true));
        assert_eq!(pointer_over(Pointer::Hover(false), false), Some(false));
    }
}
