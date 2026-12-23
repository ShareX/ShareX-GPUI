//! Files, images and text dropped on the main window from ShareX's own drop target (`sharex_ui::drop_target`), where
//! the system lets it read more than files: Windows, and text on X11, Wayland and macOS (#436). There, files still
//! come as GPUI's file drops, which `MainWindow::render` handles (`on_drop::<ExternalPaths>`).

use super::MainWindow;
use crate::state::AppState;
use gpui::{App, Context, Window, WindowHandle};
use sharex_ui::drop_target::{DropEvent, DropKind};

/// Puts the drop target on the main window, once it is open.
pub(super) fn register(handle: WindowHandle<MainWindow>, cx: &mut App) {
    let _ = handle.update(cx, |_, window, cx| {
        sharex_ui::drop_target::register(window, cx, move |event, cx| {
            let _ = handle.update(cx, |view, window, cx| view.on_drop_event(event, window, cx));
        });
    });
}

impl MainWindow {
    /// `OnDragEnter`, `OnDragLeave` and `OnDrop` for the drop target's drags (a drag the window started itself never
    /// comes here). While the window shows a prompt it takes no drop, as ShareX's modal dialogs block the window.
    fn on_drop_event(&mut self, event: DropEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DropEvent::Enter(kind) => {
                let kind = (!super::drop_blocked(window, cx)).then_some(kind);
                if self.dropping != kind {
                    // An open flyout would cover the overlay.
                    if kind.is_some() {
                        self.flyout = None;
                        self.task_area_menu = None;
                    }
                    self.dropping = kind;
                    cx.notify();
                }
            }
            DropEvent::Leave => {
                if self.dropping.take().is_some() {
                    cx.notify();
                }
                self.clear_combine(cx);
            }
            // The window's own drag of a task's file: the combine drop zones.
            DropEvent::OwnOver(position) => self.own_drag_over(position, cx),
            DropEvent::OwnDrop(position) => self.own_drag_drop(position, cx),
            DropEvent::Drop(data) => {
                self.dropping = None;
                cx.notify();
                if super::drop_blocked(window, cx) {
                    return;
                }
                if let Some(upload) = data.into_upload() {
                    // `UploadManager.DragDropUpload` with the default task settings, after the drop event (the upload
                    // may open a confirmation window).
                    cx.defer(move |cx| {
                        let task = AppState::get(cx).default_task_settings();
                        crate::upload_jobs::drag_drop_upload(upload, task, cx);
                    });
                }
            }
        }
    }

    /// What the drop overlay shows: a drag from the drop target, or GPUI's file drag.
    pub(super) fn drop_overlay_kind(&self) -> Option<DropKind> {
        self.dropping.or(self.dragged_files.as_ref().map(|_| DropKind::Files))
    }
}

/// The overlay's title and description (`UpdateDropOverlay`).
pub(super) fn overlay_text(kind: DropKind) -> (&'static str, &'static str) {
    use sharex_l10n::{main as m, tr};
    match kind {
        DropKind::Files => (tr(m::MainWindow_ReleaseToUploadFiles), tr(m::MainWindow_FilesDroppedUploadDescription)),
        DropKind::Text => (tr(m::MainWindow_ReleaseToUploadText), tr(m::MainWindow_TextDroppedUploadDescription)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overlay_says_what_is_dropped() {
        // `tr` reads English until a language is set.
        assert_eq!(overlay_text(DropKind::Files).0, "Release to upload files");
        assert_eq!(overlay_text(DropKind::Text), ("Release to upload text", "Text dropped here will be uploaded by ShareX."));
    }
}
