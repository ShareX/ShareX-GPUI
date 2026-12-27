//! Platform code for the UI layer (R003 §6 rule 4).

#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_thumbnail;
#[cfg(windows)]
mod windows_drag;
#[cfg(windows)]
mod windows_drop;
#[cfg(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos"))]
mod drop_queue;
#[cfg(target_os = "macos")]
mod macos_drop;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux_drop;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux_drag;
#[cfg(windows)]
mod windows_keypad;
#[cfg(windows)]
mod windows_save;
#[cfg(windows)]
mod windows_open;
#[cfg(windows)]
mod windows_place;
#[cfg(windows)]
mod windows_scale;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux_portal;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux_save;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux_open;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod x11;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod x11_record;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub(crate) mod linux_platform;
#[cfg(target_os = "macos")]
mod macos_dialogs;
#[cfg(target_os = "macos")]
mod macos_drag;
#[cfg(target_os = "macos")]
mod macos_keypad;
#[cfg(target_os = "macos")]
mod macos_window;
mod dialog_types;
// Used by the wrapper of GPUI's text system on Linux (`linux_platform.rs`); tested on every platform.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod bidi_layout;
pub mod native;

/// Whether Cmd counts as Ctrl for ShareX's `Keys.Control` checks (D162): on macOS, where Cmd is the shortcut key and
/// Control with a click is the right click.
pub(crate) const CMD_IS_CTRL: bool = cfg!(target_os = "macos");

/// Whether GPUI reports a window's frame, title bar included, where it opens a window at its content size: on macOS
/// (`bounds()` is the `NSWindow` frame, `initWithContentRect:` takes the content). Elsewhere the two agree.
pub(crate) const BOUNDS_INCLUDE_TITLE_BAR: bool = cfg!(target_os = "macos");

/// Whether Backspace counts as Delete where a list deletes its items on `Keys.Delete` (D163): on macOS the key marked
/// delete sends Backspace, and a Mac keyboard has Forward Delete only with fn.
pub(crate) const BACKSPACE_IS_DELETE: bool = cfg!(target_os = "macos");

/// The numeric keypad's +, -, * or / (Avalonia's `Key.Add`, `Key.Subtract`, `Key.Multiply`, `Key.Divide`) as GPUI names
/// them on X11 and Wayland ("add", "subtract", "multiply", "divide": the keysym's name without `KP_`), from a key event's
/// `key` while the event is being dispatched, where GPUI names them otherwise; `None` for any other key.
/// - X11 and Wayland: GPUI's names already tell them from the main keyboard's +, -, * and /, so this is `None`.
/// - Windows: GPUI names them "+", "-", "*" and "/" like the main keyboard's, so the thread's key state tells them apart.
/// - macOS: GPUI names them like the main keyboard's and keeps the `NSEvent` to itself, so AppKit's current event's key
///   code tells them apart (#819).
pub(crate) fn keypad_operator(key: &str) -> Option<&'static str> {
    #[cfg(windows)]
    {
        windows_keypad::keypad_operator(key)
    }
    #[cfg(target_os = "macos")]
    {
        macos_keypad::keypad_operator(key)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = key;
        None
    }
}

/// Whether Shift is down now, whichever window has the keyboard; `None` where the system doesn't say (Wayland).
pub(crate) fn shift_down() -> Option<bool> {
    #[cfg(windows)]
    {
        Some(windows_keypad::shift_down())
    }
    #[cfg(target_os = "macos")]
    {
        Some(macos_keypad::shift_down())
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::shift_down()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// A save dialog listing `types` ([`crate::save_dialog`]): the system's `IFileSaveDialog` on Windows, the XDG desktop
/// portal's FileChooser with a filter for each type on Linux, and AppKit's `NSSavePanel` limited to the types on macOS
/// (with a Format menu of them from macOS 15).
pub(crate) fn prompt_for_new_path(
    directory: &std::path::Path,
    suggested_name: Option<&str>,
    types: &[crate::save_dialog::FileType],
    title: Option<&str>,
    cx: &gpui::App,
) -> crate::save_dialog::SaveReceiver {
    #[cfg(windows)]
    {
        let _ = cx;
        windows_save::prompt_for_new_path(directory, suggested_name, types, title)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_save::prompt_for_new_path(directory, suggested_name, types, title, cx)
    }
    #[cfg(target_os = "macos")]
    {
        macos_dialogs::prompt_for_new_path(directory, suggested_name, types, title, cx)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        let _ = (types, title);
        cx.prompt_for_new_path(directory, suggested_name)
    }
}

/// The open-file or folder picker ([`crate::open_dialog`]) with the C# app's title, file types and start folder: the
/// system's `IFileOpenDialog` on Windows, the XDG desktop portal's FileChooser on Linux and AppKit's `NSOpenPanel` on
/// macOS (#829, #1046). Elsewhere GPUI's prompt, which shows the title as the OK button's text.
pub(crate) fn prompt_for_paths(options: crate::open_dialog::OpenOptions, cx: &gpui::App) -> crate::open_dialog::OpenReceiver {
    #[cfg(windows)]
    {
        let _ = cx;
        windows_open::prompt_for_paths(options)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_open::prompt_for_paths(options, cx)
    }
    #[cfg(target_os = "macos")]
    {
        macos_dialogs::prompt_for_paths(options, cx)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        cx.prompt_for_paths(options.to_gpui())
    }
}

/// Whether a window's client size is cut to whole device pixels as Avalonia's Windows backend cuts it
/// ([`crate::window_place::client_size`]): Windows only, where the other backends' sizes weren't measured.
pub(crate) fn cuts_client_size() -> bool {
    cfg!(windows)
}

/// The work area, scale and window frame of the display `display`, whose work area GPUI reports as `visible`, for placing a
/// window where the reference does ([`crate::window_place`]). Windows only: elsewhere a window's frame isn't known
/// before it opens (and Wayland doesn't let a window place itself), so GPUI's own centring stays.
pub(crate) fn display_metrics(display: gpui::DisplayId, visible: gpui::Bounds<gpui::Pixels>) -> Option<crate::window_place::DisplayMetrics> {
    #[cfg(windows)]
    {
        windows_place::display_metrics(display, visible)
    }
    #[cfg(not(windows))]
    {
        let _ = (display, visible);
        None
    }
}

/// Whether ShareX can drag files out of a window here ([`crate::file_drag`]): Windows, X11, Wayland and macOS.
pub(crate) const FILE_DRAG: bool = cfg!(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos"));

/// Whether a window with its own title bar draws its own frame too ([`crate::own_frame`]): on X11 and Wayland, as
/// Avalonia draws the frame of a window with `ExtendClientAreaToDecorationsHint` and `WindowDecorations="BorderOnly"` on
/// X11 (and on Wayland, which it reaches through XWayland). Windows and macOS keep the system's frame around the title
/// bar the window draws.
pub(crate) const OWN_FRAME: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// Cancels a move or resize of the window the window manager was asked for whose button release reached the window
/// instead ([`crate::own_frame`]): on X11 (`x11::cancel_move_resize`); Wayland's compositor takes no request whose
/// press is over, and Windows and macOS move their windows themselves.
pub(crate) fn cancel_window_move(window: &gpui::Window) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    x11::cancel_move_resize(window);
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = window;
}

/// The system's drag rectangle in pixels, as Avalonia's `GetTapSize(PointerType.Mouse)` gives it: `SM_CXDRAG` and
/// `SM_CYDRAG` on Windows, 4 x 4 elsewhere.
pub(crate) fn drag_rectangle() -> (f32, f32) {
    #[cfg(windows)]
    {
        windows_drag::drag_rectangle()
    }
    #[cfg(not(windows))]
    {
        (4.0, 4.0)
    }
}

/// What [`wheel_amounts`] gives at the platform's default: Windows' 3 lines and characters a notch, GPUI's 3 on X11 and
/// Wayland, 1 on macOS.
pub(crate) const DEFAULT_WHEEL_AMOUNT: f32 = if cfg!(any(windows, target_os = "linux", target_os = "freebsd")) { 3.0 } else { 1.0 };

/// How many lines and characters GPUI scrolls per wheel notch ([`crate::wheel`]): the system's settings on Windows
/// (`SPI_GETWHEELSCROLLLINES`, `SPI_GETWHEELSCROLLCHARS`), which GPUI multiplies a notch by; 3 on X11 and Wayland
/// (GPUI's `SCROLL_LINES`, a `value120` of 120 included); on macOS GPUI passes AppKit's line delta through, taken as one
/// line a notch (not checked on a Mac).
pub(crate) fn wheel_amounts() -> (f32, f32) {
    #[cfg(windows)]
    {
        windows_drag::wheel_amounts()
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        (3.0, 3.0)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        (1.0, 1.0)
    }
}

/// Whether the pointer has left `window`, by the window's own hover flag, which GPUI keeps from the system's enter and
/// leave and redraws the window on. GPUI sends a `MouseExitEvent` too, but on X11 and Wayland an element's hover is
/// tested again at the next frame against the last pointer position, still inside, so a hover over the whole window
/// came back: a pinned image kept its toolbar after the pointer left on X11. On macOS `is_window_hovered` means active,
/// so it can't be used there.
pub(crate) fn pointer_left_window(window: &gpui::Window) -> bool {
    cfg!(any(windows, target_os = "linux", target_os = "freebsd")) && !window.is_window_hovered()
}

/// Starts dragging `files` out of `window` with `effects`, and calls `on_end` when it is over. Windows has ShareX's own
/// drag, X11 and Wayland ShareX's copy of GPUI Fast's Linux platform's (`linux_drag`), macOS an AppKit drag session (`macos_drag`).
pub(crate) fn start_file_drag(
    window: &gpui::Window,
    cx: &mut gpui::App,
    files: Vec<std::path::PathBuf>,
    effects: crate::file_drag::Effects,
    on_end: Box<dyn FnOnce(&mut gpui::App)>,
) -> bool {
    #[cfg(windows)]
    {
        windows_drag::start_file_drag(window, cx, files, effects, on_end)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_drag::start_file_drag(window, cx, files, effects, on_end)
    }
    #[cfg(target_os = "macos")]
    {
        macos_drag::start_file_drag(window, cx, files, effects, on_end)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        let _ = (window, cx, effects, on_end);
        log::debug!("dragging {} file(s) out of a window is not supported on this system", files.len());
        false
    }
}

/// Puts ShareX's drop target, which reads text as well as files, on `window` ([`crate::drop_target::register`]).
/// Windows; X11 and Wayland for text through ShareX's copy of GPUI Fast's Linux platform (`linux_drop`); macOS for text
/// through a subclass of GPUI's window (`macos_drop`). Elsewhere GPUI's file drops stay and this returns `false`.
pub(crate) fn register_drop_target(
    window: &gpui::Window,
    cx: &mut gpui::App,
    on_event: Box<dyn Fn(crate::drop_target::DropEvent, &mut gpui::App)>,
) -> bool {
    #[cfg(windows)]
    {
        windows_drop::register_drop_target(window, cx, on_event)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_drop::register_drop_target(window, cx, on_event)
    }
    #[cfg(target_os = "macos")]
    {
        macos_drop::register_drop_target(window, cx, on_event)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        let _ = (window, cx, on_event);
        false
    }
}

/// The window a drag that [`start_file_drag`] began is coming from, while it lasts.
pub(crate) fn file_drag_source() -> Option<gpui::WindowId> {
    #[cfg(windows)]
    {
        windows_drag::file_drag_source()
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_drag::file_drag_source()
    }
    #[cfg(target_os = "macos")]
    {
        macos_drag::file_drag_source()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        None
    }
}

/// Whether [`file_thumbnail`] can give anything here: Windows only, where `NativeMethods.GetFileThumbnail` works. On
/// macOS, X11 and Wayland the C# call fails, and a caller goes straight to what it does without one.
pub const FILE_THUMBNAILS: bool = cfg!(windows);

/// The system's thumbnail of a file, asked for at `width` x `height` pixels, keeping its aspect ratio
/// (`NativeMethods.GetFileThumbnail`). The shell may return it larger than asked (a portrait video asked for at 200 x
/// 150 comes back 113 x 200), so fit the result to the box, as `CreatePreview` does after it. On Windows this is the
/// shell's thumbnail, the picture Explorer shows for the file, or with `or_icon` the file type's icon when it has none
/// (no codec for it, or thumbnails turned off in Windows); its transparent parts come out black, as `FromHBitmap` makes it
/// opaque. macOS, X11 and Wayland have none (the C# call is
/// Windows-only), so this is `None` there.
///
/// It blocks while the shell makes the thumbnail, which for a video it has not seen before means reading the file:
/// call it off the UI thread.
pub fn file_thumbnail(path: &std::path::Path, width: u32, height: u32, or_icon: bool) -> Option<image::RgbaImage> {
    #[cfg(windows)]
    {
        windows_thumbnail::file_thumbnail(path, width, height, or_icon)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, width, height, or_icon);
        None
    }
}

/// Sets the minimum size (logical pixels) of an open window, as Avalonia's `MinWidth` and `MinHeight` can change at any
/// time. GPUI takes `window_min_size` only when the window opens. Returns whether the platform took it: Windows does
/// (the window's `WM_GETMINMAXINFO`) and Wayland does (`xdg_toplevel.set_min_size`, through `gpui_linux::window_size`,
/// #1705); X11 and macOS keep the size the window opened with.
pub fn set_min_size(window: &gpui::Window, width: f32, height: f32) -> bool {
    #[cfg(windows)]
    {
        windows::set_min_size(window, width, height)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        if let Some(target @ gpui_platform_linux::external_drop::DropWindow::Wayland(_)) = linux_drop::drop_window(window) {
            return gpui_platform_linux::window_size::set_min_size(target, Some(gpui::size(gpui::px(width), gpui::px(height))));
        }
        false
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (window, width, height);
        false
    }
}

/// Sets the maximum size (logical pixels) of an open window, as Avalonia's `MaxWidth` and `MaxHeight` do (GPUI has no
/// maximum). Returns whether the platform took it: Windows does (the window's `WM_GETMINMAXINFO`), X11 does (the
/// window's size hints, which the window manager reads), Wayland does (`xdg_toplevel.set_max_size`, through ShareX's
/// copy of GPUI Fast's Linux platform, `gpui_linux::window_size`, #1705) and macOS does (`contentMaxSize`, which the
/// zoom button keeps to as well). A maximum under the window's minimum is raised to it, as in Avalonia.
pub fn set_max_size(window: &gpui::Window, width: f32, height: f32) -> bool {
    #[cfg(windows)]
    {
        windows::set_max_size(window, width, height)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        if let Some(target @ gpui_platform_linux::external_drop::DropWindow::Wayland(_)) = linux_drop::drop_window(window) {
            return gpui_platform_linux::window_size::set_max_size(target, Some(gpui::size(gpui::px(width), gpui::px(height))));
        }
        let scale = window.scale_factor();
        x11::set_max_size(window, ((width * scale) as i32, (height * scale) as i32))
    }
    #[cfg(target_os = "macos")]
    {
        macos_window::set_max_size(window, width, height)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    {
        let _ = (window, width, height);
        false
    }
}

/// The frame around a window's client area (title bar and borders), in device pixels: the window's size minus the
/// client's, both as `(width, height)` (`WindowBorderOffset::update` in GPUI).
#[cfg_attr(not(windows), allow(dead_code))]
fn frame_size(window: (i32, i32), client: (i32, i32)) -> (i32, i32) {
    (window.0 - client.0, window.1 - client.1)
}

/// `ptMinTrackSize` for `WM_GETMINMAXINFO`: the size of the whole window, so the content's minimum size scaled to the
/// window's DPI, truncated as GPUI does, plus the `frame`.
#[cfg_attr(not(windows), allow(dead_code))]
fn min_track_size(width: f32, height: f32, dpi: u32, frame: (i32, i32)) -> (i32, i32) {
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    ((width * scale) as i32 + frame.0, (height * scale) as i32 + frame.1)
}

/// Top-down 32-bit BGRA pixels as an opaque RGBA image: `WindowsImageInterop.FromHBitmap` without `preserveAlpha`
/// keeps the colour channels as they are and sets every alpha to 255.
#[cfg_attr(not(windows), allow(dead_code))]
fn opaque_rgba(mut bgra: Vec<u8>, width: u32, height: u32) -> Option<image::RgbaImage> {
    if bgra.len() as u64 != width as u64 * height as u64 * 4 {
        return None;
    }
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    image::RgbaImage::from_raw(width, height, bgra)
}

/// The GPUI application. On Windows its platform draws ShareX's crosshair and hand cursors
/// ([`crate::cursor::CustomCursor`]) where views ask for `CursorStyle::Crosshair`, `OpenHand` or `ClosedHand`: GPUI
/// draws the system cross there and the arrow for both hands. macOS, X11 and Wayland keep GPUI's themed cursors of
/// those names; GPUI has no custom cursor images there.
///
/// In a debug build on Windows, `SHAREX_DEBUG_SCALE_FACTOR` first makes the process see its displays at another scale
/// (`windows_scale`), for comparing windows with the C# app at 125% or 150%.
///
/// On Linux its platform places the windows [`crate::window_place`] centres before GPUI maps them, on X11
/// (`linux_platform`).
///
/// Start it with [`crate::run`], which flushes what the launch callback queued before it returns (#1277).
pub fn application() -> gpui::Application {
    #[cfg(windows)]
    {
        windows_scale::install_from_env();
        windows::application()
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        linux_platform::application()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
    {
        gpui::application()
    }
}

/// Shows [`crate::window_icon`]'s icon on every open window again, now that it changed. Windows opened later take it
/// as they open (`windows`, `linux_platform`).
pub(crate) fn refresh_window_icons() {
    #[cfg(windows)]
    windows::refresh_icons();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if x11::x11_session() {
        x11::refresh_icons();
    }
}

/// Notes where the window about to open with `bounds` goes (`WindowStartupLocation`), for X11, where the window manager
/// places a window GPUI opens: it is put there before it is mapped (`linux_platform`). Elsewhere `bounds` already says
/// where it goes (Windows, macOS) or the compositor decides (Wayland), and this does nothing.
pub(crate) fn note_startup(bounds: gpui::Bounds<gpui::Pixels>, startup: crate::window_place::Startup) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if x11::x11_session() {
        x11::note_startup(bounds, startup);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = (bounds, startup);
}

/// Notes that the window about to open with `bounds` opens maximized, for X11, where GPUI's request to maximize it comes
/// before the window manager has it: its `_NET_WM_STATE` says so before it is mapped (`linux_platform`). Elsewhere GPUI
/// opens it maximized itself (Windows, macOS) or the compositor does (Wayland), and this does nothing.
pub(crate) fn note_maximized(bounds: gpui::Bounds<gpui::Pixels>) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if x11::x11_session() {
        x11::note_maximized(bounds);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = bounds;
}

/// The window's rectangle in desktop pixels, its frame included, where GPUI's bounds don't say where the frame is: X11,
/// where GPUI's origin is the client area's. `None` elsewhere, and for a window that isn't an X window.
pub(crate) fn frame_rect(window: &gpui::Window) -> Option<crate::native::Rect> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::window_rect(window)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        None
    }
}

/// Whether the window manager has the window maximized now, where GPUI may not have read that yet: X11, where GPUI takes
/// the state from a `PropertyNotify` that can come after the maximized geometry. `None` elsewhere.
pub(crate) fn wm_maximized(window: &gpui::Window) -> Option<bool> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::is_maximized(window)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        None
    }
}

/// The monitors' bounds in desktop pixels where GPUI's displays don't tell them apart: X11, where GPUI has one display
/// for the whole X screen. `None` elsewhere, where GPUI's displays are the monitors.
pub(crate) fn monitors() -> Option<Vec<crate::native::Rect>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::monitors()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// Desktop pixels a GPUI pixel on the display with `bounds`, where [`monitors`] gives monitors (X11); 1 elsewhere.
pub(crate) fn desktop_scale(bounds: gpui::Bounds<gpui::Pixels>) -> f32 {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if let Some(scale) = x11::desktop_scale(bounds) {
        return scale;
    }
    let _ = bounds;
    1.0
}

/// The bounds of the monitor under the pointer, where [`monitors`] gives monitors (X11). `None` elsewhere.
pub(crate) fn monitor_at_pointer() -> Option<crate::native::Rect> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::monitor_at_pointer()
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        None
    }
}

/// The monitor a window is on, where [`monitors`] gives monitors (X11): `Some(None)` when the window isn't on screen or
/// on no monitor. `None` elsewhere.
pub(crate) fn monitor_of(window: &gpui::Window) -> Option<Option<crate::native::Rect>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        x11::monitor_of(window)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = window;
        None
    }
}

/// The system crosshair (`StandardCursorType.Cross`), for the views that do not use ShareX's: the Ruler and the
/// Inspect window picker.
pub fn system_crosshair() -> gpui::CursorStyle {
    #[cfg(windows)]
    {
        windows::SYSTEM_CROSSHAIR
    }
    #[cfg(not(windows))]
    {
        gpui::CursorStyle::Crosshair
    }
}

/// No cursor (`StandardCursorType.None`), as the Photo editor's canvas shows while it draws the brush outline. GPUI
/// cannot hide the cursor; outside Windows the crosshair stands in for it.
pub fn hidden() -> gpui::CursorStyle {
    #[cfg(windows)]
    {
        windows::HIDDEN
    }
    #[cfg(not(windows))]
    {
        gpui::CursorStyle::Crosshair
    }
}

/// The four-way move cursor (`StandardCursorType.SizeAll`) of the toolbar drag handles. GPUI cannot name it; outside
/// Windows the open hand stands in for it.
pub fn size_all() -> gpui::CursorStyle {
    #[cfg(windows)]
    {
        windows::SIZE_ALL
    }
    #[cfg(not(windows))]
    {
        gpui::CursorStyle::OpenHand
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_size_follows_the_dpi_and_adds_the_frame() {
        assert_eq!(min_track_size(950.0, 600.0, 96, (0, 0)), (950, 600));
        assert_eq!(min_track_size(950.0, 600.0, 144, (0, 0)), (1425, 900));
        // Truncated, not rounded, like GPUI; the frame (16 x 39 at 96 DPI) comes on top.
        assert_eq!(min_track_size(760.5, 100.0, 120, (16, 39)), (950 + 16, 125 + 39));
        assert_eq!(min_track_size(100.0, 100.0, 0, (0, 0)), (100, 100));
        assert_eq!(min_track_size(-5.0, 0.0, 96, (0, 0)), (-5, 0));
    }

    #[test]
    fn the_frame_is_the_window_minus_the_client() {
        assert_eq!(frame_size((966, 639), (950, 600)), (16, 39));
        assert_eq!(frame_size((800, 600), (800, 600)), (0, 0));
    }

    #[test]
    fn bgra_becomes_opaque_rgba() {
        // A transparent pixel with no colour turns black, as `SetOpaque` makes it.
        let image = opaque_rgba(vec![10, 20, 30, 128, 0, 0, 0, 0], 2, 1).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [30, 20, 10, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn bgra_of_the_wrong_length_is_rejected() {
        assert!(opaque_rgba(vec![0; 7], 2, 1).is_none());
        assert!(opaque_rgba(vec![0; 8], 2, 2).is_none());
    }

    #[test]
    fn no_thumbnail_for_an_empty_size_or_a_missing_file() {
        let dir = std::env::temp_dir().join("sharex-ui-no-such-thumbnail.mp4");
        assert!(file_thumbnail(&dir, 0, 100, true).is_none());
        assert!(file_thumbnail(&dir, 100, 0, true).is_none());
        assert!(file_thumbnail(&dir, 100, 100, true).is_none());
    }

    /// A file no thumbnail can be made of has an icon, which must not pass for its picture.
    #[cfg(windows)]
    #[test]
    fn an_icon_is_given_only_when_asked_for() {
        let dir = std::env::temp_dir().join(format!("sharex-ui-thumbnail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("not a picture.txt");
        std::fs::write(&path, b"text").unwrap();
        let (icon, picture) = (file_thumbnail(&path, 64, 64, true), file_thumbnail(&path, 64, 64, false));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(icon.is_some() && picture.is_none());
    }

    /// Measures the shell call on the file in `SHAREX_THUMBNAIL_FILE` (`cargo test -p sharex-ui -- --ignored
    /// --nocapture shell_thumbnail_timing`).
    #[test]
    #[ignore]
    fn shell_thumbnail_timing() {
        let path = std::path::PathBuf::from(std::env::var("SHAREX_THUMBNAIL_FILE").expect("SHAREX_THUMBNAIL_FILE"));
        for run in 0..3 {
            let start = std::time::Instant::now();
            let image = file_thumbnail(&path, 200, 150, true);
            println!("run {run}: {:?} in {:?}", image.as_ref().map(|i| i.dimensions()), start.elapsed());
        }
    }
}
