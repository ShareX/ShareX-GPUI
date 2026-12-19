//! Dragging files out of a window to other apps (`DragDrop.DoDragDropAsync` with `DataTransferItem.CreateFile`), for
//! the main window's tasks and the history windows.
//!
//! A view keeps a [`Gesture`]: a left press on a draggable item arms it, and the move that passes the threshold starts
//! the drag with [`start`]. The C# app offers the files and nothing else, with the copy effect only, and does nothing
//! after the drop. It sets no drag image. The toast notification allows copy or move and wants to know when the drag
//! is over ([`start_with`]).
//!
//! - Windows: OLE's drag loop with the files as `CF_HDROP`, no drag image (`sys/windows_drag.rs`).
//! - X11 and Wayland: ShareX's copy of GPUI Fast's Linux platform (`gpui_linux::file_drag`), with the files as
//!   `text/uri-list` and the same actions (`sys/linux_drag.rs`). GPUI itself has no outbound drag on X11, and on
//!   Wayland its own drag offers the move action too, which would let a file manager move the file out of ShareX's
//!   folder.
//! - macOS: an AppKit drag session with the files as file URLs and each file's icon (`sys/macos_drag.rs`). GPUI's own
//!   drag starts after 2px and takes the click before the files are known.

use gpui::{App, Pixels, Point, Size, Window, WindowId};
use std::path::{Path, PathBuf};

/// The history windows' threshold: the drag starts when the pointer has moved 5px or more across or down
/// (`Math.Abs(current.X - _dragStart.X) < 5 && Math.Abs(current.Y - _dragStart.Y) < 5` returns).
pub const HISTORY_THRESHOLD: Size<Pixels> = Size { width: gpui::px(5.0), height: gpui::px(5.0) };

/// The main window's threshold: half the system's drag rectangle (`PlatformSettings.GetTapSize(PointerType.Mouse) / 2`),
/// which Avalonia reads from `SM_CXDRAG` and `SM_CYDRAG` on Windows (4px by default) and sets to 4px elsewhere.
pub fn tap_threshold() -> Size<Pixels> {
    let (w, h) = crate::sys::drag_rectangle();
    Size { width: gpui::px(w / 2.0), height: gpui::px(h / 2.0) }
}

/// Whether the pointer has left the box around `start` (`< width` across and `< height` down stays inside).
pub fn passed_threshold(start: Point<Pixels>, current: Point<Pixels>, threshold: Size<Pixels>) -> bool {
    (current.x - start.x).abs() >= threshold.width || (current.y - start.y).abs() >= threshold.height
}

/// Whether the file system ignores the case of file names: Windows and macOS.
const IGNORE_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// The files of `paths` that can be dragged: not blank, an existing file (`File.Exists`, so not a folder), each once
/// in the order given. Case is ignored (`Distinct(StringComparer.OrdinalIgnoreCase)`) where the file system
/// ignores it ([`IGNORE_CASE`]): elsewhere `Shot.png` and `shot.png` are two files.
pub fn draggable_files<S: AsRef<str>>(paths: impl IntoIterator<Item = S>, exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    for path in paths {
        let path = path.as_ref();
        if path.trim().is_empty() || !exists(Path::new(path)) {
            continue;
        }
        let key = if IGNORE_CASE { path.to_lowercase() } else { path.to_string() };
        if seen.insert(key) {
            files.push(PathBuf::from(path));
        }
    }
    files
}

/// The press-and-move that starts a drag (`_dragPointerPressed`, `_dragStart` and `_dragStarted`). Where ShareX has
/// no drag source it never arms, so a press that moves stays a click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gesture {
    enabled: bool,
    pressed: Option<Point<Pixels>>,
    passed: bool,
}

impl Default for Gesture {
    fn default() -> Self {
        Gesture { enabled: crate::sys::FILE_DRAG, pressed: None, passed: false }
    }
}

impl Gesture {
    /// A left press on a draggable item, at `position`.
    pub fn press(&mut self, position: Point<Pixels>) {
        self.pressed = self.enabled.then_some(position);
        self.passed = false;
    }

    /// Forgets the press: the button came up, or the press was not on an item.
    pub fn cancel(&mut self) {
        self.pressed = None;
    }

    /// A pointer move. Returns true once, on the move that passes `threshold` with the left button still down; the
    /// caller then starts the drag, or does nothing when no files can be dragged. A move without the left button
    /// forgets the press.
    pub fn moved(&mut self, position: Point<Pixels>, left_down: bool, threshold: Size<Pixels>) -> bool {
        let Some(start) = self.pressed else { return false };
        if !left_down {
            self.pressed = None;
            return false;
        }
        if !passed_threshold(start, position, threshold) {
            return false;
        }
        self.pressed = None;
        self.passed = true;
        true
    }

    /// Whether a press is waiting for the move that starts the drag.
    pub fn armed(&self) -> bool {
        self.pressed.is_some()
    }

    /// Whether the last press went past the threshold, so its release is not a click (`wasDragging`).
    pub fn passed(&self) -> bool {
        self.passed
    }
}

/// What a drop target may do with the dragged files (`DragDropEffects`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effects {
    /// `DragDropEffects.Copy`: the main window and the history windows.
    Copy,
    /// `DragDropEffects.Copy | DragDropEffects.Move`: the toast notification. A file manager moves the file when the
    /// drop is on the same drive, as it does with its own drags.
    CopyOrMove,
}

/// Starts dragging `files` out of `window` with the copy effect. Does nothing when `files` is empty, and on systems
/// where ShareX has no drag source.
pub fn start(window: &Window, cx: &mut App, files: Vec<PathBuf>) {
    start_with(window, cx, files, Effects::Copy, |_| {});
}

/// Starts dragging `files` out of `window` with `effects`, and calls `on_end` once the drop is done or the drag was
/// cancelled (`await DragDrop.DoDragDropAsync`). Returns false, without calling `on_end`, when no drag started: `files`
/// is empty, another drag is still running, or ShareX has no drag source on this system.
pub fn start_with(window: &Window, cx: &mut App, files: Vec<PathBuf>, effects: Effects, on_end: impl FnOnce(&mut App) + 'static) -> bool {
    if files.is_empty() {
        return false;
    }
    crate::sys::start_file_drag(window, cx, files, effects, Box::new(on_end))
}

/// The window a file drag that [`start`] began is coming from, while it lasts. A window that takes dropped files
/// ignores its own drag, as the main window does while `_thumbnailDragSource` is set.
pub fn source_window() -> Option<WindowId> {
    crate::sys::file_drag_source()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn threshold_is_a_box_not_a_circle() {
        let start = point(px(10.0), px(10.0));
        assert!(!passed_threshold(start, point(px(14.9), px(14.9)), HISTORY_THRESHOLD));
        assert!(passed_threshold(start, point(px(15.0), px(10.0)), HISTORY_THRESHOLD));
        assert!(passed_threshold(start, point(px(10.0), px(5.0)), HISTORY_THRESHOLD));
        let two = Size { width: px(2.0), height: px(2.0) };
        assert!(!passed_threshold(start, point(px(11.0), px(11.0)), two));
        assert!(passed_threshold(start, point(px(8.0), px(10.0)), two));
    }

    fn enabled() -> Gesture {
        Gesture { enabled: true, ..Gesture::default() }
    }

    #[test]
    fn gesture_starts_once_with_the_left_button_down() {
        let mut g = enabled();
        assert!(!g.moved(point(px(50.0), px(50.0)), true, HISTORY_THRESHOLD), "no press, no drag");
        g.press(point(px(0.0), px(0.0)));
        assert!(!g.moved(point(px(4.0), px(4.0)), true, HISTORY_THRESHOLD));
        assert!(!g.passed());
        assert!(g.moved(point(px(0.0), px(5.0)), true, HISTORY_THRESHOLD));
        assert!(g.passed());
        assert!(!g.moved(point(px(0.0), px(20.0)), true, HISTORY_THRESHOLD), "only the first move starts it");
        g.press(point(px(0.0), px(0.0)));
        assert!(!g.passed(), "a new press is a click again");
    }

    #[test]
    fn gesture_forgets_a_press_without_the_button_or_after_cancel() {
        let mut g = enabled();
        g.press(point(px(0.0), px(0.0)));
        assert!(!g.moved(point(px(9.0), px(0.0)), false, HISTORY_THRESHOLD));
        assert!(!g.moved(point(px(9.0), px(0.0)), true, HISTORY_THRESHOLD), "the release ended it");
        g.press(point(px(0.0), px(0.0)));
        g.cancel();
        assert!(!g.moved(point(px(9.0), px(0.0)), true, HISTORY_THRESHOLD));
        assert!(!g.passed());
        g.press(point(px(0.0), px(0.0)));
        assert!(g.armed());
        assert!(g.moved(point(px(5.0), px(0.0)), true, HISTORY_THRESHOLD));
        assert!(!g.armed(), "a started drag needs a new press");
    }

    #[test]
    fn draggable_files_keep_existing_files_once() {
        let exists = |p: &Path| !p.to_string_lossy().contains("missing");
        let files = draggable_files(["C:/a/One.png", "", "   ", "C:/a/missing.png", "c:/A/one.PNG", "C:/a/two.txt"], exists);
        if IGNORE_CASE {
            assert_eq!(files, [PathBuf::from("C:/a/One.png"), PathBuf::from("C:/a/two.txt")]);
        } else {
            assert_eq!(files, [PathBuf::from("C:/a/One.png"), PathBuf::from("c:/A/one.PNG"), PathBuf::from("C:/a/two.txt")]);
        }
        assert!(draggable_files(["https://example.com/a.png"], |_| false).is_empty(), "a URL-only entry has no file");
    }

    #[test]
    fn draggable_files_skip_folders() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!("sharex-drag-{}.txt", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let paths = [dir.to_string_lossy().into_owned(), file.to_string_lossy().into_owned()];
        assert_eq!(draggable_files(&paths, Path::is_file), [file.as_path()]);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_disabled_gesture_never_takes_the_click() {
        let mut g = Gesture { enabled: false, ..Gesture::default() };
        g.press(point(px(0.0), px(0.0)));
        assert!(!g.moved(point(px(50.0), px(0.0)), true, HISTORY_THRESHOLD));
        assert!(!g.passed());
    }

    #[test]
    fn the_tap_threshold_is_half_the_drag_rectangle() {
        let (w, h) = crate::sys::drag_rectangle();
        assert_eq!(tap_threshold(), Size { width: px(w / 2.0), height: px(h / 2.0) });
    }
}
