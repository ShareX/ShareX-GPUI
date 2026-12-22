//! Windows: window enumeration with `windows-sys`, the desktop wallpaper, and HDR displays' frames for the colour
//! correction (`windows`, DXGI Desktop Duplication). Screen capture itself goes through xcap (GDI `BitBlt`).

pub(crate) mod hdr;
pub(crate) mod transparent;
pub(crate) mod input;
mod cursor;
pub(crate) mod desktop_icons;
pub(crate) mod display_names;
mod grab;
mod transitions;
mod wallpaper;
mod window_list;

pub(crate) use cursor::*;
pub(crate) use grab::grab_monitors;
pub(crate) use transitions::{open_animation_off, OpenAnimationOff};
pub(crate) use wallpaper::desktop_wallpaper;
pub(crate) use window_list::*;

/// `s` as a NUL-terminated UTF-16 string for the Win32 `W` functions.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The UTF-16 text in `buf` up to its first NUL, or all of it when it has none.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
