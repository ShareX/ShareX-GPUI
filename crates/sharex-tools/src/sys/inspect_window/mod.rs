//! Inspect window: reading and changing other applications' windows by handle. `cfg(target_os)` picks the backend;
//! on Linux the X11 one finds nothing in a Wayland session.

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

/// Whether Always on top and Opacity can change another application's window.
#[cfg(target_os = "windows")]
pub const CAN_CHANGE_WINDOWS: bool = true;
/// Whether Pick control can pick a control inside a window.
#[cfg(target_os = "windows")]
pub const CAN_PICK_CONTROLS: bool = true;
#[cfg(target_os = "windows")]
pub const STYLE_ROWS: crate::inspect_window::StyleRows = crate::inspect_window::StyleRows::Win32;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub(crate) use x11::*;

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) use other::*;

/// Elsewhere other applications' windows cannot be read or changed by handle (ShareX reads them with user32 only).
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod other {
    /// Whether Always on top and Opacity can change another application's window.
    pub const CAN_CHANGE_WINDOWS: bool = false;
    pub const CAN_PICK_CONTROLS: bool = false;
    pub const STYLE_ROWS: crate::inspect_window::StyleRows = crate::inspect_window::StyleRows::None;

    use crate::inspect_window::{Handle, ListedWindow, WindowDetails};
    use image::RgbaImage;

    pub fn visible_windows(_ignored: Handle) -> Vec<ListedWindow> {
        Vec::new()
    }

    pub fn window_at_point(_x: i32, _y: i32, _top_level: bool, _ignored: Handle) -> Handle {
        0
    }

    pub fn details(handle: Handle) -> WindowDetails {
        WindowDetails { handle, opacity: 255, ..Default::default() }
    }

    pub fn icon(_handle: Handle) -> Option<RgbaImage> {
        None
    }

    pub fn set_top_most(_handle: Handle, _top_most: bool) -> anyhow::Result<()> {
        anyhow::bail!("changing other windows is not supported on this platform")
    }

    pub fn set_opacity(_handle: Handle, _alpha: u8) -> anyhow::Result<()> {
        anyhow::bail!("changing other windows is not supported on this platform")
    }

    pub fn is_active_window_fullscreen() -> Option<bool> {
        None
    }
}
