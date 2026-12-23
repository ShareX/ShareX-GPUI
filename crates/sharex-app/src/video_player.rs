//! How ShareX opens the Video player (`TaskHelpers.OpenVideoPlayer`): the Tools menu.

use gpui::App;
use sharex_video_editor_ui::VideoPlayerServices;
use std::path::PathBuf;
use std::rc::Rc;

/// Opens a player of its own, playing `file` when given.
pub fn open(file: Option<PathBuf>, cx: &mut App) {
    // The menus run this inside the main window's update, where its screen can't be read.
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        let services = VideoPlayerServices { title_icon: Some(Rc::new(crate::app_icon::render_image)), screen };
        crate::photo_editor::open_in_front(cx, |cx| sharex_video_editor_ui::show_player(services, file, cx));
    });
}
