//! How ShareX opens the Photo editor (`TaskHelpers.OpenPhotoEditor`, `OpenPhotoEditorTask` and
//! `CreatePhotoEditorServices`): the Tools menu, the `PhotoEditor` hotkey (with a file from the Explorer context
//! menu), the after capture task, the main window's and History's "Edit image in Photo editor".

use crate::state::AppState;
use gpui::App;
use sharex_core::settings::task::TaskSettings;
use sharex_core::task_helpers::TaskMetadata;
use sharex_core::settings::photo_editor::EditorSettings;
use sharex_photo_editor_ui::PhotoEditorServices;
use std::path::PathBuf;
use std::rc::Rc;

/// The file the C# app keeps the Photo editor settings in, read once as the first settings when the tools settings
/// have none yet. It is the C# app's, so it is left as it is.
const CSHARP_SETTINGS_FILE: &str = "PhotoEditor.json";

/// The Photo editor settings of the task's tools settings (`ToolsSettingsReference`), or the C# app's file in the
/// personal folder until the editor first saves them there (never read in the sandbox).
fn editor_settings(task: &TaskSettings, cx: &App) -> Option<EditorSettings> {
    let state = AppState::get(cx);
    state.tools_owner(task).photo_editor_options().or_else(|| {
        if state.paths.sandbox {
            return None;
        }
        let bytes = std::fs::read(state.paths.personal_folder.join(CSHARP_SETTINGS_FILE)).ok()?;
        EditorSettings::parse(&bytes).inspect_err(|e| log::warn!("the C# app's Photo editor settings could not be read: {e}")).ok()
    })
}

/// `CreatePhotoEditorServices`: the settings in the task's tools settings, the task's screenshots folder, and upload,
/// copy, pin, print, the after capture tasks and the screenshots with `task`.
fn services(task: &TaskSettings, cx: &mut App) -> PhotoEditorServices {
    let settings = editor_settings(task, cx);
    let state = AppState::get(cx);
    let default_folder = sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, task, &TaskMetadata::default());
    let (settings_task, upload_task, pin_task, run_task, region_task, fullscreen_task) = (task.clone(), task.clone(), task.clone(), task.clone(), task.clone(), task.clone());
    // What the settings were when this window last wrote or read them.
    let last = std::cell::RefCell::new(settings.clone().unwrap_or_default().normalize());
    PhotoEditorServices {
        settings,
        // Kept with the other tools' options, which ShareX writes when it saves its settings.
        save_settings: Some(Rc::new(move |settings, cx| {
            let owner = AppState::get_mut(cx).tools_owner_mut(&settings_task);
            let last = last.replace(settings.clone());
            // None yet: also those of the C# app are written then.
            let settings = owner.photo_editor_options().map_or_else(|| settings.clone(), |stored| sharex_core::settings::with_changes(&last, settings, &stored));
            owner.set_photo_editor_options(&settings);
        })),
        default_folder: Some(default_folder),
        upload_image: Some(Rc::new(move |image, cx| crate::upload_jobs::process_image_upload(image, upload_task.clone(), cx))),
        pin_image: Some(Rc::new(move |image, cx| crate::pin_to_screen::pin_image(image, &pin_task, cx))),
        print_image: crate::sys::print::AVAILABLE.then(|| -> sharex_photo_editor_ui::ImageAction { Rc::new(|image, cx| crate::print::print_image(std::sync::Arc::new(image), cx)) }),
        // `UploadManager.RunImageTask(copy, taskSettings)`.
        run_image_task: Some(Rc::new(move |image, _path, cx| crate::tasks::run_capture_task(image, TaskMetadata::default(), run_task.clone(), cx))),
        capture_region: Some(Rc::new(move |done, cx| crate::jobs::capture_region_image(&region_task, done, cx))),
        capture_fullscreen: Some(Rc::new(move |done, cx| crate::jobs::capture_fullscreen_image(&fullscreen_task, done, cx))),
        title_icon: Some(Rc::new(crate::app_icon::render_image)),
        screen: target_screen(cx),
    }
}

/// `PlaceOnMainWindowScreen`: the main window's screen while it is shown, else the one under the pointer (on X11 its
/// monitor, where GPUI has one display for all of them). The Photo and Image editors open there.
pub(crate) fn target_screen(cx: &mut App) -> Option<sharex_ui::window_place::TargetScreen> {
    crate::main_window::visible_screen(cx).or_else(|| sharex_ui::window_place::pointer_screen(cx)).or_else(|| {
        let cursor = sharex_capture::cursor_position()?;
        let display = crate::actions_toolbar::placement(cursor, gpui::size(gpui::px(1.0), gpui::px(1.0)), cx).and_then(|(_, display)| display)?;
        Some(sharex_ui::window_place::TargetScreen { display: Some(display), monitor: None })
    })
}

/// After an editor window opens: on macOS ShareX becomes the active app (`Window.Activate`), so the editor takes the
/// keyboard when it was opened from another process (`sharex -PhotoEditor`, #1523) or a hotkey over another app; a
/// window macOS orders in doesn't activate its app. The other systems activate the new window themselves.
pub(crate) fn bring_app_forward(cx: &mut App) {
    crate::sys::bring_app_forward(cx);
}

/// Runs `open`, which opens an editor for a task, then, once its window has opened, brings that window to the front and
/// ShareX forward ([`bring_app_forward`]). A capture started from the main window shows that window again as it ends,
/// and GPUI activates a window once the current update has returned: without this the main window came back over the
/// editor (#1543). Activating the editor's window, after it opened, queues it after the main window's.
pub(crate) fn open_in_front(cx: &mut App, open: impl FnOnce(&mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>>) {
    let opening = open(cx);
    sharex_ui::when_open(opening, cx, |opened, cx| {
        // A window that could not open was logged where it was opened.
        if let Ok(window) = opened {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
        bring_app_forward(cx);
    });
}

/// Runs `open` with [`target_screen`] once the current update returns: the Tools menu, the task list, the thumbnails
/// and their shortcuts run inside the main window's update, where its screen can't be read.
pub(crate) fn on_target_screen(cx: &mut App, open: impl FnOnce(Option<sharex_ui::window_place::TargetScreen>, &mut App) + 'static) {
    cx.defer(move |cx| {
        let screen = target_screen(cx);
        open(screen, cx);
    });
}

/// `TaskHelpers.OpenPhotoEditor(filePaths, image, taskSettings)`: the editor with the files (and the image, titled
/// "Screenshot" in the current language), run with `task` or the default task settings.
/// Deferred, as `Show` posts to the UI thread: the Tools menu and the task menu run inside the main window's update,
/// where its display can't be read.
pub fn open(files: Vec<PathBuf>, image: Option<image::RgbaImage>, task: Option<TaskSettings>, cx: &mut App) {
    cx.defer(move |cx| {
        let task = task.unwrap_or_else(|| AppState::get(cx).default_task_settings());
        let services = services(&task, cx);
        open_in_front(cx, |cx| sharex_photo_editor_ui::show(services, files, image.map(|i| (i, None)), cx));
    });
}

/// `TaskHelpers.OpenPhotoEditorTask`: the image in a window of its own; `done` gets the edited image when it closes,
/// or `None`, and the task then goes on with the image it had.
pub fn open_task(image: image::RgbaImage, task: &TaskSettings, done: impl FnOnce(Option<image::RgbaImage>, &mut App) + 'static, cx: &mut App) {
    let task = task.clone();
    cx.defer(move |cx| {
        let services = services(&task, cx);
        open_in_front(cx, |cx| sharex_photo_editor_ui::show_task(services, image, None, Box::new(done), cx));
    });
}
