//! Window operations GPUI does not offer, for dialogs: who owns a window, keeping it on top or off the taskbar,
//! disabling its owner, and its place in desktop pixels. Windows has them all; X11 keeps a window on top and off the
//! taskbar for every window (`super::x11`), and its owner and place for the windows ShareX places itself (the `placed_`
//! functions); macOS keeps a window on top (`super::macos_window`); elsewhere they do nothing (and say so in their return
//! value) and the caller falls back on what GPUI does.

use gpui::{App, Window};

#[cfg(windows)]
use windows_sys::Win32::Foundation::HWND;

#[cfg(windows)]
pub(super) fn hwnd(window: &(impl raw_window_handle::HasWindowHandle + ?Sized)) -> Option<HWND> {
    use raw_window_handle::RawWindowHandle;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// The window's native handle (`HWND` on Windows), or 0 where it has none to compare with other windows.
pub fn native_handle(window: &Window) -> isize {
    #[cfg(windows)]
    {
        hwnd(window).map_or(0, |h| h as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        0
    }
}

/// The id the system's window list knows this window by: the `HWND` on Windows, the X window on X11, the window's
/// number on macOS; 0 on Wayland, where no window list names it.
pub fn system_handle(window: &Window) -> isize {
    #[cfg(target_os = "macos")]
    if let Some(number) = super::macos_window::window_number(window) {
        return number;
    }
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()) {
        Some(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        Some(RawWindowHandle::Xlib(h)) => h.window as isize,
        Some(RawWindowHandle::Xcb(h)) => h.window.get() as isize,
        _ => 0,
    }
}

/// The platform's shortcut that closes the key window ([`crate::close_shortcut`], #1531): Cmd+W on macOS, where a
/// Window menu's Close item has it; none elsewhere (the C# app has none, and Alt+F4 is the system's own).
pub const CLOSE_WINDOW_KEYS: Option<&str> = if cfg!(target_os = "macos") { Some("cmd-w") } else { None };

/// Closes the app's key window as its close button does, so the window's `on_window_should_close` still saves or asks
/// first; a window without a close button (a capture overlay, a pinned image) is left alone. Only macOS binds a
/// shortcut to this ([`CLOSE_WINDOW_KEYS`]); elsewhere it does nothing.
pub fn close_key_window_like_close_button() {
    #[cfg(target_os = "macos")]
    super::macos_window::perform_close_key_window();
}

/// Whether the system shows an application menu bar, where ShareX puts an Edit menu ([`crate::edit_menu`], #1521):
/// macOS only.
pub const HAS_APP_MENU_BAR: bool = cfg!(target_os = "macos");

/// The Edit menu's Undo (`redo` false) or Redo for a system panel that is the key window (a save or open panel), whose
/// text field would not get it from GPUI's menu. True when it went there; false, doing nothing, when the key window is
/// ShareX's own or there is no menu bar.
pub fn undo_in_system_panel(redo: bool) -> bool {
    #[cfg(target_os = "macos")]
    return super::macos_window::undo_in_system_key_window(redo);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = redo;
        false
    }
}

/// Closes a window without the system's closing animation, so that it is off the screen as soon as it is closed (#1511,
/// the transparent region capture's selection windows, which a screenshot follows): on macOS GPUI's pop-ups fade out.
/// Elsewhere it does nothing, as a window has no such animation to wait for. Returns false when it did nothing.
pub fn close_without_animation(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    return super::macos_window::close_without_animation(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

/// Brings a window forward with an xdg-activation token that another process got from the compositor (#1427): a second
/// launch of ShareX, started from a key binding or a launcher, has the user's last input, and the running copy has none,
/// so on Wayland a plain `activate_window` is refused (sway). Wayland only, through ShareX's copy of GPUI Fast's Linux
/// platform (`gpui_linux::window_activation`); X11, Windows and macOS do nothing. Returns whether the request was sent,
/// and the compositor may still refuse it. The token is not checked here beyond what the hook does (1 to 512 bytes of
/// printable ASCII) and is never logged. The caller still activates the window the usual way: that is what a refusal or a
/// system without the hook falls back on.
pub fn activate_with_token(window: &Window, token: &str) -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::linux_drop::drop_window(window).is_some_and(|target| gpui_platform_linux::window_activation::activate(target, token))
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, token);
        false
    }
}

/// Keeps a window above the others (`Topmost`). Like Avalonia, this does not activate it. On X11 as Avalonia's X11
/// backend sets it (`_NET_WM_STATE_ABOVE`, #1658), which a window manager may ignore (i3 does). Wayland has no request
/// for it, so there it does nothing.
pub fn set_topmost(window: &mut Window, topmost: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        if let Some(h) = hwnd(window) {
            unsafe {
                SetWindowPos(h, if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if !super::macos_window::set_topmost(window, topmost) {
        log::warn!("always on top: the window has no AppKit window yet");
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if !super::x11::set_topmost(window, topmost) {
        // Wayland. The Actions toolbar and a pinned image call this on every open, so this isn't worth a warning.
        log::debug!("always on top: Wayland has no request for it");
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    let _ = (window, topmost);
}

/// Takes the maximize button off a window that can still be resized (`CanResize="True"`, `CanMaximize="False"`):
/// GPUI gives every resizable window one. A double click on its title bar then doesn't maximize it either. Call it in
/// the `open_window` builder, before the window is first drawn: the frame takes the style as it is painted, so no
/// `SetWindowPos` (which GPUI can't take inside an update, #1039) is needed. Returns whether it was handled (Windows
/// only; elsewhere the window manager decides, and a maximum size ([`crate::set_max_size`]) still holds the window to
/// it on X11, Wayland and macOS).
pub fn disable_maximize(window: &Window) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_STYLE, WS_MAXIMIZEBOX};
        let Some(h) = hwnd(window) else { return false };
        unsafe {
            let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
            if style & WS_MAXIMIZEBOX != 0 {
                SetWindowLongPtrW(h, GWL_STYLE, (style & !WS_MAXIMIZEBOX) as isize);
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        false
    }
}

/// A window that another window can belong to (`ShowDialog(owner)`): its `HWND` on Windows, its X window on X11
/// ([`placed_owner`]), its window number on macOS.
#[derive(Clone, Copy)]
pub struct Owner(
    #[cfg(windows)] HWND,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))] u32,
    #[cfg(target_os = "macos")] isize,
);

pub fn owner(window: &Window) -> Option<Owner> {
    #[cfg(windows)]
    {
        hwnd(window).map(Owner)
    }
    #[cfg(target_os = "macos")]
    {
        super::macos_window::window_number(window).map(Owner)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = window;
        None
    }
}

/// Makes `window` belong to `owner`, so Windows keeps it above its owner. An owner that is always on top is in the
/// layer above all other windows, so the window joins that layer too. On X11, for an owner from [`placed_owner`], that
/// is `WM_TRANSIENT_FOR`, left out when the owner isn't on screen (`super::x11::set_owner`). On macOS the window becomes
/// the owner's child window, which AppKit keeps above it, at the owner's level when that is higher; the owner can't be
/// closed or minimised until it closes (`super::macos_window::attach_to_owner`), as for C#'s `ShowDialog(owner)`.
pub fn set_owner(window: &mut Window, owner: Owner) {
    attach(window, owner, true);
}

/// [`set_owner`] for a window C# shows with `Show(owner)`, not `ShowDialog` (the icon pack prompt): on macOS its owner
/// can still be closed and minimised while it is open. The same as [`set_owner`] elsewhere.
pub fn set_modeless_owner(window: &mut Window, owner: Owner) {
    attach(window, owner, false);
}

/// Before ShareX hides `window` without closing it (to the tray, or out of a screenshot), which on macOS and Linux is a
/// minimise: takes its [`set_modeless_owner`] dialogs off it so they stay on screen, as a window shown with C#'s
/// `Show(owner)` does when Windows hides its owner. On macOS they go back on it when it comes out of the Dock
/// (`super::macos_window::release_modeless_dialogs`). On X11, where window managers that iconify a transient window
/// with its owner (openbox, xfwm4, metacity) took them along (#1618), `WM_TRANSIENT_FOR` comes off until
/// [`restore_modeless_dialogs`] (`super::x11::release_modeless_dialogs`). On Windows it does nothing, as hiding the owner
/// leaves them shown, and on Wayland ShareX gives a window no owner.
pub fn release_modeless_dialogs(window: &Window) {
    #[cfg(target_os = "macos")]
    super::macos_window::release_modeless_dialogs(window);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    super::x11::release_modeless_dialogs(window);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    let _ = window;
}

/// Puts the dialogs [`release_modeless_dialogs`] took off `window` back on it once it is shown again: call it when the
/// window becomes active, however it came back. On X11 they are its transient windows again, in front of it
/// (`super::x11::restore_modeless_dialogs`); macOS does this itself when the window comes out of the Dock, and elsewhere
/// there is nothing to put back.
pub fn restore_modeless_dialogs(window: &Window) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    super::x11::restore_modeless_dialogs(window);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = window;
}

fn attach(window: &mut Window, owner: Owner, modal: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWLP_HWNDPARENT, GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, WS_EX_TOPMOST,
        };
        if let Some(h) = hwnd(window) {
            unsafe {
                SetWindowLongPtrW(h, GWLP_HWNDPARENT, owner.0 as isize);
                if GetWindowLongPtrW(owner.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 {
                    SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    super::x11::set_owner(window, owner.0, !modal);
    #[cfg(target_os = "macos")]
    if !super::macos_window::attach_to_owner(window, owner.0, modal) {
        log::warn!("dialog owner: the window or its owner has no AppKit window");
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    let _ = (window, owner);
    #[cfg(not(target_os = "macos"))]
    let _ = modal;
}

/// A hidden window that owns the windows that have no owner of their own but stay off the taskbar, as Avalonia's
/// `OffscreenParentWindow` does for `ShowInTaskbar="False"`: Windows lists every visible window without an owner
/// there. Created once, on the UI thread, and never shown. None where there is no such thing (or it can't be made).
pub fn hidden_owner() -> Option<Owner> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};
        thread_local! {
            static HIDDEN: isize = {
                // A system class (`STATIC`) needs no registration; a popup without `WS_VISIBLE` is never shown.
                let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
                let h = unsafe {
                    CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
                };
                if h.is_null() {
                    log::warn!("could not create the hidden owner window");
                }
                h as isize
            };
        }
        HIDDEN.with(|h| (*h != 0).then_some(Owner(*h as HWND)))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether a window, by its native handle, is the system's foreground window (`GetForegroundWindow`): `None` where
/// that isn't known (elsewhere than on Windows). GPUI's active window on Windows is the thread's (`GetActiveWindow`),
/// which a window of a program in the background can still be.
pub fn is_foreground(native_handle: isize) -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        Some(native_handle != 0 && unsafe { GetForegroundWindow() } as isize == native_handle)
    }
    #[cfg(not(windows))]
    {
        let _ = native_handle;
        None
    }
}

/// Lets a window take the user's input or not (`EnableWindow`), by its native handle, as Avalonia disables a window
/// while a dialog it owns is open (`ShowDialog(owner)`). A disabled window gets no clicks, hover or drops; a click on
/// it brings its dialog to the front instead. Returns whether it was handled (Windows only; elsewhere the window
/// ignores input itself).
pub fn set_window_enabled(native_handle: isize, enabled: bool) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
        if native_handle == 0 {
            return false;
        }
        unsafe { EnableWindow(native_handle as HWND, enabled.into()) };
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (native_handle, enabled);
        false
    }
}

/// Takes a window off the taskbar (`ShowInTaskbar="False"`). On Windows GPUI gives every window `WS_EX_APPWINDOW`,
/// which puts even an owned window there; a window without an owner also needs one ([`hidden_owner`]). The taskbar only
/// reads the style when a window is shown, so a visible window's button is removed through the taskbar
/// (`ITaskbarList::DeleteTab`) rather than by hiding and showing it again: this runs inside GPUI's `open_window`, where
/// GPUI fails to draw a window shown again and to take in its activation (#1039). Only if that fails is it hidden and
/// shown. On X11 as Avalonia's X11 backend does it, with `_NET_WM_STATE_SKIP_TASKBAR` alone (#1658): the window stays
/// on the pager. Returns whether it was handled (Windows and X11; macOS keeps the Dock entry (D048), and Wayland has no
/// request for it).
pub fn hide_from_taskbar(window: &Window) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, IsWindowVisible, SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, SW_HIDE, SW_SHOW, WS_EX_APPWINDOW,
        };
        let Some(h) = hwnd(window) else { return false };
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            if ex & WS_EX_APPWINDOW != 0 {
                let visible = IsWindowVisible(h) != 0;
                SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !WS_EX_APPWINDOW) as isize);
                if visible && !delete_taskbar_tab(h as isize) {
                    ShowWindow(h, SW_HIDE);
                    ShowWindow(h, SW_SHOW);
                }
            }
        }
        true
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::skip_taskbar(window)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        false
    }
}

/// Removes a window's taskbar button (`ITaskbarList::DeleteTab`); whether it worked.
#[cfg(windows)]
fn delete_taskbar_tab(native_handle: isize) -> bool {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    // GPUI has initialized COM (`OleInitialize`) on its UI thread, where this runs.
    unsafe {
        let Ok(list) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else { return false };
        list.HrInit().is_ok() && list.DeleteTab(windows::Win32::Foundation::HWND(native_handle as _)).is_ok()
    }
}

/// A window's position and size in desktop pixels (x, y, width, height).
pub fn window_rect(window: &Window) -> Option<(i32, i32, i32, i32)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let h = hwnd(window)?;
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        (unsafe { GetWindowRect(h, &mut r) } != 0).then(|| (r.left, r.top, r.right - r.left, r.bottom - r.top))
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Moves and sizes a window in desktop pixels (x, y, width, height), keeping its place in the z-order. On Windows it
/// happens right after the current event: moving the window inside it makes Windows report the new size while GPUI is
/// still busy with the event, so GPUI would drop that report and keep drawing the old size.
pub fn set_window_rect(window: &mut Window, rect: (i32, i32, i32, i32), cx: &mut App) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        if let Some(h) = hwnd(window) {
            cx.foreground_executor()
                .spawn(async move {
                    unsafe {
                        SetWindowPos(h, std::ptr::null_mut(), rect.0, rect.1, rect.2, rect.3, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                })
                .detach();
        }
    }
    #[cfg(not(windows))]
    {
        // Without desktop coordinates, only the size follows, in the window's own scale.
        let _ = cx;
        let scale = window.scale_factor();
        resize_window(window, gpui::size(gpui::px(rect.2 as f32 / scale), gpui::px(rect.3 as f32 / scale)));
    }
}

/// Whether a window is minimized (`WindowState.Minimized`), which GPUI doesn't say: Windows. `false` elsewhere.
pub fn is_minimized(window: &Window) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
        // SAFETY: the handle is this window's own.
        hwnd(window).is_some_and(|h| unsafe { IsIconic(h) } != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        false
    }
}

/// Whether the system shows the window maximized now and GPUI has laid it out at that size, where it is known
/// (Windows: visible, zoomed, and the client area the size of GPUI's viewport). GPUI there reports a window that opens
/// maximized as maximized from its first frame, before it has drawn at the maximized size; a placement made before
/// then is undone as the window settles. `None` elsewhere.
pub fn shown_maximized(window: &Window) -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible, IsZoomed};
        let h = hwnd(window)?;
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: the handle is this window's own.
        let shown = unsafe { IsWindowVisible(h) != 0 && IsZoomed(h) != 0 && GetClientRect(h, &mut r) != 0 };
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let laid_out = (f32::from(viewport.width) * scale - r.right as f32).abs() <= 1.0
            && (f32::from(viewport.height) * scale - r.bottom as f32).abs() <= 1.0;
        Some(shown && laid_out)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// [`set_window_rect`] for a window that may be maximized: it is made normal first (`WindowState.Normal`), then moved
/// and sized, both right after the current event. Windows only (GPUI's zoom only maximizes there); elsewhere nothing
/// happens, see [`restore_and_resize`].
pub fn set_normal_window_rect(window: &mut Window, rect: (i32, i32, i32, i32), cx: &mut App) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsZoomed, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE};
        if let Some(h) = hwnd(window) {
            // Restoring sends the window its new size at once, which GPUI must not get while it is busy with an event.
            cx.foreground_executor()
                .spawn(async move {
                    // SAFETY: `h` is this window's own handle.
                    unsafe {
                        if IsZoomed(h) != 0 {
                            ShowWindow(h, SW_RESTORE);
                        }
                        SetWindowPos(h, std::ptr::null_mut(), rect.0, rect.1, rect.2, rect.3, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                })
                .detach();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, rect, cx);
    }
}

/// Makes a maximized window normal (GPUI's zoom toggles it outside Windows) and gives it the client `size` (logical
/// pixels) once the system has restored it, where the system places it. On Windows it only sets the size; use
/// [`set_normal_window_rect`] there.
pub fn restore_and_resize(window: &mut Window, size: gpui::Size<gpui::Pixels>) {
    if cfg!(not(windows)) && window.is_maximized() {
        window.zoom_window();
        // The restored size comes from the system after the toggle; the asked size follows it.
        window.on_next_frame(move |window, _| window.on_next_frame(move |window, _| resize_window(window, size)));
        return;
    }
    resize_window(window, size);
}

/// Resizes a window to `size` (logical pixels), as `Window::resize` does, so that the compositor takes the new size on
/// Wayland too. There GPUI sends the new window geometry at once but gives the buffer its new size a moment later, and
/// sway takes the geometry from the commit that sets it, clipped to that commit's buffer: a window that sizes to its
/// content right after it opens (the editors' dialogs) stayed at its first height, cut off, while GPUI drew it at the new
/// one. Once the window has drawn at `size`, the same size is asked for again, which sends the geometry with a buffer of
/// that size. Meant for toplevel windows: on a Wayland popup the second resize would move it again.
pub fn resize_window(window: &mut Window, size: gpui::Size<gpui::Pixels>) {
    window.resize(size);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if !super::x11::is_x11(window) {
        // The first frame may still draw the old buffer (GPUI resizes it in a task of its own); the one after has it.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, _| {
                if window.viewport_size() == size {
                    window.resize(size);
                    window.refresh();
                }
            });
        });
    }
}

/// [`resize_window`] for a window that opened centred and now takes its content's size: on macOS its centre stays
/// where it opened (GPUI's resize keeps the top left corner there, and ShareX can't move a window by desktop
/// coordinates on macOS, [`window_rect`]). Elsewhere it is [`resize_window`].
pub fn resize_window_about_center(window: &mut Window, size: gpui::Size<gpui::Pixels>, cx: &App) {
    #[cfg(target_os = "macos")]
    if super::macos_window::resize_about_center(window, size, cx) {
        return;
    }
    let _ = cx;
    resize_window(window, size);
}

/// A rectangle in desktop pixels: x, y, width, height.
pub type Rect = (i32, i32, i32, i32);

/// The kind of window for a frameless window the user moves and types into (a pinned image): GPUI's popup, except on
/// Linux. There a popup is an override-redirect window on X11, which the window manager never moves or focuses, so
/// dragging it and its keys did nothing (#1166, #1167); a normal window made frameless with [`make_frameless`] is moved
/// and focused like any other. On Wayland both kinds are the same toplevel.
pub fn frameless_kind() -> gpui::WindowKind {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        gpui::WindowKind::Normal
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        gpui::WindowKind::PopUp
    }
}

/// The kind of window for a modal dialog of the window that has the keyboard (Avalonia's `ShowDialog(owner)`), opened
/// from that window, such as a pinned image's options: GPUI's dialog on X11, a normal window elsewhere.
/// - X11: GPUI maps a window before the app can set anything on it, so a tiling window manager (i3) has already tiled a
///   normal window by the time [`set_owner`] makes it transient (#1184). A dialog is transient for the window with the
///   keyboard, of type `_NET_WM_WINDOW_TYPE_DIALOG` and `_NET_WM_STATE_MODAL` before its map, which every window
///   manager floats above its owner, and GPUI keeps the owner's input from the app while it is open, as `ShowDialog` does.
/// - Wayland: a normal toplevel for now. GPUI's dialog there would be a child of the window with the keyboard, modal
///   through `xdg_dialog_v1`, which hasn't been tried on a compositor yet (D120).
/// - Windows and macOS: a normal window, which [`set_owner`] makes the owner's. GPUI's dialog there is another window
///   style (on Windows a popup without a taskbar button that disables the thread's active window; on macOS a panel).
pub fn owned_dialog_kind() -> gpui::WindowKind {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::x11_session() {
        return gpui::WindowKind::Dialog;
    }
    gpui::WindowKind::Normal
}

/// Makes a window of [`frameless_kind`] frameless and keeps it off the taskbar, and above the others with `topmost`, on
/// X11, where it is a normal window the window manager would frame and list. Elsewhere it already is all that (on
/// Windows `make_menu_popup` in the app takes its frame), and this does nothing.
pub fn make_frameless(window: &mut Window, topmost: bool) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::make_frameless(window) && topmost {
        super::x11::set_topmost(window, true);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (window, topmost);
}

/// A watch for where the left button goes up on the screen, for a drag ShareX moves itself ([`watch_left_release`]).
pub struct LeftRelease {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    watch: super::x11_record::ReleaseWatch,
}

impl LeftRelease {
    /// Where the button went up (desktop pixels), waiting up to `timeout` for the server to say.
    pub fn at(&self, timeout: std::time::Duration) -> Option<(i32, i32)> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.watch.release(timeout)
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            let _ = timeout;
            None
        }
    }
}

/// Starts watching for the held left button's release, without waiting. On X11 through the RECORD
/// extension, which says where the release was even when it is handled after the pointer moved on (#1183). Without
/// RECORD, or when the button was already up, [`LeftRelease::at`] says nothing. `None` off X11.
pub fn watch_left_release() -> Option<LeftRelease> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        if !super::x11::x11_session() {
            return None;
        }
        super::x11_record::ReleaseWatch::start().map(|watch| LeftRelease { watch })
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// Whether the window manager decides where a new window goes (X11: GPUI doesn't say its place was asked for), so a
/// window ShareX places itself is moved there with [`set_placed_window_rect`] once it is open. Windows and macOS open
/// it where GPUI asks; Wayland lets no client place a window.
pub fn wm_places_windows(window: &Window) -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::is_x11(window)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        false
    }
}

/// The rectangle in desktop pixels of a window ShareX places itself because where it is belongs to what it does (a
/// pinned image, and its options window over it), or that another window is centred on (an owner,
/// [`crate::window_place::centered_on_owner`]): [`window_rect`], and on X11 too, from the X server, frame included.
/// [`window_rect`] itself stays `None` on X11, so the code that moves windows by it on Windows (the recording bars)
/// keeps leaving that to the window manager there. `None` on Wayland, which tells no client where
/// its windows are.
pub fn placed_window_rect(window: &Window) -> Option<Rect> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if let Some(rect) = super::x11::window_rect(window) {
        return Some(rect);
    }
    window_rect(window)
}

/// Whether the rectangle of a window that another is centred on ([`owner_rect`]) is in GPUI's points, the unit of
/// `Window::bounds`, rather than in desktop pixels: on macOS, which has no desktop pixels. Elsewhere the rectangle is
/// in the pixels of the window system (Windows, X11).
pub const OWNER_RECT_IN_POINTS: bool = cfg!(target_os = "macos");

/// The rectangle of a window another window is centred on (`WindowStartupLocation.CenterOwner`,
/// [`crate::window_place::centered_on_owner`]): [`placed_window_rect`] (Windows, X11), and on macOS, which tells GPUI
/// where a window is but has no desktop pixels, the window's frame from GPUI (`Window::bounds`, in points, the
/// title bar included, relative to its display as GPUI places windows). `None` on Wayland, which tells no client where
/// its windows are, so a dialog there is centred on the screen.
pub fn owner_rect(window: &Window) -> Option<Rect> {
    placed_window_rect(window).or_else(|| gpui_frame(window))
}

/// The window's frame as GPUI has it, where that is a window rectangle (macOS); `None` elsewhere.
fn gpui_frame(window: &Window) -> Option<Rect> {
    #[cfg(target_os = "macos")]
    {
        let bounds = window.bounds();
        let round = |v: gpui::Pixels| f32::from(v).round() as i32;
        Some((round(bounds.origin.x), round(bounds.origin.y), round(bounds.size.width), round(bounds.size.height)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        None
    }
}

/// The height the system adds above a titled window's client area (its title bar), in points, on macOS; 0 elsewhere,
/// where the frame is known after the window opens ([`crate::window_place::DisplayMetrics`] on Windows).
pub fn title_bar_height() -> f32 {
    #[cfg(target_os = "macos")]
    return super::macos_window::title_bar_height();
    #[cfg(not(target_os = "macos"))]
    0.0
}

/// How much of the top of a display its camera housing hides (the notch of a MacBook), in points: `display` is its
/// `CGDirectDisplayID`. 0 on the other platforms.
pub fn obscured_top(display: u32) -> f32 {
    #[cfg(target_os = "macos")]
    return super::macos_window::obscured_top(display.into());
    #[cfg(not(target_os = "macos"))]
    {
        let _ = display;
        0.0
    }
}

/// Moves a window's frame, title bar included, so its top left corner is at `(x, y)` in the coordinates of
/// `Window::bounds` ([`owner_rect`]), as GPUI's own `setFrameTopLeftPoint:` places a window it opens. Only macOS has
/// this ([`OWNER_RECT_IN_POINTS`]), as GPUI there can't move a window it has opened. The move happens on the main
/// thread's next turn, outside the current update (AppKit reports it to GPUI at once); a resize asked for after this
/// runs after it. False, doing nothing, elsewhere and when the window has no native window yet.
pub fn set_frame_origin_in_points(window: &Window, cx: &App, x: i32, y: i32) -> bool {
    move_frame_in_points(window, cx, gpui::point(gpui::px(x as f32), gpui::px(y as f32)), None)
}

/// [`set_frame_origin_in_points`] to a corner between whole points, as a window ShareX places over a region in
/// device pixels has at a scale of 2 (the screen recording window, #1632). With `display`, `origin` is in that
/// display's points (what `actions_toolbar::placement` gives, as GPUI opens a window on a display), so a window moved
/// onto another display lands there; without it, in the points of the display GPUI says the window is on.
pub fn move_frame_in_points(window: &Window, cx: &App, origin: gpui::Point<gpui::Pixels>, display: Option<gpui::DisplayId>) -> bool {
    #[cfg(target_os = "macos")]
    {
        let (x, y) = (f64::from(f32::from(origin.x)), f64::from(f32::from(origin.y)));
        match display {
            Some(display) => super::macos_window::set_frame_origin_on_display(window, cx, x, y, u64::from(display)),
            None => super::macos_window::set_frame_origin(window, cx, x, y),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, cx, origin, display);
        false
    }
}

/// Places a window that opened centred ([`crate::window_place`]) again now that its content gave it its client size
/// `size` (device pixels, `SizeToContent`), where the window manager places windows that ShareX centres on X11: as
/// Avalonia's X11 backend does, its frame's top left corner goes where its client area alone is centred
/// ([`crate::window_place::unframed_origin`]), and its client area takes `size`. Returns false elsewhere, where the
/// caller places it itself (Windows) or can't (macOS, Wayland).
pub fn place_unframed(window: &mut Window, startup: crate::window_place::Startup, size: (i32, i32)) -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::place_unframed(window, startup, size)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, startup, size);
        false
    }
}

/// [`place_unframed`] for a window that sizes to its content and is no taller than its screen (`FitToWorkingArea`): on
/// X11 a window taller than the working area of the monitor it lands on is cut to it, its top at the working area's top.
/// Returns the client height it got (device pixels); `None` elsewhere, as [`place_unframed`] returns false.
pub fn place_unframed_fitted(window: &mut Window, startup: crate::window_place::Startup, size: (i32, i32)) -> Option<i32> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::place_unframed_fitted(window, startup, size)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, startup, size);
        None
    }
}

/// Makes a window cover the whole screen it is on, the menu bar included, as the Region capture overlay must (#1505): on
/// macOS a borderless style, a level above the menu bar's and the screen's whole frame, applied right after the current
/// update. GPUI opens a window without a title bar in the titled style, whose frame AppKit keeps below the menu bar,
/// with rounded top corners. Returns false, doing nothing, elsewhere (the overlay covers its display as it opens) and
/// when the window has no native window yet.
pub fn cover_screen(window: &Window, cx: &App) -> bool {
    #[cfg(target_os = "macos")]
    return super::macos_window::cover_screen(window, cx);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, cx);
        false
    }
}

/// Has the system show a window's colours as the sRGB they are, so that a window with the frozen screen in it looks as
/// the screen does: macOS sends GPUI's colours to the display unconverted, more vivid on a wide-gamut one. Returns false,
/// doing nothing, elsewhere.
pub fn show_in_srgb(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    return super::macos_window::show_in_srgb(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

/// Moves and sizes a window that [`placed_window_rect`] gives the rectangle of: [`set_window_rect`], and on X11 the
/// window's frame goes to `rect` (and a window the window manager hasn't placed yet opens there; a frameless one keeps
/// that size, as Avalonia's `CanResize="False"` asks).
pub fn set_placed_window_rect(window: &mut Window, rect: Rect, cx: &mut App) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::set_window_rect(window, rect) {
        return;
    }
    set_window_rect(window, rect, cx);
}

/// Puts a popup exactly over `rect` (desktop pixels: x, y, width, height) on X11, where GPUI opens it 2 pixels to the
/// right of where it was asked, at its logical size times GPUI's scale. Elsewhere GPUI or the app's `make_menu_popup`
/// already places it, so this does nothing.
pub fn place_popup_exactly(window: &Window, rect: (i32, i32, i32, i32)) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::x11_session() {
        super::x11::place_override_redirect(window, rect);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (window, rect);
}

/// The monitors' bounds in desktop pixels as the system has them (x, y, width, height), where they can differ from the
/// capture crate's: X11 (RandR), whose monitors the capture crate rounds through a logical size at a fractional
/// scale. `None` elsewhere.
pub fn exact_monitor_rects() -> Option<Vec<(i32, i32, i32, i32)>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::monitors()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// The desktop pixel at the top left corner of a window's client area, as the X server has it now: X11. `None`
/// elsewhere, where the app's own monitor rectangles are exact.
pub fn window_origin(window: &Window) -> Option<(i32, i32)> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::x11_session() {
        return super::x11::window_origin(window);
    }
    let _ = window;
    None
}

/// Whether a window with a transparent background shows what is under it. It doesn't on X11 without a compositing
/// manager, where its transparent pixels are drawn opaque. Windows, macOS and Wayland always composite.
pub fn transparent_windows() -> bool {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::x11_session() {
        return super::x11::compositing() != Some(false);
    }
    true
}

/// [`owner`] for a window ShareX places itself, so a window it owns stays above it: on X11 too, where [`owner`] is
/// `None` for every other window.
pub fn placed_owner(window: &Window) -> Option<Owner> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if let Some(id) = super::x11::owner(window) {
        return Some(Owner(id));
    }
    owner(window)
}

/// The keyboard focus a full-screen overlay took on X11 ([`take_overlay_keyboard`]), to give back as it closes.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(dead_code))]
pub struct TakenKeyboard {
    window: u32,
    previous: u32,
}

impl TakenKeyboard {
    /// Gives the keyboard back to the window that had it, when the focus is still the overlay's (or fell to the root
    /// as the overlay went), as Windows activates the window under a closed one.
    pub fn give_back(self) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        super::x11::give_back_keyboard_focus(self.window, self.previous);
    }

    /// Moves the keyboard to another of the same capture's overlays (`window`: the one a press landed on, with one
    /// overlay per monitor), keeping the window to give it back to. X sends the keys to the window with the input
    /// focus, so without this a text box on another monitor's overlay got its keys through the first overlay.
    pub fn move_to(&mut self, window: &mut Window) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(id) = super::x11::owner(window).filter(|id| *id != self.window) {
            if super::x11::take_keyboard_focus(window).is_some() {
                self.window = id;
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = window;
    }
}

/// Opens the app's own X connection as GPUI starts, on its X11 backend, so [`x11_desktop_scale`] compares the X screen
/// with GPUI's display at the same size even when RandR resizes the screen before the first overlay opens. Nothing
/// elsewhere.
pub fn connect_x11_early() {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    super::x11::connect_early();
}

/// Desktop pixels a GPUI pixel on GPUI's X11 display `display`, which is an X screen: the screen's width over the
/// display's, as GPUI divides the one by its own scale. `None` without an X connection, and off Linux and FreeBSD. Only
/// meaningful where GPUI's displays are X screens (its X11 backend), so callers check that first.
pub fn x11_desktop_scale(display: gpui::Bounds<gpui::Pixels>) -> Option<f32> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::desktop_scale(display)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = display;
        None
    }
}

/// Gives a full-screen overlay (`WindowKind::PopUp`: the screen color picker, the ruler, the monitor test) the keyboard
/// on X11, where it is override-redirect: no window manager focuses one and GPUI's `focus` option does nothing there,
/// so its Escape went to the window that had the focus and the overlay stayed open. On Windows it brings the overlay
/// to the front ([`bring_overlay_forward`]). `None` everywhere but X11: macOS activates the window as it opens, and a
/// Wayland compositor gives a layer surface the keyboard it asks for.
pub fn take_overlay_keyboard(window: &mut Window, cx: &App) -> Option<TakenKeyboard> {
    bring_overlay_forward(window, cx);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let id = super::x11::owner(window)?;
        super::x11::take_keyboard_focus(window).map(|previous| TakenKeyboard { window: id, previous })
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// Windows: makes a full-screen overlay that has just opened the foreground window, as C#'s `Activate()` does, so it
/// gets the keyboard (Escape). GPUI shows a window that asks for the focus with `SetWindowPlacement`, which activates
/// it only when the process may take the foreground: after a hotkey it may, but after a click on the tray icon the
/// taskbar kept the foreground, so Escape went to the taskbar and the overlay stayed open. GPUI's `activate_window`
/// did not fix it: it presses Alt with `SendInput` and calls `SetForegroundWindow` before the key is processed, which
/// lost the first capture after a start every time (measured on Windows 11). This runs only when the overlay is not in
/// front already, outside GPUI's updates, as the activation messages come in synchronously. Nothing elsewhere.
pub fn bring_overlay_forward(window: &Window, cx: &App) {
    #[cfg(windows)]
    {
        let hwnd = native_handle(window);
        if is_foreground(hwnd) == Some(false) {
            cx.foreground_executor().spawn(async move { force_foreground(hwnd) }).detach();
        }
    }
    #[cfg(not(windows))]
    let _ = (window, cx);
}

/// `SetForegroundWindow`, and where the foreground lock refuses it, again with this thread's input attached to the
/// foreground window's thread, which the lock lets through. Whether the window ended up in front.
#[cfg(windows)]
fn force_foreground(native_handle: isize) -> bool {
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
    };
    let hwnd = native_handle as windows_sys::Win32::Foundation::HWND;
    unsafe {
        if native_handle == 0 || IsWindow(hwnd) == 0 {
            return false;
        }
        if SetForegroundWindow(hwnd) != 0 && GetForegroundWindow() == hwnd {
            return true;
        }
        let front = GetForegroundWindow();
        let front_thread = if front.is_null() { 0 } else { GetWindowThreadProcessId(front, std::ptr::null_mut()) };
        let me = GetCurrentThreadId();
        let attached = front_thread != 0 && front_thread != me && AttachThreadInput(me, front_thread, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        if attached {
            AttachThreadInput(me, front_thread, 0);
        }
        GetForegroundWindow() == hwnd
    }
}

/// The pointer's position in desktop pixels where the app reads it here: X11. `None` elsewhere (Windows asks
/// `GetCursorPos` in the app).
pub fn pointer_position() -> Option<(i32, i32)> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::pointer_position()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// The pointer's position in desktop pixels and whether the left button is down, as the system has them now rather than
/// as the event being handled had them: X11. `None` elsewhere.
pub fn pointer_and_left_button() -> Option<((i32, i32), bool)> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::pointer()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// Moves a window ShareX places itself to `origin` (desktop pixels, its frame's top left) for one step of a drag: on
/// X11 a bare move request, not waited for, which leaves the size and the hints alone; elsewhere
/// [`set_placed_window_rect`] at its present size. End a drag with [`set_placed_window_rect`], which waits for the
/// window to get there.
pub fn move_placed_window(window: &mut Window, origin: (i32, i32), cx: &mut App) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if super::x11::move_window(window, origin) {
        return;
    }
    if let Some((_, _, w, h)) = placed_window_rect(window) {
        set_placed_window_rect(window, (origin.0, origin.1, w, h), cx);
    }
}

/// Whether a mouse button (left, middle or right) is down now, where it is read here: X11. `None` elsewhere (Windows
/// asks `GetAsyncKeyState` in the app).
pub fn mouse_button_down() -> Option<bool> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::mouse_button_down()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// A window's native handle for [`pointer_over`], taken with [`hit_target`] while the app is borrowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitTarget(u64);

/// The window's handle for [`pointer_over`]. `None` where there is no such hit test (Wayland, macOS).
pub fn hit_target(window: &Window) -> Option<HitTarget> {
    #[cfg(windows)]
    {
        hwnd(window).map(|h| HitTarget(h as usize as u64))
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::hit_id(window).map(|id| HitTarget(u64::from(id)))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        None
    }
}

/// Whether the pointer is over what the window takes the pointer on, by the system's own hit test, which follows
/// [`set_shown_region`] (Windows: `WindowFromPoint`; X11: the server's pointer window). Call it with the app not
/// borrowed: on Windows the hit test sends the window `WM_NCHITTEST`, which GPUI answers through the app.
pub fn pointer_over(target: HitTarget) -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, WindowFromPoint, GA_ROOT};
        let own = target.0 as usize as HWND;
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: `at` is a valid POINT to write; the window functions take any handle, a stale one included.
        if unsafe { GetCursorPos(&mut at) } == 0 {
            return None;
        }
        // The window region (`set_shown_region`) leaves the rest of the window out of this hit test.
        let under = unsafe { WindowFromPoint(at) };
        Some(!under.is_null() && unsafe { GetAncestor(under, GA_ROOT) } == own)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::pointer_over(target.0 as u32)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        let _ = target;
        None
    }
}

/// Notes that the window about to open with `bounds` (as given to `open_window`) shows only the pixel at `at` (logical
/// pixels in the window, best where the pointer is) until [`set_shown_region`] says what it shows: on X11 without a
/// compositing manager, where it is mapped cut down to that pixel. Elsewhere nothing.
pub fn note_unshown_window(bounds: gpui::Bounds<gpui::Pixels>, at: gpui::Point<gpui::Pixels>) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    super::x11::note_unshown(bounds, at);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (bounds, at);
}

/// Makes a window show only `panels` and take the pointer only over them: each one's rectangle in device pixels from the
/// window's top left, and its corner radius in device pixels. For a transparent window that draws a menu over the
/// screen, so a press beside the menu goes to the window under it (#1410), as a C# menu is a popup of its own size:
/// - X11: the window's input shape, and without a compositing manager its bounding shape too, as its transparent pixels
///   show black there (#1411).
/// - Windows: the window's region (`SetWindowRgn`), right after the current update, as a region set inside it makes
///   Windows report a move to GPUI while GPUI is busy. Square corners: the window is composited, so the smoothed corner
///   pixels blend.
///
/// Returns whether that was done. Elsewhere the whole window stays shown and takes every press. On Wayland that is on
/// purpose: a client hears nothing of a press on another client's surface, so a menu that let it through would stay
/// open (sway 1.11 also takes the keyboard back from an on-demand layer surface right after its map, so the other
/// window taking the keyboard can't tell either); the press closes the menu instead, as Wayland's own popups do.
pub fn set_shown_region(window: &Window, panels: &[(Rect, f32)], cx: &App) -> bool {
    #[cfg(windows)]
    {
        let Some(h) = hwnd(window) else { return false };
        set_region_later(h as isize, Some(panels.iter().map(|&(rect, _)| rect).collect()), cx);
        true
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let _ = cx;
        super::x11::set_shown_region(window, panels)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, panels, cx);
        false
    }
}

/// Sets a window's region to `rects` (device pixels from its top left), or takes it away (`None`), right after the
/// current update.
#[cfg(windows)]
fn set_region_later(native_handle: isize, rects: Option<Vec<Rect>>, cx: &App) {
    use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_OR};
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
    cx.foreground_executor()
        .spawn(async move {
            let h = native_handle as HWND;
            unsafe {
                // The window may be gone by then.
                if IsWindow(h) == 0 {
                    return;
                }
                let region: HRGN = match &rects {
                    None => std::ptr::null_mut(),
                    Some(rects) => {
                        // An empty region shows nothing and takes no press.
                        let all = CreateRectRgn(0, 0, 0, 0);
                        if all.is_null() {
                            return;
                        }
                        for &(x, y, w, hgt) in rects {
                            let one = CreateRectRgn(x, y, x + w, y + hgt);
                            if !one.is_null() {
                                CombineRgn(all, all, one, RGN_OR);
                                DeleteObject(one);
                            }
                        }
                        all
                    }
                };
                // The window owns the region once it is set.
                if SetWindowRgn(h, region, 1) == 0 && !region.is_null() {
                    DeleteObject(region);
                }
            }
        })
        .detach();
}

/// The desktop's work area in desktop pixels where it is read here: X11's `_NET_WORKAREA`, the screen without the
/// panels, one rectangle over every monitor (so the caller cuts it to a monitor). `None` elsewhere.
pub fn work_area() -> Option<Rect> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        super::x11::work_area()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}
