//! The icon every window shows in its frame, on the taskbar and in the window switcher (Avalonia's `Window.Icon`,
//! which ShareX binds on every window to one `ShareX.WindowIcon` resource).
//!
//! The app hands over where the icon comes from once ([`set_source`]), before its first window opens, and says when it
//! changed ([`changed`]); the platform gives it to every window it opens and again to the open ones:
//!
//! - Windows: each window's small and big icon (`WM_SETICON`), at its DPI. Without one Windows shows the executable's
//!   icon, which GPUI's window class takes, and can't follow a setting.
//! - X11: each window's `_NET_WM_ICON`, set before the window is mapped.
//! - Wayland: nothing; the compositor shows the icon of the app's desktop entry ([`app_id`]).
//! - macOS: nothing; windows have no icon there, and the Dock shows the bundle's.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// The icon at a size in device pixels, square.
pub type Source = fn(u32) -> Option<image::RgbaImage>;

static SOURCE: Mutex<Option<Source>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Gives every window opened from now on the icon `source` draws, and the open ones too.
pub fn set_source(source: Source) {
    *SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = Some(source);
    changed();
}

/// What every ShareX window names itself to the system (`WindowOptions::app_id`). On Wayland it is the name of ShareX's
/// desktop entry, `sharex.desktop`, letter for letter: KWin shows a window no other icon, and `ShareX` found none. On X11 it
/// is the window's class, which the C# app has as `ShareX`.
pub fn app_id() -> Option<String> {
    let wayland = cfg!(any(target_os = "linux", target_os = "freebsd")) && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    Some(app_id_on(wayland).into())
}

fn app_id_on(wayland: bool) -> &'static str {
    if wayland { "sharex" } else { "ShareX" }
}

/// The icon [`set_source`]'s source draws has changed: shows it on every open window.
pub fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    crate::sys::refresh_window_icons();
}

/// The icon at `size` pixels, if the app gave one.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "freebsd")), allow(dead_code))]
pub(crate) fn image(size: u32) -> Option<image::RgbaImage> {
    let source = (*SOURCE.lock().unwrap_or_else(|e| e.into_inner()))?;
    source(size)
}

/// Counts the icon's changes, so an icon made for an earlier one is not shown again.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wayland_window_is_named_as_the_desktop_entry() {
        let installer = include_str!("../../../packaging/linux/install-linux.sh");
        let name = app_id_on(true);
        assert!(installer.contains(&format!("/share/applications/{name}.desktop\"")));
        assert!(installer.lines().any(|line| line == format!("StartupWMClass={name}")));
    }
}
