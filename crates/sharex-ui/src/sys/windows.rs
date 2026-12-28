//! ShareX's cursors on Windows (`CursorAssetLoader`).
//!
//! GPUI's Windows platform maps `CursorStyle::Crosshair` to `IDC_CROSS` and both hands to `IDC_ARROW`, and has no
//! custom cursor images. [`CursorPlatform`] wraps it: it passes every call through, sees the cursor style GPUI settles
//! on for the window under the pointer, and subclasses each window it opens so `WM_SETCURSOR` shows the bundled
//! cursor, made at that window's DPI, instead. The cursor GPUI would set for everything else is left alone.
//!
//! An open hand over an area that drags the window (`WindowControlArea::Drag`, Pin to screen) closes while Windows
//! moves the window, as `PinToScreenWindow.UpdateCursor` does while `_dragging`.
//!
//! Three styles ShareX never uses for their own meaning stand for cursors GPUI cannot name: [`SYSTEM_CROSSHAIR`]
//! (`StandardCursorType.Cross`, the Ruler and the Inspect window picker), [`SIZE_ALL`] (`StandardCursorType.SizeAll`,
//! the toolbar drag handles) and [`HIDDEN`] (`StandardCursorType.None`, the Photo editor's canvas while it draws the
//! brush outline instead).
//!
//! GPUI Fast's DirectWrite text system lays right-to-left runs out in visual order itself (#1284), so its text system
//! passes through unchanged.
//!
//! The title bars take ShareX's theme, not the system's (#1649). Avalonia's `WindowImpl.SetFrameThemeVariant` sets
//! `DWMWA_USE_IMMERSIVE_DARK_MODE` from each window's theme when it opens and whenever the theme changes. GPUI sets
//! it from the system's light or dark mode when a window opens and when that mode changes, and does nothing with
//! `set_window_appearance` on Windows. So [`CursorPlatform`] keeps the appearance ShareX asks for there (its theme, or
//! `None` while the theme follows the system's) and sets it on every window it opens, on the open windows when it
//! changes, and again after GPUI's own handling of a system change.
//!
//! Each window shows ShareX's icon ([`crate::window_icon`]) in its frame, on the taskbar and in Alt+Tab, as Avalonia's
//! `Window.Icon` does: [`CursorPlatform`] gives every window it opens its small and big icon (`WM_SETICON`) at the
//! window's DPI, and again when the icon changes or the window moves to another DPI. GPUI's window class only has the
//! executable's icon, which can't follow `UseWhiteShareXIcon`.

use crate::cursor::{CursorImage, CustomCursor};
use futures_channel::oneshot;
use gpui::{
    Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase, ClipboardItem,
    ClipboardReadError, CursorStyle, ForegroundExecutor, GraphicalEnvironment, Keymap, Menu, MenuItem, OwnedMenu,
    PathPromptOptions, Platform, PlatformDisplay, PlatformGestures, PlatformInfo, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, PowerMode, SystemNotification,
    SystemNotificationResponse, Task, ThermalState, WindowAppearance, WindowButtonLayout, WindowParams,
    WindowingRequest,
};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use super::native::hwnd as hwnd_of;
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC,
    ReleaseDC,
};
use windows_sys::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{ENDSESSION_CRITICAL, WM_ENDSESSION, WM_QUERYENDSESSION};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CBT_CREATEWNDW, CallNextHookEx, GWL_STYLE, GetWindowLongPtrW, HCBT_CREATEWND, IsIconic, IsZoomed, NCCALCSIZE_PARAMS,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_CBT, WM_NCCALCSIZE, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW, WS_POPUP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetCursor, HCURSOR, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, ICONINFO, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, GetClientRect, GetWindowRect, MINMAXINFO, PostMessageW, RegisterWindowMessageW, SetCursor,
    WM_GETMINMAXINFO, WM_ENTERSIZEMOVE, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_SETCURSOR, WM_SETTINGCHANGE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HTCLIENT, HTCLOSE, HTMINBUTTON, WM_NCHITTEST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HICON, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SendMessageW, WM_DPICHANGED, WM_SETICON,
};

pub fn application() -> gpui::Application {
    let inner = gpui::platform::current_platform(false);
    gpui::Application::with_platform(Rc::new(CursorPlatform { inner }))
}

/// `StandardCursorType.Cross`: the system crosshair, not ShareX's.
pub const SYSTEM_CROSSHAIR: CursorStyle = CursorStyle::ContextualMenu;
/// `StandardCursorType.SizeAll`: the four-way move arrow.
pub const SIZE_ALL: CursorStyle = CursorStyle::DragCopy;
/// `StandardCursorType.None`: no cursor.
pub const HIDDEN: CursorStyle = CursorStyle::DragLink;

const SUBCLASS_ID: usize = 0x5348_4152; // "SHAR"

/// A cursor shown over GPUI's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    ShareX(CustomCursor),
    SizeAll,
    Hidden,
}

/// The style to give GPUI for a style a view asked for, and the cursor to show over it.
fn translate(style: CursorStyle) -> (CursorStyle, Option<Shown>) {
    match style {
        SYSTEM_CROSSHAIR => (CursorStyle::Crosshair, None),
        SIZE_ALL => (CursorStyle::Arrow, Some(Shown::SizeAll)),
        HIDDEN => (CursorStyle::Arrow, Some(Shown::Hidden)),
        s => (s, CustomCursor::for_style(s).map(Shown::ShareX)),
    }
}

#[derive(Default)]
struct State {
    /// The cursor to show for the style GPUI set last, if it is not GPUI's own.
    shown: Option<Shown>,
    /// Windows is moving a window from a drag area pressed under the open hand.
    os_drag: bool,
    /// The window last under the pointer: its DPI sizes the cursor.
    hwnd: usize,
    cursors: HashMap<(CustomCursor, u32), Option<usize>>,
    /// Minimum sizes set on open windows (logical pixels), by window; GPUI keeps the one the window opened with.
    min_sizes: HashMap<usize, (f32, f32)>,
    /// Maximum sizes set on open windows (logical pixels), by window; GPUI has none.
    max_sizes: HashMap<usize, (f32, f32)>,
    /// The windows our subclass is on.
    subclassed: std::collections::HashSet<usize>,
    /// The windows with their own title bar, which keep the top border ([`own_title_bar_top_border`]).
    top_border: std::collections::HashSet<usize>,
    /// A window with its own title bar is being opened: the next top-level window created is it ([`cbt_proc`]).
    awaiting_own_title_bar: bool,
    /// The appearance ShareX gave the windows' frames (`set_window_appearance`); `None` while they follow the system's,
    /// which GPUI keeps them in.
    frame: Option<WindowAppearance>,
    /// GPUI's handles of the subclassed windows.
    handles: HashMap<usize, AnyWindowHandle>,
    /// The windows that show ShareX's icon ([`set_icons`]).
    iconed: std::collections::HashSet<usize>,
    /// ShareX's icon by [`crate::window_icon::generation`] and size. An icon made for an earlier generation is kept:
    /// a window shows it until it takes the new one, and there are only two per DPI each time the icon changes.
    icons: HashMap<(u64, u32), Option<usize>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Whether [`STATE`] can still be used. The window procedure and the hook also run while the process exits, after `main`
/// returned: thread-local destructors (GPUI's popup host keeps its panels in one) destroy windows, which sends messages
/// to the windows still open, once `STATE` may be gone. Reading it then would panic inside an `extern "system"`
/// function, which aborts the process and holds it for seconds while it crashes; the messages go on to GPUI instead.
fn state_alive() -> bool {
    STATE.try_with(|_| ()).is_ok()
}

/// The cursor to show now.
fn effective() -> Option<Shown> {
    STATE.with_borrow(|s| match s.shown {
        Some(Shown::ShareX(CustomCursor::OpenHand)) if s.os_drag => Some(Shown::ShareX(CustomCursor::ClosedHand)),
        c => c,
    })
}

fn cursor_for(shown: Shown, hwnd: usize) -> Option<HCURSOR> {
    match shown {
        Shown::ShareX(kind) => sharex_cursor(kind, hwnd),
        Shown::SizeAll => Some(unsafe { LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL) }),
        // `SetCursor(NULL)` hides it.
        Shown::Hidden => Some(std::ptr::null_mut()),
    }
}

/// The DPI of `hwnd`, 96 when Windows doesn't say.
fn window_dpi(hwnd: HWND) -> u32 {
    match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => dpi,
    }
}

/// ShareX's cursor `kind` at `hwnd`'s DPI, made once per DPI; `None` when it could not be made.
fn sharex_cursor(kind: CustomCursor, hwnd: usize) -> Option<HCURSOR> {
    let dpi = window_dpi(hwnd as HWND);
    STATE.with_borrow_mut(|s| {
        *s.cursors
            .entry((kind, dpi))
            .or_insert_with(|| kind.image(dpi as f32 / 96.0).and_then(|c| create_cursor(&c)).map(|c| c as usize))
    })
    .map(|c| c as HCURSOR)
}

/// A 32 bit alpha cursor (`new Cursor(bitmap, hotSpot)`).
fn create_cursor(c: &CursorImage) -> Option<HCURSOR> {
    create_icon(&c.image, Some(c.hotspot))
}

/// A 32 bit alpha icon, or a cursor with its hot spot at `hotspot`.
fn create_icon(image: &image::RgbaImage, hotspot: Option<(u32, u32)>) -> Option<HICON> {
    let (w, h) = image.dimensions();
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let dc = GetDC(std::ptr::null_mut());
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        ReleaseDC(std::ptr::null_mut(), dc);
        if color.is_null() || bits.is_null() {
            return None;
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (d, p) in dst.chunks_exact_mut(4).zip(image.pixels()) {
            d.copy_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        // The alpha channel shapes it; the AND mask is all zero.
        let mask_bits = vec![0u8; (w.div_ceil(16) * 2 * h) as usize];
        let mask = CreateBitmap(w as i32, h as i32, 1, 1, mask_bits.as_ptr().cast());
        let (x, y) = hotspot.unwrap_or_default();
        let info = ICONINFO { fIcon: i32::from(hotspot.is_none()), xHotspot: x, yHotspot: y, hbmMask: mask, hbmColor: color };
        let icon = if mask.is_null() { std::ptr::null_mut() } else { CreateIconIndirect(&info) };
        DeleteObject(color);
        if !mask.is_null() {
            DeleteObject(mask);
        }
        (!icon.is_null()).then_some(icon)
    }
}

/// The system cursor GPUI shows for a style (`gpui_windows::util::load_cursor`).
fn system_cursor(style: CursorStyle) -> HCURSOR {
    let id = match style {
        CursorStyle::IBeam | CursorStyle::IBeamCursorForVerticalLayout => IDC_IBEAM,
        CursorStyle::Crosshair => IDC_CROSS,
        CursorStyle::PointingHand => IDC_HAND,
        CursorStyle::ResizeLeft | CursorStyle::ResizeRight | CursorStyle::ResizeLeftRight | CursorStyle::ResizeColumn => {
            IDC_SIZEWE
        }
        CursorStyle::ResizeUp | CursorStyle::ResizeDown | CursorStyle::ResizeUpDown | CursorStyle::ResizeRow => {
            IDC_SIZENS
        }
        CursorStyle::ResizeUpLeftDownRight => IDC_SIZENWSE,
        CursorStyle::ResizeUpRightDownLeft => IDC_SIZENESW,
        CursorStyle::OperationNotAllowed => IDC_NO,
        _ => IDC_ARROW,
    };
    unsafe { LoadCursorW(std::ptr::null_mut(), id) }
}

/// GPUI settled on `style`. GPUI changes the shape only on the next `WM_SETCURSOR`, which does not come while the
/// mouse is captured (a drag), so a change to or from a ShareX cursor is shown at once.
fn style_changed(style: CursorStyle, shown: Option<Shown>, cursor_visible: bool) {
    let before = effective();
    STATE.with_borrow_mut(|s| s.shown = shown);
    let now = effective();
    if before == now || !cursor_visible {
        return;
    }
    let hwnd = STATE.with_borrow(|s| s.hwnd);
    let cursor = match now {
        Some(shown) => cursor_for(shown, hwnd),
        None => Some(system_cursor(style)),
    };
    if let Some(c) = cursor {
        unsafe { SetCursor(c) };
    }
}

/// Shows the cursor over `hwnd` if one is wanted; `false` leaves the cursor to GPUI.
fn apply(hwnd: HWND) -> bool {
    let Some(shown) = effective() else { return false };
    // A cursor GPUI hid while typing stays hidden until the mouse moves (ours is hidden on purpose).
    if shown != Shown::Hidden && unsafe { GetCursor() }.is_null() {
        return false;
    }
    match cursor_for(shown, hwnd as usize) {
        Some(c) => {
            unsafe { SetCursor(c) };
            true
        }
        None => false,
    }
}

/// Whether a frame with `appearance` is dark (Avalonia's `PlatformThemeVariant.Dark`).
fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// Gives `hwnd`'s frame, the title bar most of all, the dark or the light look (`DWMWA_USE_IMMERSIVE_DARK_MODE`, a
/// `BOOL`), as `WindowImpl.SetFrameThemeVariant` does. Returns whether DWM took it.
fn set_dark_frame(hwnd: HWND, dark: bool) -> bool {
    let value = i32::from(dark);
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw const value).cast(), size_of::<i32>() as u32) >= 0
    }
}

/// The message that gives an open window's frame its look (wParam 1 for dark), posted so that it runs outside GPUI's
/// update: the theme changes inside one, where GPUI's window procedure can't be entered (#1039). 0 if it could not be
/// registered.
fn frame_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ShareX.FrameAppearance")) })
}

/// The message that gives an open window ShareX's icon again ([`set_icons`]), posted so that it runs outside GPUI's
/// update, as [`frame_message`] is. 0 if it could not be registered.
fn icon_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ShareX.WindowIcon")) })
}

/// ShareX's icon at `size` pixels, made once per size and change of the icon; `None` while the app gave none.
fn window_icon(size: u32) -> Option<HICON> {
    let key = (crate::window_icon::generation(), size);
    if let Some(icon) = STATE.with_borrow(|s| s.icons.get(&key).copied()) {
        return icon.map(|i| i as HICON);
    }
    let icon = crate::window_icon::image(size).and_then(|image| create_icon(&image, None));
    STATE.with_borrow_mut(|s| s.icons.insert(key, icon.map(|i| i as usize)));
    icon
}

/// Gives `hwnd` ShareX's icon at its DPI (`Window.Icon`): the small one for its frame's title bar, the big one for
/// the taskbar and Alt+Tab. Nothing while the app gave none, so the window keeps the executable's icon.
fn set_icons(hwnd: HWND) {
    let dpi = window_dpi(hwnd);
    for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        let size = unsafe { GetSystemMetricsForDpi(metric, dpi) }.max(16) as u32;
        if let Some(icon) = window_icon(size) {
            unsafe { SendMessageW(hwnd, WM_SETICON, which as WPARAM, icon as LPARAM) };
        }
    }
}

/// Gives every open window that shows ShareX's icon the icon again, now that it changed.
pub(crate) fn refresh_icons() {
    let message = icon_message();
    if message == 0 {
        return;
    }
    for hwnd in STATE.with_borrow(|s| s.iconed.iter().copied().collect::<Vec<_>>()) {
        unsafe { PostMessageW(hwnd as HWND, message, 0, 0) };
    }
}

/// Whether Windows may sign the user out or shut down, as far as the app is concerned ([`crate::launch::Requests::quit`]).
/// If not, Windows shows why, with the choice to do it anyway.
fn may_end_session(hwnd: HWND, lparam: LPARAM) -> bool {
    if lparam as u32 & ENDSESSION_CRITICAL != 0 {
        return true;
    }
    // Windows asks while the app waits for the system too, which it may do in the middle of an update.
    let Some(handle) = STATE.with_borrow(|s| s.handles.get(&(hwnd as usize)).copied()) else { return true };
    if !crate::launch::can_ask(handle) {
        return true;
    }
    let Some(reason) = crate::launch::why_not_quit() else { return true };
    let reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
    // SAFETY: the text ends in a null and outlives the call, which copies it.
    unsafe { ShutdownBlockReasonCreate(hwnd, reason.as_ptr()) };
    false
}

unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if !state_alive() {
        if msg == WM_NCDESTROY {
            unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
        }
        return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    }
    match msg {
        WM_QUERYENDSESSION if !may_end_session(hwnd, lparam) => return 0,
        WM_ENDSESSION => {
            // It ends, or was called off: either way the reason was read. Without one this does nothing.
            unsafe { ShutdownBlockReasonDestroy(hwnd) };
        }
        WM_SETCURSOR => {
            STATE.with_borrow_mut(|s| s.hwnd = hwnd as usize);
            let hit = (lparam & 0xFFFF) as u32;
            // Like GPUI: the resize borders and a disabled window (under a modal dialog) keep the system's cursor.
            let border = matches!(hit, HTLEFT | HTRIGHT | HTTOP | HTTOPLEFT | HTTOPRIGHT | HTBOTTOM | HTBOTTOMLEFT | HTBOTTOMRIGHT);
            if !border && unsafe { IsWindowEnabled(hwnd) } != 0 && apply(hwnd) {
                return 1;
            }
        }
        WM_MOUSEMOVE => {
            // GPUI shows its cursor again on the first move after hiding it.
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            STATE.with_borrow_mut(|s| s.hwnd = hwnd as usize);
            apply(hwnd);
            return r;
        }
        WM_NCLBUTTONDOWN if wparam as u32 == HTCAPTION && effective() == Some(Shown::ShareX(CustomCursor::OpenHand)) => {
            // `DefWindowProc` runs the move loop and returns when the button is released.
            STATE.with_borrow_mut(|s| s.os_drag = true);
            apply(hwnd);
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            STATE.with_borrow_mut(|s| s.os_drag = false);
            apply(hwnd);
            return r;
        }
        WM_ENTERSIZEMOVE => {
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if STATE.with_borrow(|s| s.os_drag) {
                apply(hwnd);
            }
            return r;
        }
        WM_GETMINMAXINFO => {
            // GPUI fills in the minimum size it opened the window with; a size set since replaces it, and a maximum
            // size set is added.
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            let (min, max) = STATE.with_borrow(|s| (s.min_sizes.get(&(hwnd as usize)).copied(), s.max_sizes.get(&(hwnd as usize)).copied()));
            if (min.is_some() || max.is_some()) && lparam != 0 {
                let (mut window, mut client) = (unsafe { std::mem::zeroed::<RECT>() }, unsafe { std::mem::zeroed::<RECT>() });
                let frame = if unsafe { GetWindowRect(hwnd, &mut window) != 0 && GetClientRect(hwnd, &mut client) != 0 } {
                    super::frame_size((window.right - window.left, window.bottom - window.top), (client.right - client.left, client.bottom - client.top))
                } else {
                    (0, 0)
                };
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let info = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                if let Some((w, h)) = min {
                    let (w, h) = super::min_track_size(w, h, dpi, frame);
                    info.ptMinTrackSize.x = w;
                    info.ptMinTrackSize.y = h;
                }
                if let Some((w, h)) = max {
                    let (w, h) = super::min_track_size(w, h, dpi, frame);
                    // Never below the minimum: Windows takes the larger of the two for each side anyway.
                    info.ptMaxTrackSize.x = w.max(info.ptMinTrackSize.x);
                    info.ptMaxTrackSize.y = h.max(info.ptMinTrackSize.y);
                }
            }
            return r;
        }
        WM_SETTINGCHANGE => {
            // GPUI gives the frame the system's look again when the system's light or dark mode changes
            // ("ImmersiveColorSet"); a frame ShareX's theme set keeps the theme's, as Avalonia's does.
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if let Some(appearance) = STATE.with_borrow(|s| s.frame) {
                set_dark_frame(hwnd, is_dark(appearance));
            }
            return r;
        }
        _ if msg != 0 && msg == frame_message() => {
            set_dark_frame(hwnd, wparam != 0);
            return 0;
        }
        _ if msg != 0 && msg == icon_message() => {
            set_icons(hwnd);
            return 0;
        }
        WM_DPICHANGED => {
            // The icons for the new DPI, once GPUI has moved the window there.
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            if STATE.with_borrow(|s| s.iconed.contains(&(hwnd as usize))) && icon_message() != 0 {
                unsafe { PostMessageW(hwnd, icon_message(), 0, 0) };
            }
            return r;
        }
        // A window with its own title bar marks its Minimize and Close buttons as such (`WindowControlArea`), and GPUI
        // answers `HTMINBUTTON` and `HTCLOSE` for them, ahead of the resize band along the top edge. For those answers
        // Windows shows its own "Minimize" and "Close" tooltip when the pointer rests there, beside the tooltip the
        // button already has. They become the client area instead, still ahead of the resize band: the pointer's
        // moves and clicks reach the button as anywhere else in the window, and Windows shows no tooltip. Maximize keeps
        // `HTMAXBUTTON`, which opens the snap layouts.
        WM_NCHITTEST if STATE.with_borrow(|s| s.top_border.contains(&(hwnd as usize))) => {
            let hit = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            return if hides_caption_tip(hit as u32) { HTCLIENT as LRESULT } else { hit };
        }
        WM_NCCALCSIZE if wparam != 0 && lparam != 0 && STATE.with_borrow(|s| s.top_border.contains(&(hwnd as usize))) => {
            let params = lparam as *mut NCCALCSIZE_PARAMS;
            let top = unsafe { (*params).rgrc[0].top };
            let r = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            // Where GPUI kept the frame's top edge as the client area's: not while it is maximized (GPUI keeps the
            // frame's thickness out then, as Avalonia does), minimized or full screen (no caption).
            let windowed = unsafe { IsZoomed(hwnd) == 0 && IsIconic(hwnd) == 0 }
                && unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32 & WS_CAPTION == WS_CAPTION;
            if windowed && unsafe { (*params).rgrc[0].top } == top {
                unsafe { (*params).rgrc[0].top += own_title_bar_top_border(GetDpiForWindow(hwnd)) };
            }
            return r;
        }
        WM_NCDESTROY => {
            STATE.with_borrow_mut(|s| {
                s.min_sizes.remove(&(hwnd as usize));
                s.max_sizes.remove(&(hwnd as usize));
                s.subclassed.remove(&(hwnd as usize));
                s.handles.remove(&(hwnd as usize));
                s.top_border.remove(&(hwnd as usize));
                s.iconed.remove(&(hwnd as usize));
                if s.hwnd == hwnd as usize {
                    s.hwnd = 0;
                }
            });
            unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Whether the caption button GPUI answered `hit` for (`WM_NCHITTEST`) in a window with its own title bar is reported
/// to Windows as the client area, so Windows shows no tooltip of its own there: Minimize and Close, which have
/// ShareX's tooltip; not Maximize (the snap layouts).
fn hides_caption_tip(hit: u32) -> bool {
    matches!(hit, HTMINBUTTON | HTCLOSE)
}

/// The minimum size of an open window: the next `WM_GETMINMAXINFO` (a resize or a move) uses it. Windows opened through
/// [`application`] are subclassed.
pub fn set_min_size(window: &gpui::Window, width: f32, height: f32) -> bool {
    with_subclassed(window, |s, hwnd| s.min_sizes.insert(hwnd, (width, height)))
}

/// The maximum size of an open window, as [`set_min_size`] sets its minimum.
pub fn set_max_size(window: &gpui::Window, width: f32, height: f32) -> bool {
    with_subclassed(window, |s, hwnd| s.max_sizes.insert(hwnd, (width, height)))
}

/// Notes something about `window` when it is one of the subclassed windows; whether it is.
fn with_subclassed<R>(window: &gpui::Window, note: impl FnOnce(&mut State, usize) -> R) -> bool {
    let Some(hwnd) = hwnd_of(window) else { return false };
    STATE.with_borrow_mut(|s| {
        let subclassed = s.subclassed.contains(&(hwnd as usize));
        if subclassed {
            note(s, hwnd as usize);
        }
        subclassed
    })
}

fn subclass(window: &dyn PlatformWindow) {
    let Some(hwnd) = hwnd_of(window) else { return };
    if unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) } == 0 {
        log::warn!("could not subclass a window for the ShareX cursors");
    } else {
        STATE.with_borrow_mut(|s| s.subclassed.insert(hwnd as usize));
    }
}

/// The top border of a window with its own title bar at `dpi`, in device pixels: what Avalonia keeps above the client
/// area of a window that extends it into the title bar (`ExtendClientAreaToDecorationsHint`, `WindowDecorations`
/// `BorderOnly`): `WindowImpl`'s `WM_NCCALCSIZE` takes the top of the frame `AdjustWindowRectExForDpi` gives a
/// `WS_BORDER` window, 1 px, where DWM draws the frame's top edge. GPUI's Windows backend keeps none
/// (`handle_calc_client_size`), so DWM drew that edge over the first row of the client area and the window was 1 px
/// shorter, its content 1 px higher (#1659).
pub(crate) fn own_title_bar_top_border(dpi: u32) -> i32 {
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { AdjustWindowRectExForDpi(&mut rect, WS_BORDER, 0, 0, dpi) } == 0 { 1 } else { -rect.top }
}

/// Subclasses the window a hook in [`CursorPlatform::open_window`] sees created, and gives it the top border of a
/// window with its own title bar ([`own_title_bar_top_border`]).
unsafe extern "system" fn cbt_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && code as u32 == HCBT_CREATEWND && state_alive() {
        let hwnd = wparam as HWND;
        // GPUI's normal window: top-level, no parent or owner, `WS_EX_APPWINDOW` (`WindowsWindow::new`). Anything else
        // created on the thread meanwhile (a child, a pop-up, a message-only window) isn't it.
        let create = unsafe { (*(lparam as *const CBT_CREATEWNDW)).lpcs };
        let top_level = !create.is_null() && unsafe {
            (*create).style as u32 & (WS_CHILD | WS_POPUP) == 0 && (*create).hwndParent.is_null() && (*create).dwExStyle & WS_EX_APPWINDOW != 0
        };
        let first = top_level && STATE.with_borrow_mut(|s| std::mem::take(&mut s.awaiting_own_title_bar));
        if first && unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) } != 0 {
            STATE.with_borrow_mut(|s| {
                s.subclassed.insert(hwnd as usize);
                s.top_border.insert(hwnd as usize);
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// The frame's look for the appearance ShareX asked for, or for the system's while it follows that.
fn frame_is_dark(frame: Option<WindowAppearance>, system: impl FnOnce() -> WindowAppearance) -> bool {
    is_dark(frame.unwrap_or_else(system))
}

/// GPUI's platform, unchanged but for the cursors. Every method passes through, the ones with default bodies too, so
/// the wrapped platform behaves as it does on its own.
struct CursorPlatform {
    inner: Rc<dyn Platform>,
}

/// Waits up to half a second while another program holds the clipboard, for example a clipboard manager reading the last
/// copy: GPUI tries once and only logs that it failed.
fn wait_for_clipboard() {
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
    for _ in 0..10 {
        // SAFETY: no pointers are passed, and it is closed only when it was opened here.
        if unsafe { OpenClipboard(None) }.is_ok() {
            let _ = unsafe { CloseClipboard() };
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

impl Platform for CursorPlatform {
    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let own_title_bar = options.titlebar.as_ref().is_some_and(|t| t.appears_transparent) && matches!(options.kind, gpui::WindowKind::Normal);
        // A pop-up (a menu, a tooltip) has no frame and no taskbar button to show an icon in.
        let iconed = !matches!(options.kind, gpui::WindowKind::PopUp);
        // A window with its own title bar is subclassed as it is created, so its frame has the top border from its
        // first `WM_NCCALCSIZE` on, before GPUI measures the frame and places the window by it.
        let hook = own_title_bar.then(|| unsafe { SetWindowsHookExW(WH_CBT, Some(cbt_proc), std::ptr::null_mut(), GetCurrentThreadId()) });
        STATE.with_borrow_mut(|s| s.awaiting_own_title_bar = hook.is_some_and(|h| !h.is_null()));
        let opened = self.inner.open_window(handle, options);
        STATE.with_borrow_mut(|s| s.awaiting_own_title_bar = false);
        if let Some(hook) = hook.filter(|h| !h.is_null()) {
            unsafe { UnhookWindowsHookEx(hook) };
        }
        let window = opened?;
        subclass(window.as_ref());
        if let Some(hwnd) = hwnd_of(window.as_ref()) {
            STATE.with_borrow_mut(|s| s.handles.insert(hwnd as usize, handle));
        }
        // GPUI has just given the frame the system's look, from the same place (`WindowsWindow::new`).
        if let Some(appearance) = STATE.with_borrow(|s| s.frame)
            && let Some(hwnd) = hwnd_of(window.as_ref())
        {
            set_dark_frame(hwnd, is_dark(appearance));
        }
        // GPUI has registered no callbacks on the new window yet, so its window procedure can be entered here.
        if iconed && let Some(hwnd) = hwnd_of(window.as_ref()) {
            set_icons(hwnd);
            STATE.with_borrow_mut(|s| {
                if s.subclassed.contains(&(hwnd as usize)) {
                    s.iconed.insert(hwnd as usize);
                }
            });
        }
        Ok(window)
    }

    /// ShareX's theme for the windows' frames (`theme::resolve_and_set_frame`), or `None` to follow the system's.
    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance);
        let dark = frame_is_dark(appearance, || self.inner.window_appearance());
        let windows: Vec<usize> = STATE.with_borrow_mut(|s| {
            s.frame = appearance;
            s.subclassed.iter().copied().collect()
        });
        let message = frame_message();
        if message != 0 {
            for hwnd in windows {
                unsafe { PostMessageW(hwnd as HWND, message, usize::from(dark), 0) };
            }
        }
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        let (style, shown) = translate(style);
        self.inner.set_cursor_style(style);
        style_changed(style, shown, self.inner.is_cursor_visible());
    }

    // Everything else passes through.

    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.inner.text_system()
    }
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching);
    }
    fn quit(&self) {
        self.inner.quit()
    }
    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request)
    }
    fn request_windowing(&self, request: WindowingRequest) -> Task<anyhow::Result<()>> {
        self.inner.request_windowing(request)
    }
    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>) {
        self.inner.restart(binary_path, arguments)
    }
    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps)
    }
    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy)
    }
    fn hide(&self) {
        self.inner.hide()
    }
    fn hide_other_apps(&self) {
        self.inner.hide_other_apps()
    }
    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps()
    }
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display()
    }
    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback)
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.inner.active_window()
    }
    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }
    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }
    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }
    fn open_url(&self, url: &str) {
        self.inner.open_url(url)
    }
    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback)
    }
    fn register_url_scheme(&self, url: &str) -> Task<anyhow::Result<()>> {
        self.inner.register_url_scheme(url)
    }
    fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>> {
        self.inner.prompt_for_paths(options)
    }
    fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>> {
        self.inner.prompt_for_new_path(directory, suggested_name)
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }
    fn reveal_path(&self, path: &Path) {
        self.inner.reveal_path(path)
    }
    fn open_with_system(&self, path: &Path) {
        self.inner.open_with_system(path)
    }
    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback)
    }
    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback)
    }
    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback)
    }
    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback)
    }
    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback)
    }
    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback)
    }
    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }
    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap)
    }
    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }
    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap)
    }
    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action)
    }
    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path)
    }
    fn update_jump_list(&self, menus: Vec<MenuItem>, entries: Vec<SmallVec<[PathBuf; 2]>>) -> Task<Vec<SmallVec<[PathBuf; 2]>>> {
        self.inner.update_jump_list(menus, entries)
    }
    // The three below have defaults in the trait, so leaving one out would still build and hide GPUI's own answer.
    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }
    fn text_scale_factor(&self) -> f32 {
        self.inner.text_scale_factor()
    }
    fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_text_scale_factor_change(callback)
    }
    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback)
    }
    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback)
    }
    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback)
    }
    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }
    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback)
    }
    fn prevent_idle_sleep(&self, reason: &str) -> Task<anyhow::Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }
    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }
    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback)
    }
    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name)
    }
    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification)
    }
    fn dismiss_system_notification(&self, tag: &str) -> Task<()> {
        self.inner.dismiss_system_notification(tag)
    }
    fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>) {
        self.inner.on_system_notification_response(callback)
    }
    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }
    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }
    fn app_path(&self) -> anyhow::Result<PathBuf> {
        self.inner.app_path()
    }
    fn path_for_auxiliary_executable(&self, name: &str) -> anyhow::Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }
    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves()
    }
    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        wait_for_clipboard();
        self.inner.read_from_clipboard()
    }
    fn write_to_clipboard(&self, item: ClipboardItem) {
        wait_for_clipboard();
        self.inner.write_to_clipboard(item)
    }
    fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>> {
        self.inner.read_from_clipboard_async()
    }
    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<anyhow::Result<()>> {
        self.inner.write_credentials(url, username, password)
    }
    fn read_credentials(&self, url: &str) -> Task<anyhow::Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }
    fn delete_credentials(&self, url: &str) -> Task<anyhow::Result<()>> {
        self.inner.delete_credentials(url)
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }
    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, SelectObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyCursor, DrawIconEx};

    /// Draws the cursor over white and checks the soft edges of a scaled cursor blend as straight alpha, the way
    /// `CustomCursor::image` makes them.
    #[test]
    fn scaled_cursors_draw_with_their_alpha() {
        for kind in CustomCursor::ALL {
            let image = kind.image(1.5).unwrap();
            // Black and white blend the same either way; a grey soft pixel tells straight from premultiplied alpha.
            let telling = |p: &image::Rgba<u8>| {
                let a = p[3] as f32 / 255.0;
                let c = p[0] as f32;
                p[3] < 255 && ((c + 255.0 * (1.0 - a)).min(255.0) - (c * a + 255.0 * (1.0 - a))).abs() > 10.0
            };
            assert!(image.image.pixels().any(telling), "{kind:?} has no soft grey pixel to check");
            let cursor = create_cursor(&image).unwrap();
            let (w, h) = image.image.dimensions();
            unsafe {
                let mut bmi: BITMAPINFO = std::mem::zeroed();
                bmi.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                };
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                let mut bits = std::ptr::null_mut();
                let target = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
                let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
                px.fill(255);
                let old = SelectObject(dc, target);
                assert_ne!(DrawIconEx(dc, 0, 0, cursor, w as i32, h as i32, 0, std::ptr::null_mut(), DI_NORMAL), 0);
                for (i, p) in image.image.pixels().enumerate() {
                    let a = p[3] as f32 / 255.0;
                    for c in 0..3 {
                        let want = p[2 - c] as f32 * a + 255.0 * (1.0 - a);
                        let got = px[i * 4 + c] as f32;
                        assert!((got - want).abs() <= 3.0, "{kind:?} pixel {i}: {got} for {want}");
                    }
                }
                SelectObject(dc, old);
                DeleteObject(target);
                DeleteDC(dc);
                DestroyCursor(cursor);
            }
        }
    }

    #[test]
    fn the_frame_follows_the_theme_then_the_system() {
        let system = |a: WindowAppearance| move || a;
        // A theme ShareX chose wins over the system's mode, either way round (#1649).
        assert!(frame_is_dark(Some(WindowAppearance::Dark), system(WindowAppearance::Light)));
        assert!(!frame_is_dark(Some(WindowAppearance::Light), system(WindowAppearance::Dark)));
        // Following the system's theme, the frame takes the system's mode.
        assert!(frame_is_dark(None, system(WindowAppearance::VibrantDark)));
        assert!(!frame_is_dark(None, system(WindowAppearance::Light)));
    }

    /// The attribute set on a window reads back from DWM (a hidden window of the system's `Static` class, never shown).
    #[test]
    fn a_frame_takes_the_dark_and_the_light_look() {
        use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW};
        let class: Vec<u16> = "Static".encode_utf16().chain([0]).collect();
        let hwnd = unsafe {
            CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_OVERLAPPEDWINDOW, 0, 0, 200, 100, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        assert!(!hwnd.is_null());
        let read = || {
            let mut value = -1i32;
            let hr = unsafe {
                DwmGetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw mut value).cast(), size_of::<i32>() as u32)
            };
            (hr >= 0).then_some(value)
        };
        for dark in [true, false, true] {
            assert!(set_dark_frame(hwnd, dark), "DWM refused the attribute");
            // Windows before 11 can't read the attribute back; setting it is all there is to check there.
            if let Some(value) = read() {
                assert_eq!(value, i32::from(dark));
            }
        }
        unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn view_styles_translate_for_gpui() {
        assert_eq!(translate(CursorStyle::Crosshair), (CursorStyle::Crosshair, Some(Shown::ShareX(CustomCursor::Crosshair))));
        assert_eq!(translate(CursorStyle::ClosedHand), (CursorStyle::ClosedHand, Some(Shown::ShareX(CustomCursor::ClosedHand))));
        assert_eq!(translate(SYSTEM_CROSSHAIR), (CursorStyle::Crosshair, None));
        assert_eq!(translate(SIZE_ALL), (CursorStyle::Arrow, Some(Shown::SizeAll)));
        assert_eq!(translate(HIDDEN), (CursorStyle::Arrow, Some(Shown::Hidden)));
        assert_eq!(translate(CursorStyle::PointingHand), (CursorStyle::PointingHand, None));
    }

    /// Arabic, Hebrew and Persian through GPUI Fast's DirectWrite layout read from the right: a word's first letter is its
    /// rightmost glyph, and in a mixed caption the Latin text stays on the left and the number left of the Arabic.
    #[test]
    fn right_to_left_text_reads_from_the_right() {
        let text_system = gpui::platform::current_platform(false).text_system();
        let font_id = text_system.font_id(&crate::fonts::font("Segoe UI")).unwrap();
        let layout = |text: &str| {
            let runs = [gpui::FontRun { len: text.len(), font_id }];
            let layout = text_system.layout_line(text, gpui::px(20.0), &runs);
            let glyphs: Vec<(usize, f32)> = layout
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter())
                .map(|g| (g.index, f32::from(g.position.x)))
                .collect();
            assert!(glyphs.windows(2).all(|w| w[0].1 <= w[1].1), "{text:?} glyphs left to right: {glyphs:?}");
            glyphs
        };
        for word in ["مرحبا", "שלום", "فارسی"] {
            let indices: Vec<usize> = layout(word).iter().map(|g| g.0).collect();
            let mut logical = indices.clone();
            logical.sort_unstable();
            logical.reverse();
            assert_eq!(indices, logical, "{word:?}");
        }
        let text = "ShareX مرحبا 123";
        let indices: Vec<usize> = layout(text).iter().map(|g| g.0).collect();
        let arabic = text.find('م').unwrap();
        let digits = text.find('1').unwrap();
        assert_eq!(indices[..7], [0, 1, 2, 3, 4, 5, 6], "ShareX and its space first");
        assert_eq!(indices[7..10], [digits, digits + 1, digits + 2], "then the number, left to right");
        assert_eq!(*indices.last().unwrap(), arabic, "the Arabic word ends with its first letter");
        // Persian's zero width non-joiner opens no gap: "ب" starts where "ه" before it ends.
        let text = "به\u{200c}صورت";
        let laid = text_system.layout_line(text, gpui::px(20.0), &[gpui::FontRun { len: text.len(), font_id }]);
        let glyph = |index: usize| laid.runs.iter().flat_map(|r| r.glyphs.iter()).find(|g| g.index == index).unwrap().clone();
        let (beh, heh) = (glyph(0), glyph(2));
        let units = text_system.font_metrics(font_id).units_per_em as f32;
        let heh_advance = text_system.advance(font_id, heh.id).unwrap().width * 20.0 / units;
        let gap = f32::from(beh.position.x) - f32::from(heh.position.x) - heh_advance;
        assert!(gap.abs() < 0.01, "{gap} between the letters: {:?}", layout(text));
        let latin = layout("Application settings");
        assert_eq!(latin.len(), "Application settings".len());
    }
}
