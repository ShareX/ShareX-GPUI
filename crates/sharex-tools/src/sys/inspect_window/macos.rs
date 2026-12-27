//! Inspect window on macOS (#1138), past what the C# app does there (its `InspectWindowService` reads windows only
//! through user32, so it finds none). The windows come from `sharex_capture::windows`: the on-screen windows front to
//! back, from `CGWindowListCopyWindowInfo`, in the app's desktop pixels. Their titles need the Screen Recording
//! permission, which capture asks for anyway; without it a window has no title and is left out of the list, as
//! untitled windows are on Windows.
//!
//! macOS has no handle that reaches inside another app's window without the Accessibility API, so Pick control picks
//! the window, and the details have no class name or styles. One app can't change another's window level or alpha,
//! so Always on top and Opacity are read-only here ([`CAN_CHANGE_WINDOWS`]).
//!
//! Compiled for macOS but not yet run on a Mac (#1178).

use crate::inspect_window::{Handle, ListedWindow, Rect, StyleRows, WindowDetails};
use image::RgbaImage;
use sharex_capture::WindowInfo;

/// Whether Always on top and Opacity can change another application's window.
pub const CAN_CHANGE_WINDOWS: bool = false;
/// Pick control picks the window (#1332).
pub const CAN_PICK_CONTROLS: bool = true;
/// macOS windows have no Win32 styles, so their rows aren't shown (they read `WS_OVERLAPPED`).
pub const STYLE_ROWS: StyleRows = StyleRows::None;

fn all() -> Vec<WindowInfo> {
    sharex_capture::windows()
}

fn handle_of(w: &WindowInfo) -> Handle {
    w.handle as Handle
}

/// The visible windows with a title, sorted by title ignoring case, without `ignored` (the Inspect window).
pub fn visible_windows(ignored: Handle) -> Vec<ListedWindow> {
    listed(all(), ignored)
}

fn listed(windows: Vec<WindowInfo>, ignored: Handle) -> Vec<ListedWindow> {
    let mut out: Vec<ListedWindow> = windows
        .into_iter()
        .filter(|w| w.handle != 0 && handle_of(w) != ignored && !w.title.trim().is_empty())
        .map(|w| ListedWindow { handle: handle_of(&w), title: w.title, process_name: w.app_name, icon: None })
        .collect();
    out.sort_by_key(|w| w.title.to_lowercase());
    out
}

/// The frontmost window under a desktop pixel; there are no controls to pick, so `top_level` changes nothing.
pub fn window_at_point(x: i32, y: i32, _top_level: bool, ignored: Handle) -> Handle {
    let found = at_point(&all(), x, y);
    if found == ignored { 0 } else { found }
}

fn at_point(windows: &[WindowInfo], x: i32, y: i32) -> Handle {
    windows.iter().find(|w| w.handle != 0 && w.bounds.contains(x, y)).map_or(0, handle_of)
}

/// What macOS reports of a window: its title, its application and process, and its frame.
pub fn details(handle: Handle) -> WindowDetails {
    details_in(&all(), handle)
}

fn details_in(windows: &[WindowInfo], handle: Handle) -> WindowDetails {
    let Some(w) = windows.iter().find(|w| handle_of(w) == handle && handle != 0) else {
        return WindowDetails { handle, opacity: 255, ..Default::default() };
    };
    let rect = Rect { x: w.bounds.x, y: w.bounds.y, width: w.bounds.width as i32, height: w.bounds.height as i32 };
    WindowDetails {
        handle,
        title: w.title.clone(),
        process_name: w.app_name.clone(),
        process_id: (w.pid != 0).then_some(w.pid),
        rectangle: rect,
        client_rectangle: rect,
        opacity: 255,
        ..Default::default()
    }
}

pub fn icon(_handle: Handle) -> Option<RgbaImage> {
    None
}

pub fn set_top_most(_handle: Handle, _top_most: bool) -> anyhow::Result<()> {
    anyhow::bail!("macOS does not let one application change another application's window level")
}

pub fn set_opacity(_handle: Handle, _alpha: u8) -> anyhow::Result<()> {
    anyhow::bail!("macOS does not let one application change another application's window opacity")
}

/// The app compares the active window with the screens itself.
pub fn is_active_window_fullscreen() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_capture::PixelRect;

    fn window(handle: u64, title: &str, x: i32) -> WindowInfo {
        WindowInfo { title: title.into(), app_name: "App".into(), pid: 42, bounds: PixelRect { x, y: 0, width: 100, height: 100 }, handle, kind: sharex_capture::WindowKind::Window }
    }

    #[test]
    fn windows_are_listed_by_title_and_picked_front_first() {
        let windows = vec![window(3, "beta", 0), window(1, "Alpha", 50), window(2, "", 0), window(4, "Mine", 0)];
        let list = listed(windows.clone(), 4);
        assert_eq!(list.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["Alpha", "beta"]);
        // The front window (first in the list) wins where they overlap.
        assert_eq!(at_point(&windows, 60, 10), 3);
        assert_eq!(at_point(&windows, 120, 10), 1);
        assert_eq!(at_point(&windows, 500, 10), 0);
        let d = details_in(&windows, 1);
        assert_eq!((d.title.as_str(), d.process_name.as_str(), d.process_id), ("Alpha", "App", Some(42)));
        assert_eq!(d.rectangle, Rect { x: 50, y: 0, width: 100, height: 100 });
        assert_eq!(details_in(&windows, 9).title, "");
    }
}
