//! Platform code (R003 §6 rule 4). `cfg(target_os)` picks which of these exist; on Linux the backend is chosen at run
//! time from the plan in `sharex-session`, because one binary has to work on X11 and on every Wayland compositor.

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

/// Whether [`crate::TaskbarHidden`] can hide the taskbar while capturing a window (`AutoHideTaskbar`, Windows).
pub const CAN_HIDE_TASKBAR: bool = cfg!(target_os = "windows");

/// Whether [`crate::set_desktop_icons_visible`] can hide the desktop icons during a capture (`DesktopIconManager`, Windows).
pub const CAN_HIDE_DESKTOP_ICONS: bool = cfg!(target_os = "windows");

/// Whether [`crate::correct_hdr`] can read HDR display frames and tone-map a capture
/// (`HDRScreenshotColorCorrection`, Windows and macOS).
pub const CAN_CORRECT_HDR: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// One premultiplied colour channel `c` of a pixel with alpha `a` (1 to 255) as a straight one, rounded to the
/// nearest; a channel above its alpha gives 255.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn unpremultiply_channel(c: u32, a: u32) -> u8 {
    ((c * 255 + a / 2) / a).min(255) as u8
}

/// Running a desktop's settings tools, for the wallpaper lookups.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) mod process;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) mod wallpaper_convert;
/// The wallpaper lookups for Linux and macOS. Their parsers are plain text handling, so they are also built for the
/// tests on every system.
#[cfg(any(target_os = "linux", test))]
#[path = "linux/wallpaper.rs"]
pub(crate) mod linux_wallpaper;
#[cfg(any(target_os = "macos", test))]
#[path = "macos/wallpaper.rs"]
pub(crate) mod macos_wallpaper;
/// Which of macOS's windows are app windows; its row filter is also built for the tests on every system.
#[cfg(any(target_os = "macos", test))]
#[path = "macos/windows.rs"]
pub(crate) mod macos_windows;

/// The cursor's conversion from XFixes pixels (X11, #1594); on Linux it is `linux::x11::cursor`, built here for the
/// tests on every other system.
#[cfg(all(test, not(target_os = "linux")))]
#[path = "linux/x11/cursor.rs"]
pub(crate) mod linux_x11_cursor;

/// The monitor pixels without the pointer (macOS, #1510); the module's pure parts are also built for the tests on
/// every system.
#[cfg(any(target_os = "macos", test))]
#[path = "macos/capture.rs"]
pub(crate) mod macos_capture;

/// HDR screenshot tone-mapping (macOS, #1795). The ScreenCaptureKit calls stay in
/// `macos/hdr_capture.rs`; the decisions here are built for the tests on every system.
#[cfg(any(target_os = "macos", test))]
#[path = "macos/hdr.rs"]
pub(crate) mod macos_hdr;

/// The ids of the app windows on screen (macOS layers from the normal one to below the Dock, #1509); `None` where every
/// window xcap lists is one, or when the list can't be read.
#[cfg(target_os = "macos")]
pub(crate) fn app_window_ids() -> Option<std::collections::HashSet<u32>> {
    macos_windows::on_screen_app_window_ids()
}

/// Windows lists windows through its own code, which never asks.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) fn app_window_ids() -> Option<std::collections::HashSet<u32>> {
    None
}

/// The desktop wallpaper's file and layout (`IDesktopWallpaperService.TryGetDesktopWallpaper`). Windows lays it out
/// as Fill, as ShareX does there.
#[cfg(target_os = "windows")]
pub(crate) fn desktop_wallpaper() -> Option<crate::DesktopWallpaper> {
    windows::desktop_wallpaper().map(|path| crate::DesktopWallpaper { path, layout: crate::WallpaperLayout::Fill })
}

/// The monitors' friendly names by device name (`Screen.DisplayName`); Windows only, empty elsewhere.
#[cfg(target_os = "windows")]
pub(crate) fn monitor_display_names() -> Vec<(String, String)> {
    windows::display_names::monitor_display_names()
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn monitor_display_names() -> Vec<(String, String)> {
    Vec::new()
}

/// The pointer in desktop pixels: `GetCursorPos` on Windows, `QueryPointer` on an X11 session, a Quartz event's location
/// on macOS. `None` on Wayland, which has no global pointer.
#[cfg(target_os = "windows")]
pub(crate) fn cursor_position() -> Option<(i32, i32)> {
    windows::cursor_position()
}

#[cfg(target_os = "linux")]
pub(crate) fn cursor_position() -> Option<(i32, i32)> {
    linux::x11::pointer::cursor_position()
}

#[cfg(target_os = "macos")]
pub(crate) fn cursor_position() -> Option<(i32, i32)> {
    macos::pointer::cursor_position()
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub(crate) fn cursor_position() -> Option<(i32, i32)> {
    None
}

/// The pointer in desktop pixels, with the mouse buttons that are down (1 left, 2 right, 4 middle).
pub(crate) fn pointer_state() -> Option<((i32, i32), u8)> {
    #[cfg(target_os = "windows")]
    return Some((windows::cursor_position()?, windows::pressed_buttons()));
    #[cfg(target_os = "linux")]
    return linux::x11::pointer::pointer_state();
    #[cfg(target_os = "macos")]
    return Some((macos::pointer::cursor_position()?, macos::pointer::pressed_buttons()));
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    None
}

/// The last lookup, served at once on Linux and macOS, where a lookup runs the desktop's tools.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) mod wallpaper_cache;
#[cfg(any(target_os = "linux", target_os = "macos"))]
static WALLPAPER: wallpaper_cache::Cache = wallpaper_cache::Cache::new();

#[cfg(target_os = "linux")]
pub(crate) fn desktop_wallpaper() -> Option<crate::DesktopWallpaper> {
    WALLPAPER.get(linux_wallpaper::lookup)
}

#[cfg(target_os = "macos")]
pub(crate) fn desktop_wallpaper() -> Option<crate::DesktopWallpaper> {
    macos_wallpaper::note_picture();
    WALLPAPER.get(macos_wallpaper::lookup)
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub(crate) fn desktop_wallpaper() -> Option<crate::DesktopWallpaper> {
    None
}

/// Whether the wallpaper can be looked up here (`IsSupported`): always on Windows and macOS, on Linux when one of the
/// desktops' settings can be read.
#[cfg(target_os = "linux")]
pub(crate) use linux_wallpaper::supported as desktop_wallpaper_supported;

#[cfg(not(target_os = "linux"))]
pub(crate) fn desktop_wallpaper_supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

/// Starts the wallpaper lookup ahead of time where it is slow (`RequiresDesktopWallpaperPrewarm`), on a thread of
/// its own, and keeps the answer for [`desktop_wallpaper`]: Linux (as ShareX does) and macOS.
#[cfg(target_os = "linux")]
pub(crate) fn prewarm_desktop_wallpaper() {
    WALLPAPER.refresh(|| if linux_wallpaper::supported() { linux_wallpaper::lookup() } else { None });
}

#[cfg(target_os = "macos")]
pub(crate) fn prewarm_desktop_wallpaper() {
    macos_wallpaper::note_picture();
    WALLPAPER.refresh(macos_wallpaper::lookup);
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn prewarm_desktop_wallpaper() {}

/// [`linux::try_direct_wayland_desktop`]; only Linux has a Wayland direct capture path.
#[cfg(not(target_os = "linux"))]
pub(crate) fn try_direct_wayland_desktop(_include_cursor: bool, _want_bgra: bool) -> Option<crate::DirectDesktop> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::try_direct_wayland_desktop;

/// Maps a logical compositor pointer coordinate to desktop pixels using final post-gap-correction monitor bounds.
#[cfg(not(target_os = "linux"))]
pub(crate) fn wayland_pointer_to_desktop(
    _raw: Option<(f64, f64)>,
    _logical: &[(f64, f64, f64, f64)],
    _monitors: &[crate::MonitorInfo],
) -> Option<(i32, i32)> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::wayland_pointer_to_desktop;

/// [`linux::direct_capture`]; the other systems always capture through xcap.
#[cfg(not(target_os = "linux"))]
pub(crate) fn direct_capture(_monitors: &[crate::MonitorInfo], _include_cursor: bool) -> Option<crate::DirectCapture> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::direct_capture;

/// [`linux::direct_capture_required`]; the other systems always have xcap's list to capture with.
#[cfg(not(target_os = "linux"))]
pub(crate) fn direct_capture_required(_monitors: &[crate::MonitorInfo], _include_cursor: bool) -> anyhow::Result<crate::DirectCapture> {
    anyhow::bail!("this system captures through xcap only")
}

#[cfg(target_os = "linux")]
pub(crate) use linux::direct_capture_required;

/// [`linux::kde_capture`]; only Linux has KDE's screenshot interface.
#[cfg(not(target_os = "linux"))]
pub(crate) fn kde_capture(_monitors: &[crate::MonitorInfo], _include_cursor: bool) -> anyhow::Result<Option<Vec<image::RgbaImage>>> {
    Ok(None)
}

#[cfg(target_os = "linux")]
pub(crate) use linux::kde_capture;

/// [`linux::portal_capture`]; only Linux has a desktop portal.
#[cfg(not(target_os = "linux"))]
pub(crate) fn portal_capture(_monitors: &[crate::MonitorInfo]) -> anyhow::Result<Option<Vec<image::RgbaImage>>> {
    Ok(None)
}

#[cfg(target_os = "linux")]
pub(crate) use linux::portal_capture;

#[cfg(target_os = "linux")]
pub(crate) use linux::mark_primary;

/// [`linux::wayland_display`]; only Linux has a Wayland session.
#[cfg(not(target_os = "linux"))]
pub(crate) fn wayland_display() -> bool {
    false
}

#[cfg(target_os = "linux")]
pub(crate) use linux::wayland_display;

/// [`linux::wayland_monitors`]; only Linux lists monitors from Wayland outputs.
#[cfg(not(target_os = "linux"))]
pub(crate) fn wayland_monitors() -> anyhow::Result<Vec<crate::MonitorInfo>> {
    anyhow::bail!("this system lists monitors through xcap only")
}

#[cfg(target_os = "linux")]
pub(crate) use linux::wayland_monitors;

/// [`linux::spawn_window_list`]; the other systems list windows through [`crate::windows`] only.
#[cfg(not(target_os = "linux"))]
pub(crate) fn spawn_window_list() -> Option<WindowList> {
    None
}

#[cfg(not(target_os = "linux"))]
pub(crate) enum WindowList {}

#[cfg(not(target_os = "linux"))]
impl WindowList {
    pub(crate) fn collect(self, _monitors: &[crate::MonitorInfo]) -> Option<Vec<crate::WindowInfo>> {
        match self {}
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{spawn_window_list, WindowList};

/// [`linux::compositor_active_window`]; the other systems ask the system or xcap in [`crate::active_window`].
#[cfg(target_os = "macos")]
pub(crate) fn compositor_active_window() -> Option<Option<(crate::WindowInfo, crate::PixelRect)>> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::compositor_active_window;

/// [`linux::compositor_all_windows`]; macOS has no compositor of its own to ask (and activates windows through
/// `macos::input`).
#[cfg(target_os = "macos")]
pub(crate) fn compositor_all_windows() -> Option<Vec<crate::WindowInfo>> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{compositor_activate, compositor_all_windows, focus_own_main_window_by_title, focus_own_window_by_title, hyprland_focus_available};

#[cfg(not(target_os = "linux"))]
pub(crate) fn hyprland_focus_available() -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn focus_own_window_by_title(_title: &str) -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn focus_own_main_window_by_title(_base_title: &str) -> bool {
    false
}

/// [`linux::xcap_unsupported`]; on the other systems xcap's monitor calls cannot panic.
#[cfg(not(target_os = "linux"))]
pub(crate) fn xcap_unsupported() -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::xcap_unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{prepare_kde_capture, release_kde_capture};

/// [`linux::fallback_monitors`]; the other systems always list monitors through xcap.
#[cfg(not(target_os = "linux"))]
pub(crate) fn fallback_monitors() -> Option<anyhow::Result<Vec<crate::MonitorInfo>>> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) use linux::fallback_monitors;

/// [`linux::correct_monitors`]; the other systems' xcap geometry is used as it is.
#[cfg(not(target_os = "linux"))]
pub(crate) fn correct_monitors(_: &mut [crate::MonitorInfo]) {}

#[cfg(target_os = "linux")]
pub(crate) use linux::correct_monitors;

/// [`linux::window_rects`]; the other systems' xcap window rectangles need no mapping.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(crate) fn window_rects(_: &mut [&mut crate::PixelRect]) {}

#[cfg(target_os = "linux")]
pub(crate) use linux::window_rects;

/// [`windows::grab_monitors`]; elsewhere xcap grabs one monitor after another, on macOS without the pointer's window.
#[cfg(not(target_os = "windows"))]
pub(crate) fn grab_monitors(list: &[xcap::Monitor], infos: &[crate::MonitorInfo]) -> anyhow::Result<Vec<image::RgbaImage>> {
    crate::grab_monitors_in_turn(list, infos)
}

#[cfg(target_os = "windows")]
pub(crate) use windows::grab_monitors;

/// [`windows::open_animation_off`]; the other systems have no open animation to turn off here.
#[cfg(not(target_os = "windows"))]
pub(crate) struct OpenAnimationOff;

#[cfg(not(target_os = "windows"))]
pub(crate) fn open_animation_off() -> OpenAnimationOff {
    OpenAnimationOff
}

#[cfg(target_os = "windows")]
pub(crate) use windows::{open_animation_off, OpenAnimationOff};
