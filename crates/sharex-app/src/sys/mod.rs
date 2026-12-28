//! Platform code of the app (R003 §6 rule 4): one module per system, picked at build time.
//!
//! The system's light or dark preference comes from GPUI on every system (`App::window_appearance`): `UISettings` on
//! Windows, `NSApp.effectiveAppearance` on macOS, and the XDG desktop portal's `color-scheme` on Linux X11 and
//! Wayland. This module adds what GPUI does not report: the system accent color and the event that reports accent
//! changes (Windows' `UISettings`, AppKit's `controlAccentColor` and `NSSystemColorsDidChangeNotification` on macOS,
//! the XDG desktop portal on Linux X11 and Wayland), and the upload progress on the main window's taskbar button.

#[cfg(test)]
pub(crate) mod test_platform;

/// `PlatformColorValues.DefaultAccent`: the accent Avalonia reports when the system reports none, so the C# app
/// follows this color then (#398).
#[cfg(any(unix, test))]
const AVALONIA_DEFAULT_ACCENT: sharex_theme::Rgba8 = sharex_theme::Rgba8 { r: 0, g: 120, b: 215, a: 255 };

/// What the system reports as its accent (`PlatformColorValues.AccentColor1`): the system's own, or Avalonia's default.
#[cfg(any(unix, test))]
fn reported_accent(native: Option<sharex_theme::Rgba8>) -> sharex_theme::Rgba8 {
    native.unwrap_or(AVALONIA_DEFAULT_ACCENT)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(windows)]
mod raw_hotkeys_windows;
#[cfg(windows)]
pub use raw_hotkeys_windows::RawHotkeys;

#[cfg(not(windows))]
mod other;
#[cfg(all(unix, not(target_os = "macos")))]
mod xdg_desktop_portal;
// Built for tests everywhere, so its color conversion is tested on every system.
#[cfg(any(target_os = "macos", test))]
mod appkit;
#[cfg(target_os = "macos")]
mod macos_accessibility;
#[cfg(target_os = "macos")]
mod macos_locale;
#[cfg(target_os = "macos")]
pub use macos_accessibility::request_hotkey_permission;
#[cfg(target_os = "macos")]
mod macos_passive;
#[cfg(target_os = "macos")]
pub use macos_passive::keep_keyboard_off;

/// Keeps a window that only shows something over another app's window (a region border) from taking the keyboard:
/// on macOS GPUI's pop-up can become key (`macos_passive`). Elsewhere such a window doesn't take it.
#[cfg(not(target_os = "macos"))]
pub fn keep_keyboard_off(_window: &gpui::Window) {}

/// Keeps a window out of ShareX's own recordings on macOS, where ScreenCaptureKit takes the windows to leave out.
#[cfg(target_os = "macos")]
pub fn exclude_from_capture(window: &gpui::Window) {
    macos_front::exclude_from_capture(window);
}

/// Keeps a window out of screen captures and recordings: Windows (`windows`), as in the C# app, and ShareX's own
/// recordings on macOS.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn exclude_from_capture(_window: &gpui::Window) {}

#[cfg(target_os = "macos")]
mod macos_pointer;
#[cfg(target_os = "macos")]
pub use macos_pointer::pass_pointer_except;

/// Lets the pointer go through the screen recording window except over its recorder bar (#1629): on macOS
/// (`macos_pointer`). Windows and Linux shape the window elsewhere, so this does nothing there.
#[cfg(not(target_os = "macos"))]
pub fn pass_pointer_except(_window: &gpui::Window, _keep: &[gpui::Bounds<gpui::Pixels>]) {}

/// Asks for what hotkeys on media keys need, where the system asks for it (macOS's Accessibility permission). Returns
/// whether they have it; elsewhere nothing is needed.
#[cfg(not(target_os = "macos"))]
pub fn request_hotkey_permission() -> bool {
    true
}
#[cfg(not(windows))]
pub use other::*;

pub mod startup;

/// Whether GPUI's display ids are the ids capture gives monitors (`sharex_capture::MonitorInfo::id`): on macOS both
/// are the `CGDirectDisplayID`. Elsewhere they are unrelated numbers.
pub const DISPLAY_IDS_ARE_CAPTURE_IDS: bool = cfg!(target_os = "macos");

/// Whether the English labels that name the screen color picker's Ctrl+click say Cmd: on macOS the picker takes
/// Cmd+click, as the system turns Ctrl+click into a right click (D172). Elsewhere they say Ctrl.
pub const CMD_CLICK_LABELS: bool = cfg!(target_os = "macos");

/// Whether the system places windows on whole points rather than desktop pixels: macOS rounds a window's frame to
/// points, so at 2x a window 1px outside a region is moved onto it. Windows and the other systems place a window on
/// the pixel it is given.
pub const WINDOWS_PLACED_IN_POINTS: bool = cfg!(target_os = "macos");

/// Makes ShareX the active app after it opens a window (`Window.Activate`): macOS doesn't activate an app for a
/// window it orders in, so an editor opened from another process or over another app would miss the keyboard.
#[cfg(target_os = "macos")]
pub(crate) fn bring_app_forward(cx: &mut gpui::App) {
    cx.activate(true);
}

/// Windows and the other systems activate a new window, and its app, themselves.
#[cfg(not(target_os = "macos"))]
pub(crate) fn bring_app_forward(_cx: &mut gpui::App) {}

/// Whether the system draws a tray icon given as a template image in the colour of the tray's own look (macOS's menu
/// bar, D173), so a tool's tray icon in the tray's own colour is given as one.
pub const TRAY_TEMPLATES: bool = cfg!(target_os = "macos");

/// Gives `builder` the tray icon `icon`, as a template image when `template` (macOS's `NSImage.template`).
#[cfg(target_os = "macos")]
pub(crate) fn tray_icon_builder(builder: tray_icon::TrayIconBuilder, icon: tray_icon::Icon, template: bool) -> tray_icon::TrayIconBuilder {
    if template { builder.with_icon_templated(icon) } else { builder.with_icon(icon) }
}

/// Gives `builder` the tray icon `icon`; Windows has no template images ([`TRAY_TEMPLATES`]).
#[cfg(windows)]
pub(crate) fn tray_icon_builder(builder: tray_icon::TrayIconBuilder, icon: tray_icon::Icon, _template: bool) -> tray_icon::TrayIconBuilder {
    builder.with_icon(icon)
}

/// Shows `icon` on `tray`, as a template image when `template` (macOS's `NSImage.template`).
#[cfg(target_os = "macos")]
pub(crate) fn set_tray_icon(tray: &tray_icon::TrayIcon, icon: tray_icon::Icon, template: bool) -> tray_icon::Result<()> {
    if template { tray.set_icon_templated(Some(icon)) } else { tray.set_icon(Some(icon)) }
}

/// Shows `icon` on `tray`; Windows has no template images ([`TRAY_TEMPLATES`]).
#[cfg(windows)]
pub(crate) fn set_tray_icon(tray: &tray_icon::TrayIcon, icon: tray_icon::Icon, _template: bool) -> tray_icon::Result<()> {
    tray.set_icon(Some(icon))
}

#[cfg(target_os = "macos")]
mod macos_front;
#[cfg(target_os = "macos")]
pub(crate) use macos_front::bring_opened_windows_forward;

/// Windows and the other systems show a window opened from the tray menu in front, with the focus when it asked for
/// it, themselves; activating every new window would also bring back one opened minimized or without the focus.
#[cfg(not(target_os = "macos"))]
pub(crate) fn bring_opened_windows_forward(_opened: &[gpui::AnyWindowHandle], _cx: &mut gpui::App) {}

#[cfg(unix)]
pub mod quit_signals;

/// One notification: title, body, buttons as `(action id, label)`, and the icon file. Only the Linux sender reads
/// the fields.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub struct DesktopNotification<'a> {
    pub app_name: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub actions: &'a [(String, String)],
    pub icon: Option<&'a std::path::Path>,
    /// The installed icon's theme name (for example `sharex`), used instead of the file when the desktop has it.
    pub icon_name: Option<&'a str>,
    /// The desktop entry's id without `.desktop`, so the server shows this app's icon and not another ShareX's.
    pub desktop_entry: Option<&'a str>,
}

/// Desktop notifications with the app's own icon: the Linux sender; Windows and macOS show the notification window.
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "notify_linux.rs"]
pub mod notify;
#[cfg(not(all(unix, not(target_os = "macos"))))]
#[path = "notify_other.rs"]
pub mod notify;

/// The notification card as a layer-shell surface: Linux only (GPUI has the window kind there only).
#[cfg(target_os = "linux")]
#[path = "layer_toast_linux.rs"]
pub mod layer_toast;
#[cfg(not(target_os = "linux"))]
#[path = "layer_toast_other.rs"]
pub mod layer_toast;

/// Screen recording overlays and floating bars as layer-shell surfaces on Wayland (Linux only).
#[cfg(target_os = "linux")]
#[path = "layer_record_linux.rs"]
pub mod layer_record;
#[cfg(not(target_os = "linux"))]
#[path = "layer_record_other.rs"]
pub mod layer_record;

#[cfg(windows)]
mod display_windows;
#[cfg(not(windows))]
mod display_other;

/// Shell integration: the registry, the Send To shortcut and the association change notice (`IntegrationHelpers`).
#[cfg(windows)]
#[path = "shell_windows.rs"]
pub mod shell;
#[cfg(not(windows))]
#[path = "shell_other.rs"]
pub mod shell;

/// The C# app's registrations that the first start offers to move to this app (#1764): Windows only.
#[cfg(windows)]
#[path = "csharp_registrations_windows.rs"]
pub mod csharp_registrations;
#[cfg(not(windows))]
#[path = "csharp_registrations_other.rs"]
pub mod csharp_registrations;

/// Sending a file to the Recycle Bin or the trash (`FileHelpers.DeleteFile` with `sendToRecycleBin`).
#[cfg(windows)]
#[path = "recycle_windows.rs"]
pub mod recycle;
#[cfg(not(windows))]
#[path = "recycle_other.rs"]
pub mod recycle;

/// Notification sounds (`SoundPlayer`): Windows only, as in the reference.
#[cfg(windows)]
#[path = "sound_windows.rs"]
pub mod sound;
#[cfg(not(windows))]
#[path = "sound_other.rs"]
pub mod sound;

/// How a print went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrintOutcome {
    /// The "Default printer override" names no printer, so the printer chosen otherwise was used.
    pub invalid_override: bool,
}

/// Printing (`PrintHelper`): Windows, as in the reference, and macOS (D179).
#[cfg(windows)]
#[path = "print_windows.rs"]
pub mod print;
#[cfg(target_os = "macos")]
#[path = "print_macos.rs"]
pub mod print;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "print_other.rs"]
pub mod print;

// Plain logic, built and tested everywhere; only the Linux worker uses it.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub mod hotkeys_protocol;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "hotkeys_linux.rs"]
mod hotkeys_imp;
#[cfg(not(all(unix, not(target_os = "macos"))))]
#[path = "hotkeys_other.rs"]
mod hotkeys_imp;

/// Wayland global hotkeys: XDG `GlobalShortcuts` portal protocol helpers and platform worker (R002 §3.3, #15).
pub mod hotkeys {
    pub use super::hotkeys_imp::PortalHandle;
    pub use super::hotkeys_protocol as protocol;
    pub use super::hotkeys_protocol::{PortalEvent, PortalShortcut};
}

/// Runtime Hyprland layer rule for `^sharex-(region|toast|menu)$` (`no_anim`, `animation = none`) so the region capture
/// overlay maps without a `layersIn` fade-in animation, and none of them still fades out in a screenshot.
#[cfg(target_os = "linux")]
pub mod hyprland_layer_rule;

#[cfg(not(target_os = "linux"))]
pub mod hyprland_layer_rule {
    pub struct WatcherHandle;

    pub fn start() -> Option<WatcherHandle> {
        None
    }
}

/// A rectangle in desktop pixels: x, y, width, height.
pub type DesktopRect = (i32, i32, i32, i32);

/// The monitor (an index into `monitors`, desktop pixels) a window at `rect` belongs to, as Windows picks it for a
/// window (`MonitorFromRect` with `MONITOR_DEFAULTTONEAREST`): the one it overlaps most (the first of equals),
/// otherwise the nearest. An empty rect counts as its top left pixel. `None` without monitors.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn monitor_for_rect(rect: DesktopRect, monitors: &[DesktopRect]) -> Option<usize> {
    let (x, y, w, h) = (rect.0, rect.1, rect.2.max(1), rect.3.max(1));
    let overlap = |m: &DesktopRect| {
        let ow = (x + w).min(m.0 + m.2) - x.max(m.0);
        let oh = (y + h).min(m.1 + m.3) - y.max(m.1);
        if ow > 0 && oh > 0 { ow as i64 * oh as i64 } else { 0 }
    };
    let gap = |m: &DesktopRect| {
        let dx = (m.0 - (x + w)).max(x - (m.0 + m.2)).max(0) as i64;
        let dy = (m.1 - (y + h)).max(y - (m.1 + m.3)).max(0) as i64;
        dx * dx + dy * dy
    };
    let mut best: Option<(usize, i64)> = None;
    for (i, m) in monitors.iter().enumerate() {
        let area = overlap(m);
        if area > 0 && best.is_none_or(|(_, b)| area > b) {
            best = Some((i, area));
        }
    }
    best.map(|(i, _)| i).or_else(|| monitors.iter().enumerate().min_by_key(|(_, m)| gap(m)).map(|(i, _)| i))
}

/// What the main window's taskbar button shows (`TaskbarProgressBarStatus` and the value `TaskbarManager` sets).
/// [`set_taskbar_progress`] sets it on Windows (`ITaskbarList3`); macOS and Linux do nothing: the Avalonia app's
/// `TaskbarManager` needs the main window's `HWND`, which .NET only has on Windows, so neither the Dock nor a Linux
/// launcher shows ShareX's progress there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarProgress {
    /// No progress bar (`TaskbarProgressBarStatus.NoProgress`).
    None,
    /// A normal progress bar at this many percent of 100 (`TaskbarManager.SetProgressValue`).
    Value(u64),
}

/// Atomically creates a brand-new directory at `dir` with owner-only permissions (`0700` on Unix), failing with
/// `AlreadyExists` if any file, directory or symlink already exists at `dir`.
pub(crate) fn create_new_dir_owner_only(dir: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().recursive(false).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(dir)
    }
}

/// Display diagnostics: reads what the system knows about the monitors.
pub mod display {
    use crate::display_diagnostics::{CaptureSettings, GpuiDisplay, OtherMonitor, Rect};

    #[cfg(not(windows))]
    pub use super::display_other::{collect, is_elevated, os_product_name};
    #[cfg(windows)]
    pub use super::display_windows::{collect, is_elevated, os_product_name};

    /// What the window passes in: what GPUI and ShareX's capture code know.
    pub struct Inputs {
        /// The diagnostics window's native handle (`HWND` on Windows), 0 when unknown.
        pub window: isize,
        /// The window's GPUI scale factor.
        pub scale_factor: f32,
        pub gpui_displays: Vec<GpuiDisplay>,
        /// The index in `gpui_displays` of GPUI's primary display.
        pub gpui_primary: Option<usize>,
        /// The monitors ShareX captures (`sharex_capture::monitors`), as the report lists them on other systems.
        pub capture_monitors: Vec<OtherMonitor>,
        /// The union of the captured monitors.
        pub capture_bounds: Rect,
        pub capture: Option<CaptureSettings>,
    }
}

#[cfg(test)]
mod placement_tests {
    use super::monitor_for_rect;

    /// A 1920x1080 primary monitor with a 2560x1440 one to its right, 200 pixels higher.
    const MONITORS: [super::DesktopRect; 2] = [(0, 0, 1920, 1080), (1920, -200, 2560, 1440)];

    #[test]
    fn a_rect_belongs_to_the_monitor_it_overlaps_most() {
        assert_eq!(monitor_for_rect((100, 100, 400, 300), &MONITORS), Some(0));
        assert_eq!(monitor_for_rect((2000, 0, 400, 300), &MONITORS), Some(1));
        // Straddling the edge: 100 pixels on the first monitor, 300 on the second.
        assert_eq!(monitor_for_rect((1820, 100, 400, 300), &MONITORS), Some(1));
        assert_eq!(monitor_for_rect((1620, 100, 400, 300), &MONITORS), Some(0));
        // Half and half: the first of equals.
        assert_eq!(monitor_for_rect((1720, 100, 400, 300), &MONITORS), Some(0));
    }

    #[test]
    fn a_rect_off_every_monitor_belongs_to_the_nearest() {
        assert_eq!(monitor_for_rect((100, 2000, 400, 300), &MONITORS), Some(0));
        assert_eq!(monitor_for_rect((5000, 0, 400, 300), &MONITORS), Some(1));
        // Above both: 400 pixels from the first, more than 1700 from the second.
        assert_eq!(monitor_for_rect((100, -500, 100, 100), &MONITORS), Some(0));
        assert_eq!(monitor_for_rect((0, 0, 10, 10), &[]), None);
    }

    #[test]
    fn an_empty_rect_is_its_top_left_pixel() {
        // On the shared edge the pixel is the second monitor's first column.
        assert_eq!(monitor_for_rect((1920, 100, 0, 0), &MONITORS), Some(1));
        assert_eq!(monitor_for_rect((1919, 100, 0, 0), &MONITORS), Some(0));
    }
}
