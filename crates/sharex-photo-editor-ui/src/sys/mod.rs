//! What differs between systems for the window's own title bar and its window states.

/// Whether the window draws its own minimize, maximize and close buttons. macOS keeps its traffic lights, which the
/// title bar leaves room for on the left instead.
pub const DRAWS_CAPTION_BUTTONS: bool = !cfg!(target_os = "macos");

/// Whether Cmd also works where a gesture or a click says Ctrl (D161): on macOS, where Cmd is the shortcut key and
/// Control with a click is the right click.
pub const CMD_IS_CTRL: bool = cfg!(target_os = "macos");

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::restore;

/// Gives a maximized window its normal size and place back (`WindowState.Normal`). GPUI's zoom toggles outside
/// Windows.
#[cfg(not(windows))]
pub fn restore(window: &mut gpui::Window) {
    if window.is_maximized() {
        window.zoom_window();
    }
}

/// Room on the left of the title bar for the system's window buttons (macOS's traffic lights).
pub const SYSTEM_BUTTONS_INSET: f32 = if cfg!(target_os = "macos") { 70.0 } else { 0.0 };
