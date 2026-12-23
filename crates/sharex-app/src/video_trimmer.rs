//! How ShareX opens the Video trimmer (`TaskHelpers.OpenVideoTrimmer`): the Tools menu, its hotkey (with a file from the
//! Explorer context menu), and "Trim video" of the main window and History.

use crate::state::AppState;
use gpui::App;
use sharex_core::settings::TaskSettings;
use sharex_video_editor_ui::VideoTrimmerServices;
use std::path::PathBuf;
use std::rc::Rc;

/// Opens a trimmer of its own, with `file` when given.
pub fn open(file: Option<PathBuf>, task: Option<TaskSettings>, cx: &mut App) {
    // The menus run this inside the main window's update, where its screen can't be read.
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        let task = task.unwrap_or_else(|| AppState::get(cx).default_task_settings());
        let services = VideoTrimmerServices {
            export: crate::video_editor::export_services(&task),
            // Found only when the export starts: the video plays without it.
            ffmpeg: Rc::new(move |cx| crate::video_thumbnailer_window::check_ffmpeg(&task, cx)),
            title_icon: Some(Rc::new(crate::app_icon::render_image)),
            screen,
        };
        crate::photo_editor::open_in_front(cx, |cx| sharex_video_editor_ui::show_trimmer(services, file, cx));
    });
}
