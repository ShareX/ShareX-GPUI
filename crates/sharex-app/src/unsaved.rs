//! The editors' unsaved changes when ShareX itself is told to close. An editor asks about them when its own window
//! closes, but ShareX's exit takes the windows down without closing them one by one.

use crate::message_box::{self, Buttons, DialogResult, Icon, MessageBox};
use gpui::{AnyWindowHandle, App};
use sharex_audio_editor_ui::AudioEditorWindow;
use sharex_editor::EditorView;
use sharex_l10n::{main as m, tr};
use sharex_media_ui::documents::HasDocument as _;
use sharex_photo_editor_ui::PhotoEditorWindow;
use sharex_video_editor_ui::VideoEditorWindow;

/// The question is open.
struct Asking;

impl gpui::Global for Asking {}

/// Runs `then`, which closes ShareX, at once when nothing would be lost by it; otherwise when the user agrees.
pub fn before_closing(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    if !any(cx) {
        return then(cx);
    }
    // Told to close again while it asks.
    if cx.has_global::<Asking>() {
        return;
    }
    cx.set_global(Asking);
    message_box::show(question(), None, |answer, _, cx| {
        cx.remove_global::<Asking>();
        if answer == DialogResult::Yes {
            then(cx);
        }
    }, cx);
}

/// Whether closing one of the open editors would ask about unsaved changes.
pub fn any(cx: &App) -> bool {
    cx.windows().into_iter().any(|window| would_ask(window, cx))
}

fn would_ask(window: AnyWindowHandle, cx: &App) -> bool {
    if let Some(editor) = window.downcast::<EditorView>() {
        editor.read(cx).is_ok_and(EditorView::asks_to_close)
    } else if let Some(editor) = window.downcast::<PhotoEditorWindow>() {
        editor.read(cx).is_ok_and(PhotoEditorWindow::has_unsaved_changes)
    } else if let Some(editor) = window.downcast::<VideoEditorWindow>() {
        editor.read(cx).is_ok_and(|v| !v.is_saved())
    } else if let Some(editor) = window.downcast::<AudioEditorWindow>() {
        editor.read(cx).is_ok_and(|v| !v.is_saved())
    } else {
        false
    }
}

/// The question's first sentence, which says what is unsaved.
pub fn reason() -> &'static str {
    tr(m::UnsavedEditorChanges).lines().next().unwrap_or_default()
}

fn question() -> MessageBox {
    MessageBox::new(tr(m::UnsavedEditorChanges), "ShareX", Buttons::YesNo).icon(Icon::Warning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::Cell;
    use std::rc::Rc;

    /// The editors were opened with a copy of the options each: closing one keeps what changed in another meanwhile, and
    /// ShareX's exit keeps those of one that is still open.
    #[gpui::test]
    fn editors_keep_each_others_options(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = crate::test_support::temp_dir("editor-options");
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            cx.set_global(crate::state::AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true }));
        });
        let stored = |cx: &App| crate::state::AppState::get(cx).config.default_task_settings.image_editor_options();
        let options = cx.update(|cx| stored(cx));
        assert!(options.remember_window_state);
        let mut other = options.clone();
        other.canvas_fill_color = sharex_theme::Rgba8::rgb(0x123456);
        let config = sharex_editor::EditorConfig { on_options: Some(crate::jobs::editor_options_saver(None, options.clone())), ..Default::default() };
        let opened = options.clone();
        let editor = cx.add_window(move |_, cx| EditorView::new(image::RgbaImage::new(40, 30), opened, config, cx));
        cx.update(|cx| crate::jobs::editor_options_saver(None, options.clone())(&other, cx));
        editor.update(cx, |v, _, _| v.editor.options.show_exit_confirmation = !options.show_exit_confirmation).unwrap();
        cx.update(|cx| {
            sharex_editor::save_open_options(cx);
            let now = stored(cx);
            assert_eq!(now.show_exit_confirmation, !options.show_exit_confirmation, "the open editor's");
            assert_eq!(now.canvas_fill_color, other.canvas_fill_color, "the other's");
        });
    }

    #[gpui::test]
    fn closing_sharex_asks_while_an_image_editor_has_changes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let editor = cx.add_window(|_, cx| EditorView::new(image::RgbaImage::new(40, 30), Default::default(), Default::default(), cx));
        let closed = Rc::new(Cell::new(0));
        let close = |cx: &mut TestAppContext| {
            let closed = closed.clone();
            cx.update(|cx| before_closing(cx, move |_| closed.set(closed.get() + 1)));
            cx.run_until_parked();
        };
        // Nothing would be lost.
        close(cx);
        assert_eq!((closed.get(), cx.windows().len()), (1, 1));
        editor
            .update(cx, |v, _, _| {
                v.editor.options.show_exit_confirmation = true;
                v.editor.flatten(image::RgbaImage::new(40, 30));
            })
            .unwrap();
        assert!(cx.update(|cx| any(cx)));
        close(cx);
        assert_eq!((closed.get(), cx.windows().len()), (1, 2), "the question is open");
        close(cx);
        assert_eq!((closed.get(), cx.windows().len()), (1, 2), "and it is asked once");
        // An editor that closes without a question loses its changes without one here too.
        editor.update(cx, |v, _, _| v.editor.options.show_exit_confirmation = false).unwrap();
        assert!(!cx.update(|cx| any(cx)));
    }
}
