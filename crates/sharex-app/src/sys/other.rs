//! macOS and Linux. The system accent color comes from AppKit on macOS and from the XDG desktop portal on Linux X11 and
//! Wayland. The light or dark preference follows the system through GPUI everywhere. The taskbar progress has no
//! counterpart here.

#[cfg(all(unix, not(target_os = "macos")))]
pub use super::xdg_desktop_portal::{system_accent_color, watch_system_colors, ColorWatch};

#[cfg(target_os = "macos")]
pub use super::appkit::{system_accent_color, watch_system_colors, ColorWatch};

/// Hotkeys by a Windows key code, for keys without a name: on Windows only.
pub struct RawHotkeys;

impl RawHotkeys {
    pub fn new(_events: async_channel::Sender<global_hotkey::GlobalHotKeyEvent>) -> Self {
        Self
    }

    pub fn id(_key: i32, _modifiers: global_hotkey::hotkey::Modifiers) -> Option<u32> {
        None
    }

    pub fn register(&mut self, _key: i32, _modifiers: global_hotkey::hotkey::Modifiers) -> Result<u32, crate::hotkeys::HotkeyFailureReason> {
        Err(crate::hotkeys::HotkeyFailureReason::UnsupportedKey)
    }

    pub fn unregister_all(&mut self) {}
}

/// Asks the system to start ShareX again after an update or a restart closed it: Windows only, as in the reference.
pub fn register_restart_after_update_or_reboot() {}

/// The working set is trimmed on Windows only: macOS has no call for it, and on Linux `malloc_trim` would be a different
/// change (giving freed heap back), not measured yet.
pub const TRIMS_WORKING_SET: bool = false;

pub fn trim_working_set() {}

/// Not asked outside Windows ([`TRIMS_WORKING_SET`]).
pub fn has_visible_window() -> bool {
    true
}

/// The taskbar button's progress: nothing outside Windows, as in the reference.
pub fn set_taskbar_progress(_native_handle: isize, _progress: super::TaskbarProgress) {}

/// Every monitor's bounds and work area in desktop pixels, where the system reports them: on X11 the desktop's
/// `_NET_WORKAREA` cut to each monitor, as Avalonia's X11 backend gives `Screen.WorkingArea`. None on macOS and Wayland,
/// so callers use the monitor bounds there (macOS keeps the menu bar and the Dock in them; Wayland desktops their panels).
pub fn monitor_work_areas() -> Vec<(super::DesktopRect, super::DesktopRect)> {
    let Some(work) = sharex_ui::native::work_area() else { return Vec::new() };
    sharex_capture::monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let bounds = (m.bounds.x, m.bounds.y, m.bounds.width as i32, m.bounds.height as i32);
            (bounds, crate::platform::work_area_on(bounds, Some(work)))
        })
        .collect()
}

/// Showing a popup by its native handle is only done on Windows (see the Windows version); elsewhere windows have no
/// native handle here and the caller shows them through GPUI.
pub fn show_popup_at(_native_handle: isize, _rect: Option<super::DesktopRect>, _activate: bool) -> bool {
    false
}

/// Choosing the display for a window's desktop rect is only needed on Windows (#416); elsewhere the caller keeps the
/// bounds it had. A move cannot abort ShareX there: macOS reports a display change after the current update (GPUI's
/// `report_display_change`), X11 reports none, and on Wayland the compositor places windows, which it reports from
/// GPUI's event loop rather than from inside a call ShareX makes.
pub fn window_placement(_rect: super::DesktopRect, _cx: &gpui::App) -> Option<(gpui::Bounds<gpui::Pixels>, Option<gpui::DisplayId>)> {
    None
}

/// A frame-only, click-through window region is only set on Windows; elsewhere the border window is left as it is.
pub fn make_frame_only(_native_handle: isize, _width: i32, _height: i32, _border: i32, _cx: &gpui::App) {}

/// Whether a window is shown: outside Windows a window "hidden" to the tray is minimized (`set_window_visible`), which
/// isn't read yet, so an open window counts as shown.
pub fn is_visible(_native_handle: isize) -> bool {
    true
}

/// Whether a window is minimized: not read outside Windows yet (GPUI does not report it), so a tool that hides in
/// the tray when minimized does so only from its Start button there.
pub fn is_minimized(_native_handle: isize) -> bool {
    false
}

/// Only needed on Windows, where GPUI's activation presses Alt.
pub fn set_foreground(_native_handle: isize) {}

/// The lines GPUI scrolls for one wheel notch: 3 on Linux X11 and Wayland (GPUI's `SCROLL_LINES`); on macOS GPUI
/// passes the system's line delta on, about 1 a notch.
pub fn wheel_lines_per_notch() -> f32 {
    if cfg!(target_os = "macos") { 1.0 } else { 3.0 }
}

/// Whether the taskbar is light; the tray follows the system theme here, so `None`.
#[cfg(not(target_os = "macos"))]
pub fn light_taskbar() -> Option<bool> {
    None
}

/// Whether the menu bar is light: the system's mode (`AppleInterfaceStyle`, `Dark` in dark mode and absent in light),
/// read without the appearance ShareX gives its own windows (#1545), which GPUI's window appearance reports.
#[cfg(target_os = "macos")]
pub fn light_taskbar() -> Option<bool> {
    use objc2_foundation::{ns_string, NSUserDefaults};
    let style = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleInterfaceStyle"));
    Some(light_interface_style(style.map(|s| s.to_string()).as_deref()))
}

/// [`light_taskbar`] from the `AppleInterfaceStyle` default.
#[cfg(any(target_os = "macos", test))]
fn light_interface_style(style: Option<&str>) -> bool {
    !style.is_some_and(|s| s.eq_ignore_ascii_case("dark"))
}

/// The user's UI language (`CultureInfo.CurrentUICulture`): the locale the environment names for messages.
#[cfg(not(target_os = "macos"))]
pub fn system_language() -> String {
    let var = |name: &str| std::env::var(name).ok();
    messages_language(var("LC_ALL").as_deref(), var("LC_MESSAGES").as_deref(), var("LANG").as_deref())
}

/// The user's UI language (`CultureInfo.CurrentUICulture`): on macOS the current `NSLocale`, as .NET reads it there.
#[cfg(target_os = "macos")]
pub fn system_language() -> String {
    super::macos_locale::system_language()
}

/// The language of the messages locale, in the order .NET's `CurrentUICulture` gets it from ICU's default locale
/// (`uprv_getPOSIXIDForCategory(LC_MESSAGES)`): `LC_ALL`, then `LC_MESSAGES`, then `LANG`, with the codeset (`.UTF-8`)
/// and modifier (`@euro`) dropped. `C`, `POSIX` or nothing gives English, as ICU's `en_US_POSIX` gives the invariant
/// culture. An empty variable counts as unset, as POSIX and glibc's `setlocale` read them; ICU outside Solaris takes
/// it as set when nothing has called `setlocale` yet (D151). That is .NET on Linux; on macOS it reads the system's
/// locale instead ([`system_language`], #1417).
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn messages_language(lc_all: Option<&str>, lc_messages: Option<&str>, lang: Option<&str>) -> String {
    let name = [lc_all, lc_messages, lang].into_iter().flatten().find(|v| !v.is_empty()).unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or_default();
    if name.is_empty() || name == "C" || name == "POSIX" {
        return "en".into();
    }
    name.replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::{light_interface_style, messages_language};

    #[test]
    fn the_menu_bar_is_light_unless_the_system_style_is_dark() {
        assert!(light_interface_style(None));
        assert!(!light_interface_style(Some("Dark")));
        assert!(light_interface_style(Some("Light")));
    }

    #[test]
    fn messages_language_follows_icu_order() {
        assert_eq!(messages_language(None, None, Some("de_DE.UTF-8")), "de-DE");
        assert_eq!(messages_language(Some("ja_JP.UTF-8"), Some("fr_FR.UTF-8"), Some("de_DE.UTF-8")), "ja-JP");
        // LC_MESSAGES comes before LANG.
        assert_eq!(messages_language(None, Some("fr_FR.UTF-8"), Some("de_DE.UTF-8")), "fr-FR");
        // An empty variable counts as unset.
        assert_eq!(messages_language(Some(""), Some(""), Some("de_DE.UTF-8")), "de-DE");
        assert_eq!(messages_language(None, None, Some("de_DE@euro")), "de-DE");
        assert_eq!(messages_language(None, None, Some("pt_BR.utf8")), "pt-BR");
    }

    #[test]
    fn posix_locale_is_english() {
        assert_eq!(messages_language(None, None, None), "en");
        assert_eq!(messages_language(None, None, Some("C.UTF-8")), "en");
        assert_eq!(messages_language(Some("POSIX"), None, Some("de_DE.UTF-8")), "en");
        assert_eq!(messages_language(Some("C"), Some("fr_FR.UTF-8"), None), "en");
    }
}
