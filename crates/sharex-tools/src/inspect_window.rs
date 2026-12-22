//! Inspect window (`ShareX.Tools/Tools/InspectWindow`): the properties of a window or control picked on screen or
//! chosen from the list of visible windows, and its always-on-top and opacity settings.
//!
//! ShareX reads and changes other applications' windows through user32 only (`InspectWindowService` and `WindowInfo`).
//! macOS (#1138) and Linux on X11 have their own backends in `sys::inspect_window`. A Wayland session has none: the app
//! leaves the list empty and offers no picking there, as sharex-session's plan for the window list says.

use image::RgbaImage;

/// A native window handle (`HWND`); 0 is none.
pub type Handle = isize;

/// A rectangle in desktop pixels (`System.Drawing.Rectangle`).
pub use crate::ruler::Rect;

/// A window in the Select window list (`InspectWindowListItem`).
pub struct ListedWindow {
    pub handle: Handle,
    pub title: String,
    pub process_name: String,
    pub icon: Option<RgbaImage>,
}

impl ListedWindow {
    /// `DisplayName`: the title, then the process name after a dash.
    pub fn display_name(&self) -> String {
        display_name(&self.title, &self.process_name)
    }
}

/// `InspectWindowListItem.DisplayName`.
pub fn display_name(title: &str, process_name: &str) -> String {
    if process_name.trim().is_empty() { title.to_string() } else { format!("{title}  \u{2014}  {process_name}") }
}

/// What `WindowInfo` reads of a window. A value that cannot be read is empty (`TryGet`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowDetails {
    pub handle: Handle,
    pub title: String,
    pub class_name: String,
    pub process_name: String,
    pub process_file_name: String,
    pub process_id: Option<u32>,
    /// `CaptureHelpers.GetWindowRectangle`: the frame without invisible resize borders.
    pub rectangle: Rect,
    /// `NativeMethods.GetClientRect`: the client area in desktop pixels.
    pub client_rectangle: Rect,
    pub style: u32,
    pub ex_style: u32,
    /// X11: the instance half of `WM_CLASS` (`class_name` is its class half).
    pub instance_name: String,
    /// X11: the `_NET_WM_WINDOW_TYPE` atoms, by name.
    pub window_types: Vec<String>,
    /// X11: the `_NET_WM_STATE` atoms, by name.
    pub window_states: Vec<String>,
    pub top_most: bool,
    /// `WindowInfo.Opacity`: 255 unless the window is layered.
    pub opacity: u8,
}

/// What the Inspect window shows in place of the window styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleRows {
    /// Window styles and Extended window styles (Windows).
    Win32,
    /// Instance name, Window type and Window state (X11).
    X11,
    /// Nothing: the system has no such properties to read (macOS).
    None,
}

/// The rows this system's windows have in place of Win32 styles.
pub fn style_rows() -> StyleRows {
    crate::sys::inspect_window::STYLE_ROWS
}

/// Whether Pick control can pick a control inside a window (Windows); elsewhere it would pick the window, so only
/// Pick window is offered (X11). macOS keeps both buttons (#1332).
pub fn can_pick_controls() -> bool {
    crate::sys::inspect_window::CAN_PICK_CONTROLS
}

/// The visible top-level windows with a title, sorted by title as the user's language sorts text, ignoring case
/// (`CurrentCultureIgnoreCase`), without `ignored` (the Inspect window itself) (`InspectWindowService.GetVisibleWindows`).
pub fn visible_windows(ignored: Handle) -> Vec<ListedWindow> {
    crate::sys::inspect_window::visible_windows(ignored)
}

/// The window or control under a desktop pixel; with `top_level` its top-level window (`GetWindowAtPoint`). A point on
/// `ignored` (the Inspect window) finds nothing: Windows hides it while picking, but a window manager may not minimize
/// it (i3), and then the user clicked the Inspect window they see, not what is behind it.
pub fn window_at_point(x: i32, y: i32, top_level: bool, ignored: Handle) -> Handle {
    crate::sys::inspect_window::window_at_point(x, y, top_level, ignored)
}

/// Reads a window's properties (`InspectWindowViewModel.UpdateWindowInfo`).
pub fn details(handle: Handle) -> WindowDetails {
    crate::sys::inspect_window::details(handle)
}

/// The window's small icon, else its big one (`NativeMethods.GetApplicationIcon`).
pub fn icon(handle: Handle) -> Option<RgbaImage> {
    if handle == 0 { None } else { crate::sys::inspect_window::icon(handle) }
}

/// Whether Always on top and Opacity can change another application's window: on Windows and X11; macOS doesn't let
/// one application change another's window level or alpha (#1138), so there they are not shown.
pub fn can_change_windows() -> bool {
    crate::sys::inspect_window::CAN_CHANGE_WINDOWS
}

/// `WindowInfo.TopMost` setter.
pub fn set_top_most(handle: Handle, top_most: bool) -> anyhow::Result<()> {
    crate::sys::inspect_window::set_top_most(handle, top_most)
}

/// `CaptureHelpers.IsActiveWindowFullscreen`: whether the foreground window covers its monitor (always `false` where
/// ShareX can't tell, outside Windows).
pub fn is_active_window_fullscreen() -> bool {
    crate::sys::inspect_window::is_active_window_fullscreen()
}

/// The test of `IsActiveWindowFullscreen`: a window that isn't the desktop (`Progman`, `WorkerW`) and whose rectangle
/// contains its monitor's (`Rectangle.Contains`).
pub fn covers_monitor(class_name: &str, window: Rect, monitor: Rect) -> bool {
    if ["Progman", "WorkerW"].iter().any(|c| c.eq_ignore_ascii_case(class_name)) {
        return false;
    }
    window.x <= monitor.x && monitor.x + monitor.width <= window.x + window.width && window.y <= monitor.y && monitor.y + monitor.height <= window.y + window.height
}

/// `WindowInfo.Opacity` setter: layered with this alpha below 255, not layered at 255.
pub fn set_opacity(handle: Handle, alpha: u8) -> anyhow::Result<()> {
    crate::sys::inspect_window::set_opacity(handle, alpha)
}

/// `Opacity = Math.Round(opacity / 255d * 100d)`: the slider's percentage for an alpha.
pub fn opacity_percent(alpha: u8) -> f32 {
    (alpha as f64 / 255.0 * 100.0).round_ties_even() as f32
}

/// `OnOpacityChanged`: the alpha for a slider percentage, clamped to 10..100 (`Math.Round` rounds halves to even).
pub fn opacity_alpha(percent: f32) -> u8 {
    (percent.clamp(10.0, 100.0) as f64 / 100.0 * 255.0).round_ties_even() as u8
}

/// `$"0x{handle.ToInt64():X8}"`.
pub fn format_handle(handle: Handle) -> String {
    format!("0x{:08X}", handle as i64)
}

/// `FormatRectangle`: empty for an empty rectangle, else `format` with `{0}` to `{3}` replaced by X, Y, width and
/// height (`InspectWindowViewModel_Rectangle_format`).
pub fn format_rectangle(rect: Rect, format: &str) -> String {
    if rect.is_empty() {
        return String::new();
    }
    format
        .replace("{0}", &rect.x.to_string())
        .replace("{1}", &rect.y.to_string())
        .replace("{2}", &rect.width.to_string())
        .replace("{3}", &rect.height.to_string())
}

/// `WindowStyles` (`ShareX.HelpersLib/Native/NativeEnums.cs`), one name per value, sorted by value. ShareX formats
/// both the style and the extended style with this one enum, and many values have several names (`WS_TABSTOP`,
/// `WS_MAXIMIZEBOX` and `WS_EX_CONTROLPARENT` are all 0x10000). .NET shows one of them, neither the first nor the last
/// declared, so these are the names .NET 11 printed for the legacy enum (measured, 23 Nov 2026).
const WINDOW_STYLES: &[(&str, u32)] = &[
    ("WS_OVERLAPPED", 0x0000_0000),
    ("WS_EX_DLGMODALFRAME", 0x0000_0001),
    ("WS_EX_NOPARENTNOTIFY", 0x0000_0004),
    ("WS_EX_TOPMOST", 0x0000_0008),
    ("WS_EX_ACCEPTFILES", 0x0000_0010),
    ("WS_EX_TRANSPARENT", 0x0000_0020),
    ("WS_EX_MDICHILD", 0x0000_0040),
    ("WS_EX_TOOLWINDOW", 0x0000_0080),
    ("WS_EX_WINDOWEDGE", 0x0000_0100),
    ("WS_EX_PALETTEWINDOW", 0x0000_0188),
    ("WS_EX_CLIENTEDGE", 0x0000_0200),
    ("WS_EX_OVERLAPPEDWINDOW", 0x0000_0300),
    ("WS_EX_CONTEXTHELP", 0x0000_0400),
    ("WS_EX_RIGHT", 0x0000_1000),
    ("WS_EX_RTLREADING", 0x0000_2000),
    ("WS_EX_LEFTSCROLLBAR", 0x0000_4000),
    ("WS_TABSTOP", 0x0001_0000),
    ("WS_MINIMIZEBOX", 0x0002_0000),
    ("WS_SIZEBOX", 0x0004_0000),
    ("WS_EX_LAYERED", 0x0008_0000),
    ("WS_HSCROLL", 0x0010_0000),
    ("WS_VSCROLL", 0x0020_0000),
    ("WS_EX_LAYOUTRTL", 0x0040_0000),
    ("WS_BORDER", 0x0080_0000),
    ("WS_CAPTION", 0x00C0_0000),
    ("WS_TILEDWINDOW", 0x00CF_0000),
    ("WS_MAXIMIZE", 0x0100_0000),
    ("WS_EX_COMPOSITED", 0x0200_0000),
    ("WS_CLIPSIBLINGS", 0x0400_0000),
    ("WS_DISABLED", 0x0800_0000),
    ("WS_VISIBLE", 0x1000_0000),
    ("WS_MINIMIZE", 0x2000_0000),
    ("WS_CHILDWINDOW", 0x4000_0000),
    ("WS_POPUP", 0x8000_0000),
    ("WS_POPUPWINDOW", 0x8088_0000),
];

/// `WindowStyles.ToString().Replace(", ", NewLine)`: .NET's `[Flags]` formatting, one name per line. An exact match
/// is that value's name; otherwise names are taken from the largest value down until every bit is covered, and
/// shown smallest first. Bits no name covers make it the decimal number.
pub fn format_window_styles(value: u32) -> String {
    if let Some((name, _)) = WINDOW_STYLES.iter().find(|(_, v)| *v == value) {
        return name.to_string();
    }
    let mut rest = value;
    let mut found = Vec::new();
    for (name, v) in WINDOW_STYLES.iter().rev() {
        if *v != 0 && rest & v == *v {
            rest &= !v;
            found.push(*name);
            if rest == 0 {
                break;
            }
        }
    }
    if rest != 0 {
        return value.to_string();
    }
    found.reverse();
    found.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_covering_its_monitor_is_fullscreen_unless_it_is_the_desktop() {
        let monitor = Rect { x: 0, y: 0, width: 1920, height: 1080 };
        assert!(covers_monitor("UnityWndClass", monitor, monitor));
        assert!(covers_monitor("Chrome_WidgetWin_1", Rect { x: -8, y: -8, width: 1936, height: 1096 }, monitor));
        assert!(!covers_monitor("Notepad", Rect { x: 0, y: 0, width: 1920, height: 1040 }, monitor));
        assert!(!covers_monitor("WorkerW", monitor, monitor));
        assert!(!covers_monitor("progman", monitor, monitor));
    }

    #[test]
    fn style_names_follow_dotnet_flags_formatting() {
        // Expected values printed by .NET 11 for `ShareX.HelpersLib.WindowStyles`.
        let cases: [(u32, &str); 14] = [
            (0, "WS_OVERLAPPED"),
            (0x16CF_0000, "WS_TILEDWINDOW, WS_EX_COMPOSITED, WS_CLIPSIBLINGS, WS_VISIBLE"),
            (0x0001_0000, "WS_TABSTOP"),
            (0x0004_0108, "WS_EX_TOPMOST, WS_EX_WINDOWEDGE, WS_SIZEBOX"),
            (0x0000_0300, "WS_EX_OVERLAPPEDWINDOW"),
            (0x1000_0002, "268435458"),
            (0x9400_0000, "WS_CLIPSIBLINGS, WS_VISIBLE, WS_POPUP"),
            (0x5601_0000, "WS_TABSTOP, WS_EX_COMPOSITED, WS_CLIPSIBLINGS, WS_VISIBLE, WS_CHILDWINDOW"),
            (0x1840_0000, "WS_EX_LAYOUTRTL, WS_DISABLED, WS_VISIBLE"),
            (0x1050_0000, "WS_HSCROLL, WS_EX_LAYOUTRTL, WS_VISIBLE"),
            (0x8088_0000, "WS_POPUPWINDOW"),
            (0x0002_000C, "WS_EX_NOPARENTNOTIFY, WS_EX_TOPMOST, WS_MINIMIZEBOX"),
            (0x0007_0000, "WS_TABSTOP, WS_MINIMIZEBOX, WS_SIZEBOX"),
            (0x200A_0000, "WS_MINIMIZEBOX, WS_EX_LAYERED, WS_MINIMIZE"),
        ];
        for (value, expected) in cases {
            assert_eq!(format_window_styles(value), expected.replace(", ", "\n"), "0x{value:08X}");
        }
    }

    #[test]
    fn opacity_rounds_like_dotnet() {
        assert_eq!(opacity_percent(255), 100.0);
        assert_eq!(opacity_percent(128), 50.0);
        assert_eq!(opacity_percent(0), 0.0);
        // 25.5, 76.5 and 127.5 round to the even neighbour.
        assert_eq!(opacity_alpha(10.0), 26);
        assert_eq!(opacity_alpha(30.0), 76);
        assert_eq!(opacity_alpha(50.0), 128);
        assert_eq!(opacity_alpha(100.0), 255);
        assert_eq!(opacity_alpha(0.0), 26);
    }

    #[test]
    fn formats_handles_rectangles_and_names() {
        assert_eq!(format_handle(0x1A2B), "0x00001A2B");
        assert_eq!(format_handle(0x1_2345_6789), "0x123456789");
        let format = "X: {0}  Y: {1}  |  Width: {2}  Height: {3}";
        assert_eq!(format_rectangle(Rect { x: -8, y: 10, width: 800, height: 600 }, format), "X: -8  Y: 10  |  Width: 800  Height: 600");
        assert_eq!(format_rectangle(Rect::default(), format), "");
        assert_eq!(format_rectangle(Rect { x: 5, y: 5, width: 0, height: 0 }, format), "X: 5  Y: 5  |  Width: 0  Height: 0");
        assert_eq!(display_name("Untitled - Notepad", "notepad"), "Untitled - Notepad  \u{2014}  notepad");
        assert_eq!(display_name("Desktop", " "), "Desktop");
    }
}
