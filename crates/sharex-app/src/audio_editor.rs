//! How ShareX opens the Audio editor: the Tools menu, its hotkey (with a file from the Explorer context menu), and "Edit
//! audio" of the main window and History.

use crate::state::AppState;
use gpui::App;
use sharex_audio_editor_ui::AudioEditorServices;
use sharex_core::settings::task::TaskSettings;
use sharex_core::task_helpers::TaskMetadata;
use std::path::PathBuf;
use std::rc::Rc;

/// Opens an editor of its own with `files` on tracks, or with the project among them.
pub fn open(files: Vec<PathBuf>, task: Option<TaskSettings>, cx: &mut App) {
    // The menus run this inside the main window's update, where its screen can't be read.
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        let state = AppState::get(cx);
        let task = task.unwrap_or_else(|| state.default_task_settings());
        let folder = sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, &task, &TaskMetadata::default());
        let services = AudioEditorServices {
            default_folder: Some(folder),
            recordings_folder: (!state.paths.sandbox).then(|| state.paths.personal_folder.join("AudioEditor").join("Recordings")),
            import_folder: Some(Rc::new(|cx| {
                let folder = &AppState::get(cx).config.audio_editor_import_directory;
                (!folder.is_empty()).then(|| PathBuf::from(folder))
            })),
            save_import_folder: Some(Rc::new(|folder, cx| {
                let folder = folder.to_string_lossy().into_owned();
                if AppState::get(cx).config.audio_editor_import_directory != folder {
                    let state = AppState::get_mut(cx);
                    state.config.audio_editor_import_directory = folder;
                    state.save();
                }
            })),
            export: crate::video_editor::export_services(&task),
            title_icon: Some(Rc::new(crate::app_icon::render_image)),
            screen,
        };
        crate::photo_editor::open_in_front(cx, |cx| sharex_audio_editor_ui::show(services, files, cx));
    });
}
