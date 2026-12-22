//! Files dropped on the window (`OnDragOver`, `OnDrop`): an image is placed in the open document, or opened as one of
//! its own with Shift held or when no document is open; a project file always opens.

use crate::window::PhotoEditorWindow;
use gpui::{Context, DragMoveEvent, ExternalPaths, InteractiveElement, MouseButton, StatefulInteractiveElement, Window};
use sharex_photo_editor::image_io;
use std::path::{Path, PathBuf};

/// Whether a dropped file is placed in the open document rather than opened.
fn places(path: &Path, document_open: bool, shift: bool) -> bool {
    document_open && !shift && !image_io::is_project(path)
}

impl PhotoEditorWindow {
    /// `DragDrop.SetAllowDrop(this, true)` on the window's root.
    pub(crate) fn file_drop<E: InteractiveElement + StatefulInteractiveElement>(root: E, cx: &mut Context<Self>) -> E {
        root.on_drag_move::<ExternalPaths>(cx.listener(|v, e: &DragMoveEvent<ExternalPaths>, _, cx| {
            let paths = e.drag(cx);
            if v.dragged_files.as_ref() != Some(paths) {
                v.dragged_files = Some(paths.clone());
            }
        }))
        .on_file_drop_exit(cx.listener(|v, _, _, _| v.dragged_files = None))
        .on_drop(cx.listener(|v, paths: &ExternalPaths, window, cx| {
            v.dragged_files = None;
            v.files_dropped(paths.paths().to_vec(), window, cx);
        }))
        // A file drag presses no button, so one that seems to be on at a press is stale.
        .capture_any_mouse_down(cx.listener(|v, _, window, cx| {
            if v.dragged_files.take().is_some() {
                cx.stop_active_drag(window);
            }
        }))
        // GPUI gives a drop to a hovered element, and nothing is hovered after a key press: those drops come here.
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|v, _, window, cx| {
                if let Some(paths) = v.dragged_files.take()
                    && cx.stop_active_drag(window)
                {
                    v.files_dropped(paths.paths().to_vec(), window, cx);
                }
            }),
        )
    }

    /// `OnDrop`: the files the editor can open, one after another.
    fn files_dropped(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy || Self::dialog_open(window, cx) {
            return;
        }
        let shift = sharex_ui::keys::shift_held_for_drop(window);
        // A placed image is a history step, so text being typed is committed first, as before a menu command.
        self.end_text_editing_now(true, window, cx);
        for path in paths.iter().filter(|p| image_io::is_supported(p)) {
            if places(path, self.active.is_some(), shift) {
                self.place_file(path, window, cx);
            } else {
                self.open_file(path, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_placed_and_projects_open() {
        let (image, project) = (Path::new("a/photo.PNG"), Path::new("a/work.sxpe"));
        assert!(places(image, true, false));
        assert!(!places(image, true, true), "Shift opens it");
        assert!(!places(image, false, false), "nothing to place it in");
        assert!(!places(project, true, false));
        assert!(image_io::is_supported(image) && image_io::is_supported(project));
        assert!(!image_io::is_supported(Path::new("a/notes.txt")) && !image_io::is_supported(Path::new("a/folder")));
    }
}
