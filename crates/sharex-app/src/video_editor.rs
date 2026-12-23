//! How ShareX opens the Video editor: the Tools menu, its hotkey (with a file from the Explorer context menu), and "Edit
//! video" of the main window and History.

use crate::state::AppState;
use gpui::App;
use sharex_core::settings::task::TaskSettings;
use sharex_core::task_helpers::TaskMetadata;
use sharex_video_editor_ui::{ExportServices, VideoEditorServices};
use std::path::PathBuf;
use std::rc::Rc;

/// Opens an editor of its own with `files` on its timeline, or with the project among them.
pub fn open(files: Vec<PathBuf>, task: Option<TaskSettings>, cx: &mut App) {
    // The menus run this inside the main window's update, where its screen can't be read.
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        let state = AppState::get(cx);
        let task = task.unwrap_or_else(|| state.default_task_settings());
        let folder = sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, &task, &TaskMetadata::default());
        let services = VideoEditorServices {
            default_folder: Some(folder),
            import_folder: Some(Rc::new(|cx| {
                let folder = &AppState::get(cx).config.video_editor_import_directory;
                (!folder.is_empty()).then(|| PathBuf::from(folder))
            })),
            save_import_folder: Some(Rc::new(|folder, cx| {
                let folder = folder.to_string_lossy().into_owned();
                if AppState::get(cx).config.video_editor_import_directory != folder {
                    let state = AppState::get_mut(cx);
                    state.config.video_editor_import_directory = folder;
                    state.save();
                }
            })),
            export: export_services(&task),
            pointer_folder: crate::screen_recording::pointer_log::folder(&state.paths),
            title_icon: Some(Rc::new(crate::app_icon::render_image)),
            screen,
        };
        crate::photo_editor::open_in_front(cx, |cx| sharex_video_editor_ui::show(services, files, cx));
    });
}

/// What the Video editor and the Video trimmer do with an exported file: upload it with `task`'s settings, and play the
/// sound of a finished task.
pub(crate) fn export_services(task: &TaskSettings) -> ExportServices {
    let (upload, sound) = (task.clone(), task.clone());
    ExportServices {
        upload_file: Some(Rc::new(move |path, cx| crate::upload_jobs::upload_file(path, upload.clone(), cx))),
        on_exported: Some(Rc::new(move |_| crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &sound))),
    }
}
