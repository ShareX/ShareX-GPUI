//! The After capture window (`ShareX/Presentation/AfterCapture/AfterCaptureWindow.axaml`): shown before a capture's
//! task runs when the After capture task "Show After capture window" is on (`TaskHelpers.ShowAfterCaptureWindow`,
//! called from `UploadManager.RunImageTask`). It previews the image and asks what the capture should leave on the
//! clipboard (a goal), shows the tasks that goal needs, the destination when it uploads, the optional after capture
//! and after upload tasks, and the file name. Continue runs the task with those choices, the copy button runs it with
//! "Copy image to clipboard" only, and Cancel or the caption button drops the capture.
//!
//! The choices change this capture's task settings only: the task settings are the capture's own copy
//! (`TaskSettings.GetSafeTaskSettings`), so nothing is saved.
//!
//! Each capture opens its own window (`AfterCaptureWindowIntegration.Show`), centred on the screen under the pointer
//! (`DesktopServices.PlaceOnCursorScreen`), on top of other windows (`Topmost="True"`), activated, with the file name
//! selected.
//!
//! A left press on the preview shows the image in the image viewer (`ImageViewerWindowIntegration.ShowImage`).
//!
//! Recordings open the window in file-only mode (`show_file`), with the already-saved file path and no in-memory image.

use crate::tool_style::panel_card;
use sharex_core::files::{file_name_extension, file_stem};
use sharex_ui::fonts::TextFont as _;
use crate::image_preview::{image_preview, PreviewImage};
use crate::state::AppState;
use gpui::component::input::InputState;
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::destinations::{FILE_DESTINATIONS, IMAGE_DESTINATIONS};
use sharex_core::settings::TaskSettings;
use sharex_core::task_helpers::TaskMetadata;
use sharex_core::text::{after_capture_task_description, after_upload_task_description};
use sharex_core::{AfterCaptureTasks, AfterUploadTasks};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::IconButton;
use sharex_ui::flyout::FlyoutMenu;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, Theme};
use sharex_uploaders::{
    resolve_upload_route_for_task, DataKind, FileTypeRef, FileTypeRouteTable, PremadeFileType, RouteOutcome, RouteTarget, UploaderService,
    UploadersConfig,
};
use std::rc::Rc;
use std::sync::Arc;

/// Default window size (`1080 x 700`, `MinWidth="820" MinHeight="540"`) sized so every goal, destination, and task
/// option fits on one screen without scrolling (D180).
const WINDOW_SIZE: (f32, f32) = (1080.0, 700.0);
const MIN_SIZE: (f32, f32) = (820.0, 540.0);
/// Left column width sized for a horizontal goal bar and two-column option lists (D180).
const LEFT_WIDTH: f32 = 480.0;
const HEADER_PAD_X: f32 = 18.0;
const HEADER_PAD_Y: f32 = 10.0;
const BODY_MARGIN_TOP: f32 = 10.0;
const BODY_MARGIN_BOTTOM: f32 = 12.0;
const RIGHT_COLUMN_GAP: f32 = 8.0;
const OPTIONS_CARD_PADDING: f32 = 4.0;
const OPTIONS_CONTENT_MARGIN_Y: f32 = 6.0;
const SECTION_GAP: f32 = 8.0;
const GOAL_OPTION_MIN_HEIGHT: f32 = 26.0;
const TASK_OPTION_MIN_HEIGHT: f32 = 24.0;
const TASK_ROW_GAP: f32 = 1.0;
const COMBO_HEIGHT: f32 = 32.0;
const FILE_NAME_HEIGHT: f32 = 32.0;
const ACTION_BUTTON_HEIGHT: f32 = 34.0;
/// A 13px `TextBlock` line, which Avalonia rounds up from 17.3 to whole device pixels: 18 at 100%, 22 device pixels
/// at 125% and 26 at 150% (#1436).
fn line() -> f32 {
    sharex_ui::form::text_block_line_scaled(13.0)
}

/// What the capture should leave on the clipboard (`AfterCaptureGoal`). Each goal stands for the tasks needed to
/// reach it. `None` is not offered as a choice: the saved tasks copy nothing, so no goal is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    None,
    CopyImage,
    CopyFilePath,
    CopyUrl,
}

impl Goal {
    /// `AfterCaptureGoalOption`'s label and description.
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Goal::CopyImage => (tr(m::AfterCaptureWindow_GoalCopyImage), tr(m::AfterCaptureWindow_GoalCopyImageDescription)),
            Goal::CopyFilePath => (tr(m::AfterCaptureWindow_GoalCopyFilePath), tr(m::AfterCaptureWindow_GoalCopyFilePathDescription)),
            Goal::CopyUrl => (tr(m::AfterCaptureWindow_GoalCopyUrl), tr(m::AfterCaptureWindow_GoalCopyUrlDescription)),
            Goal::None => ("", ""),
        }
    }
}

/// A task a goal needs: an after capture or an after upload task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Capture(AfterCaptureTasks),
    Upload(AfterUploadTasks),
}

impl Step {
    /// `GetLocalizedDescription`.
    pub fn description(self) -> &'static str {
        match self {
            Step::Capture(t) => after_capture_task_description(t),
            Step::Upload(t) => after_upload_task_description(t),
        }
    }
}

/// Tasks owned by clipboard goals and excluded from `Also`; `CopyFileToClipboard` and `CopyFolderPathToClipboard`
/// are also excluded here so they do not clutter the After capture window (D180).
const GOAL_CAPTURE_TASKS: [AfterCaptureTasks; 5] = [
    AfterCaptureTasks::CopyImageToClipboard,
    AfterCaptureTasks::CopyFileToClipboard,
    AfterCaptureTasks::CopyFilePathToClipboard,
    AfterCaptureTasks::CopyFolderPathToClipboard,
    AfterCaptureTasks::UploadImageToHost,
];

fn is_goal_task(task: AfterCaptureTasks) -> bool {
    GOAL_CAPTURE_TASKS.contains(&task)
}

/// `GetAvailableGoals`: a recording has no image in memory, and upload may be turned off.
pub fn available_goals(has_image: bool, can_upload: bool) -> Vec<Goal> {
    let mut goals = Vec::new();
    if has_image {
        goals.push(Goal::CopyImage);
    }
    goals.push(Goal::CopyFilePath);
    if can_upload {
        goals.push(Goal::CopyUrl);
    }
    goals
}

/// `InferGoal`: the goal the saved tasks already express, in the order the tasks would overwrite each other when run.
pub fn infer_goal(capture: AfterCaptureTasks, available: &[Goal]) -> Goal {
    let goal = if capture.contains(AfterCaptureTasks::UploadImageToHost) {
        Goal::CopyUrl
    } else if capture.contains(AfterCaptureTasks::CopyFilePathToClipboard) {
        Goal::CopyFilePath
    } else if capture.contains(AfterCaptureTasks::CopyImageToClipboard) {
        Goal::CopyImage
    } else {
        Goal::None
    };
    if available.contains(&goal) { goal } else { Goal::None }
}

pub fn needs_saved_file(goal: Goal) -> bool {
    matches!(goal, Goal::CopyFilePath)
}

/// `GetRequiredTasks`: the steps a goal cannot work without, in the order they run. Recordings are already saved.
pub fn required_tasks(goal: Goal, file_already_saved: bool) -> Vec<Step> {
    let mut tasks = Vec::new();
    if needs_saved_file(goal) && !file_already_saved {
        tasks.push(Step::Capture(AfterCaptureTasks::SaveImageToFile));
    }
    match goal {
        Goal::CopyImage => tasks.push(Step::Capture(AfterCaptureTasks::CopyImageToClipboard)),
        Goal::CopyFilePath => tasks.push(Step::Capture(AfterCaptureTasks::CopyFilePathToClipboard)),
        Goal::CopyUrl => {
            tasks.push(Step::Capture(AfterCaptureTasks::UploadImageToHost));
            tasks.push(Step::Upload(AfterUploadTasks::CopyURLToClipboard));
        }
        Goal::None => {}
    }
    tasks
}

/// `IsExtraAvailable`: whether an optional task is offered for a goal.
pub fn is_extra_available(task: AfterCaptureTasks, goal: Goal, file_already_saved: bool) -> bool {
    if is_goal_task(task) {
        return false;
    }
    // These work on the image in memory; a recording is already a saved file.
    let image_only = [
        AfterCaptureTasks::SaveImageToFile,
        AfterCaptureTasks::SaveImageToFileWithDialog,
        AfterCaptureTasks::SaveThumbnailImageToFile,
        AfterCaptureTasks::BeautifyImage,
        AfterCaptureTasks::AddImageEffects,
        AfterCaptureTasks::AnnotateImage,
        AfterCaptureTasks::OpenInPhotoEditor,
        AfterCaptureTasks::PinToScreen,
        AfterCaptureTasks::SendImageToPrinter,
    ];
    if file_already_saved && image_only.contains(&task) {
        return false;
    }
    if task == AfterCaptureTasks::SaveImageToFile || task == AfterCaptureTasks::DeleteFile {
        // Required for these goals, so not optional; deleting the file would leave the clipboard pointing at nothing.
        return !needs_saved_file(goal);
    }
    if task == AfterCaptureTasks::ShowBeforeUploadWindow {
        return goal == Goal::CopyUrl;
    }
    true
}

/// `Resolve`: the tasks to run, what the goal needs plus the extras that are offered for it.
pub fn resolve(goal: Goal, capture_extras: AfterCaptureTasks, upload_extras: AfterUploadTasks, file_already_saved: bool) -> (AfterCaptureTasks, AfterUploadTasks) {
    let mut capture = AfterCaptureTasks::None;
    for (task, _) in AfterCaptureTasks::ALL {
        if capture_extras.contains(*task) && is_extra_available(*task, goal, file_already_saved) {
            capture |= *task;
        }
    }
    let mut upload = upload_extras;
    for step in required_tasks(goal, file_already_saved) {
        match step {
            Step::Capture(t) => capture |= t,
            Step::Upload(t) => upload |= t,
        }
    }
    (capture, upload)
}

/// `CreateAfterCaptureOptions`: every after capture task but the two that open a menu or this window, and the goal
/// tasks, which are chosen through the goal. Checked as the task settings have them.
pub fn capture_options(selected: AfterCaptureTasks) -> Vec<(AfterCaptureTasks, bool)> {
    AfterCaptureTasks::ALL
        .iter()
        .map(|(t, _)| *t)
        .filter(|t| *t != AfterCaptureTasks::ShowQuickTaskMenu && *t != AfterCaptureTasks::ShowAfterCaptureWindow && !is_goal_task(*t))
        .map(|t| (t, selected.contains(t)))
        .collect()
}

/// `CreateAfterUploadOptions`: every after upload task but "Copy URL to clipboard", which belongs to the Copy URL goal.
pub fn upload_options(selected: AfterUploadTasks) -> Vec<(AfterUploadTasks, bool)> {
    AfterUploadTasks::ALL
        .iter()
        .map(|(t, _)| *t)
        .filter(|t| *t != AfterUploadTasks::CopyURLToClipboard)
        .map(|t| (t, selected.contains(t)))
        .collect()
}

/// An entry of the destination list (`AfterCaptureDestinationOption`): a configured "My destinations" image instance,
/// an image destination, or a file destination that the image goes to through "File uploader".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationOption {
    pub label: String,
    /// `ImageDestination`: the image destination's name, or `FileUploader`. Empty for a file that is no image, which goes
    /// to `FileDestination`.
    pub image: String,
    /// `ImageFileDestination` for a file destination, or `FileDestination` when `image` is empty.
    pub file: Option<String>,
    /// A configured "My destinations" instance target; built-in host fields are unused then.
    pub instance: Option<RouteTarget>,
    /// Keeps an unlisted normal route (such as a built-in extension override or broken route) without overriding it.
    preserve_route: bool,
}

impl DestinationOption {
    /// `Select`: writes the destination to the task settings.
    pub fn select(&self, task: &mut TaskSettings) {
        if self.preserve_route || self.instance.is_some() {
            return;
        }
        match &self.file {
            Some(file) if self.image.is_empty() => task.file_destination = file.clone(),
            file => {
                task.image_destination = self.image.clone();
                if let Some(file) = file {
                    task.image_file_destination = file.clone();
                }
            }
        }
    }

    /// The destination it stands for as an explicit override for this upload: a "My destinations" instance, a built-in
    /// uploader, or the custom uploader the label names. A preserved normal route returns `None`.
    pub fn route_target(&self, task: &TaskSettings, config: &UploadersConfig) -> Option<RouteTarget> {
        if self.preserve_route {
            return None;
        }
        if let Some(target) = &self.instance {
            return Some(target.clone());
        }
        if let Some(file) = &self.file {
            if file == "CustomFileUploader" {
                let index = custom_index(config.custom_file_uploader_selected, task, config)?;
                let item = config.custom_uploaders_list.get(index)?;
                return Some(RouteTarget::CustomUploader {
                    name: item.display_name(),
                    index,
                    destination_type: item.destination_type,
                });
            }
            return UploaderService::from_identifier(file).map(RouteTarget::BuiltIn);
        }
        if self.image == "CustomImageUploader" {
            let index = custom_index(config.custom_image_uploader_selected, task, config)?;
            let item = config.custom_uploaders_list.get(index)?;
            return Some(RouteTarget::CustomUploader {
                name: item.display_name(),
                index,
                destination_type: item.destination_type,
            });
        }
        UploaderService::from_identifier(&self.image).map(RouteTarget::BuiltIn)
    }

    /// Whether an upload routed to `target` goes to it. An uploader filter names the custom uploader only by its kind.
    fn stands_for(&self, target: &RouteTarget, task: &TaskSettings, config: &UploadersConfig) -> bool {
        self.route_target(task, config).as_ref() == Some(target)
            || match (target, &self.file) {
                (RouteTarget::BuiltIn(UploaderService::Image(name)), None) => self.image == *name,
                (RouteTarget::BuiltIn(UploaderService::File(name)), Some(file)) => file == name,
                _ => false,
            }
    }

    fn is_selected(&self, task: &TaskSettings) -> bool {
        if self.preserve_route || self.instance.is_some() {
            return false;
        }
        match &self.file {
            None => task.image_destination == self.image,
            Some(file) if self.image.is_empty() => &task.file_destination == file,
            Some(file) => task.image_destination == "FileUploader" && &task.image_file_destination == file,
        }
    }
}

/// The custom uploader index for this task when valid.
fn custom_index(index: i32, task: &TaskSettings, config: &UploadersConfig) -> Option<usize> {
    let count = config.custom_uploaders_list.len() as i32;
    let index = if task.override_custom_uploader {
        let i = task.custom_uploader_index;
        if (0..count).contains(&i) { i } else { 0 }
    } else {
        index
    };
    usize::try_from(index).ok().filter(|i| *i < config.custom_uploaders_list.len())
}

/// `UploadersConfigValidator.Validate` for an image or file destination (`CheckConfig`): a custom uploader needs a
/// valid index (`CustomUploadersList.IsValidIndex(Custom*UploaderSelected)`), the rest what their service needs.
fn destination_valid(name: &str, config: &UploadersConfig) -> bool {
    let valid_index = |i: i32| usize::try_from(i).is_ok_and(|i| i < config.custom_uploaders_list.len());
    match name {
        "CustomImageUploader" => valid_index(config.custom_image_uploader_selected),
        "CustomFileUploader" => valid_index(config.custom_file_uploader_selected),
        _ => sharex_uploaders::instance_validate::validate_uploader_config(name, config).is_ok(),
    }
}

/// `GetCustomDestinationLabel`: "Custom \[name\]" with the task's custom uploader when it overrides it
/// (`BetweenOrDefault`), else the selected one, or the destination's own label when there is none.
fn custom_label(index: i32, task: &TaskSettings, config: &UploadersConfig, fallback: &str) -> String {
    match custom_index(index, task, config).and_then(|i| config.custom_uploaders_list.get(i)) {
        Some(item) => tr(m::AfterCaptureWindow_CustomUploader).replace("{0}", &item.display_name()),
        None => fallback.to_string(),
    }
}

/// Lists the "My destinations" instances that accept `file_name` and preselects the actual normal route (keeping an
/// unlisted or broken normal route as a non-overriding leading choice); falls back to built-in destinations when no
/// instance accepts it. A file that is no image, such as a video recording, offers no image destinations.
pub fn destination_options(
    task: &TaskSettings,
    config: &UploadersConfig,
    routes: &FileTypeRouteTable,
    kind: DataKind,
    file_name: &str,
) -> (Vec<DestinationOption>, Option<usize>) {
    let is_image = kind == DataKind::Image;
    let file_type = if is_image {
        FileTypeRef::Premade(PremadeFileType::Images)
    } else if let Some((custom, _)) = routes.match_custom_file_type(file_name) {
        FileTypeRef::Custom(custom.id.clone())
    } else {
        FileTypeRef::Premade(PremadeFileType::from_extension(&file_name_extension(file_name)))
    };
    let instances = routes.compatible_instances_for(&file_type);
    let normal_route = resolve_upload_route_for_task(
        config,
        &crate::upload::destinations(task),
        routes,
        &task.route_overrides,
        &task.upload().uploader_filters,
        None,
        kind,
        file_name,
    );
    if !instances.is_empty() {
        let routed = match &normal_route {
            RouteOutcome::Resolved(resolution) => resolution.instance_id.as_deref(),
            RouteOutcome::BrokenRoute { .. } => None,
        };
        let selected = instances.iter().position(|i| routed == Some(i.id.as_str()));
        let mut options: Vec<_> = instances
            .into_iter()
            .map(|instance| DestinationOption {
                label: instance.name.clone(),
                image: String::new(),
                file: None,
                instance: Some(RouteTarget::Instance {
                    id: instance.id.clone(),
                    name: instance.name.clone(),
                    uploader: instance.uploader.clone(),
                }),
                preserve_route: false,
            })
            .collect();
        if selected.is_none() {
            options.insert(
                0,
                DestinationOption {
                    label: normal_route.host_name(),
                    image: String::new(),
                    file: None,
                    instance: None,
                    preserve_route: true,
                },
            );
            return (options, Some(0));
        }
        return (options, selected);
    }
    let mut options = Vec::new();
    for name in IMAGE_DESTINATIONS.names() {
        if !is_image || name == "FileUploader" || !destination_valid(name, config) {
            continue;
        }
        let mut label = IMAGE_DESTINATIONS.describe(name).to_string();
        if name == "CustomImageUploader" {
            label = custom_label(config.custom_image_uploader_selected, task, config, &label);
        }
        options.push(DestinationOption { label, image: name.to_string(), file: None, instance: None, preserve_route: false });
    }
    for name in FILE_DESTINATIONS.names() {
        if !destination_valid(name, config) {
            continue;
        }
        let mut label = FILE_DESTINATIONS.describe(name).to_string();
        if name == "CustomFileUploader" {
            label = custom_label(config.custom_file_uploader_selected, task, config, &label);
        }
        options.push(DestinationOption {
            label,
            image: if is_image { "FileUploader".into() } else { String::new() },
            file: Some(name.to_string()),
            instance: None,
            preserve_route: false,
        });
    }
    // A file type route, a task override or an uploader filter beats the task's own destination.
    if !crate::before_upload_window::uses_default_destination(&normal_route) {
        if let RouteOutcome::Resolved(resolution) = &normal_route
            && let Some(index) = options.iter().position(|o| o.stands_for(&resolution.target, task, config))
        {
            return (options, Some(index));
        }
        options.insert(
            0,
            DestinationOption { label: normal_route.host_name(), image: String::new(), file: None, instance: None, preserve_route: true },
        );
        return (options, Some(0));
    }
    let selected = options.iter().position(|o| o.is_selected(task));
    (options, selected)
}

/// A file name for the routes of a capture that has none yet: they go by the extension its image format gives it.
fn capture_name(task: &TaskSettings) -> String {
    format!("capture.{}", crate::tasks::capture_extension(&task.image()))
}

/// The explicit destination override for this capture: only when the user chose a different destination than the one
/// initially selected, so unchanged selections leave configured file-type destination routes in charge.
fn picked_target(selected: Option<usize>, initial: Option<usize>, options: &[DestinationOption], task: &TaskSettings, config: &UploadersConfig) -> Option<RouteTarget> {
    let index = selected.filter(|i| Some(*i) != initial)?;
    options.get(index)?.route_target(task, config)
}

/// What the user picked in the window, for `OnContinueClick`.
pub struct Choices<'a> {
    pub goal: Goal,
    /// The after capture extras that are checked, also the hidden ones (`Resolve` drops what the goal doesn't offer).
    pub capture_checked: AfterCaptureTasks,
    pub upload_checked: AfterUploadTasks,
    pub destination: Option<&'a DestinationOption>,
    pub file_already_saved: bool,
}

/// `OnContinueClick`: this capture's tasks from the goal and the extras, and the destination when it uploads.
pub fn apply_continue(task: &mut TaskSettings, choices: &Choices) {
    // Copying the URL stays as saved unless the goal asks for it; it only runs after an upload.
    let mut upload_extras = AfterUploadTasks::None;
    if task.after_upload_job.contains(AfterUploadTasks::CopyURLToClipboard) {
        upload_extras |= AfterUploadTasks::CopyURLToClipboard;
    }
    upload_extras |= choices.upload_checked;
    let (capture, upload) = resolve(choices.goal, choices.capture_checked, upload_extras, choices.file_already_saved);
    task.after_capture_job = capture;
    task.after_upload_job = upload;
    if choices.goal == Goal::CopyUrl
        && let Some(destination) = choices.destination
    {
        destination.select(task);
    }
}

/// `OnCopyClick`: the capture is only copied to the clipboard as an image; the after upload tasks stay.
pub fn apply_copy(task: &mut TaskSettings) {
    task.after_capture_job = AfterCaptureTasks::CopyImageToClipboard;
}

/// The task's file name from the name typed in the window (`WorkerTask.CreateImageUploaderTask` with a custom file
/// name, then `DoAfterCaptureJobs`): `FileHelpers.AppendExtension(name, "bmp")` (trailing dots dropped), then
/// `Path.ChangeExtension` to the image's own extension. Nothing else is checked: a name with a folder or a character
/// the file system refuses is used as typed, and saving it fails or lands in that folder, as in the reference.
pub fn file_name_with_extension(name: &str, extension: &str) -> String {
    format!("{}.{}", name.trim_end_matches('.'), extension.trim_start_matches('.'))
}

/// `AfterCaptureWindowIntegration.Show`: opens the window for a captured image. `completed` runs once the user
/// continues or copies, with the capture's task settings as the window left them and the file name typed (empty
/// when the box was cleared); it doesn't run when the window is cancelled or closed, which drops the capture.
pub fn show(
    image: Arc<image::RgbaImage>,
    metadata: TaskMetadata,
    task: TaskSettings,
    completed: impl FnOnce(TaskSettings, String, Option<RouteTarget>, &mut App) + 'static,
    cx: &mut App,
) {
    let window_size = size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1));
    let (bounds, display_id) = cursor_screen_placement(window_size, cx).unwrap_or_else(|| (sharex_ui::window_place::centered(None, window_size, cx), None));
    let title = SharedString::from(tr(m::AfterCaptureWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    // `TaskHelpers.GetFileName(taskSettings, null, metadata)`: the name pattern, without an extension.
    let file_name = {
        let metadata = TaskMetadata { image_size: Some((image.width(), image.height())), ..metadata };
        let state = AppState::get_mut(cx);
        sharex_core::task_helpers::get_file_name(&mut state.config, &task, None, &metadata)
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `Topmost="True"`.
        crate::platform::set_topmost(window, true);
        cx.new(|cx| AfterCaptureWindow::new(Some(image), None, task, file_name, Box::new(move |res, cx| {
            if let Some((task, name, target)) = res {
                completed(task, name, target, cx);
            }
        }), window, cx))
    });
    sharex_ui::when_open(opened, cx, |opened, _| {
        if let Err(e) = opened {
            // The reference continues without the window when it can't open (`completed(new AfterCaptureWindowResult(false, null))`
            // drops the capture).
            log::error!("opening the After capture window failed: {e:#}");
        }
    });
}

/// `AfterCaptureWindowIntegration.Show` for an already-saved recording or file (`file_path` set, no in-memory image).
/// `completed` receives `Some((task, file_name, explicit_target))` when accepted, or `None` when cancelled/closed, so
/// callers such as `ScreenRecordManager` can always release their active recording lock.
pub fn show_file(
    file_path: std::path::PathBuf,
    task: TaskSettings,
    completed: impl FnOnce(Option<(TaskSettings, String, Option<RouteTarget>)>, &mut App) + 'static,
    cx: &mut App,
) {
    let loading = sharex_ui::large_stack::spawn_opt("after-capture-load", {
        let file = file_path.clone();
        move || sharex_imaging::load_image(&file).ok().map(Arc::new)
    });
    cx.spawn(async move |cx| {
        let preview = loading.await;
        cx.update(|cx| open_file(file_path, preview, task, completed, cx));
    })
    .detach();
}

fn open_file(
    file_path: std::path::PathBuf,
    preview_image: Option<Arc<image::RgbaImage>>,
    task: TaskSettings,
    completed: impl FnOnce(Option<(TaskSettings, String, Option<RouteTarget>)>, &mut App) + 'static,
    cx: &mut App,
) {
    let window_size = size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1));
    let (bounds, display_id) = cursor_screen_placement(window_size, cx).unwrap_or_else(|| (sharex_ui::window_place::centered(None, window_size, cx), None));
    let title = SharedString::from(tr(m::AfterCaptureWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let file_name = file_stem(&file_path);
    let completed = Rc::new(std::cell::RefCell::new(Some(Box::new(completed) as Completed)));
    let on_close = completed.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        crate::platform::set_topmost(window, true);
        let view = cx.new(|cx| {
            let cb = completed.borrow_mut().take().unwrap_or_else(|| Box::new(|_, _| {}));
            AfterCaptureWindow::new(preview_image, Some(file_path), task, file_name, cb, window, cx)
        });
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |v, cx| v.cancel_notify(cx));
            true
        });
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| {
        if let Err(e) = opened {
            log::error!("opening the After capture window for file failed: {e:#}");
            if let Some(cb) = on_close.borrow_mut().take() {
                cb(None, cx);
            }
        }
    });
}

/// `WindowStartupLocation="CenterScreen"` on the screen under the pointer (`PlaceOnCursorScreen`): centred in that
/// screen's work area, opened on that display so GPUI doesn't move it across monitors. On X11, where GPUI has one
/// display for every monitor, it is centred on the pointer's monitor as it opens.
fn cursor_screen_placement(window_size: gpui::Size<Pixels>, cx: &App) -> Option<(Bounds<Pixels>, Option<gpui::DisplayId>)> {
    if let Some(target) = sharex_ui::window_place::pointer_screen(cx) {
        return Some((sharex_ui::window_place::centered_on_screen(target, window_size, cx), target.display));
    }
    let screens = crate::actions_toolbar::screens();
    let cursor = sharex_capture::cursor_position()?;
    let screen = crate::actions_toolbar::screen_at(&screens, cursor)?;
    let (w, h) = ((f32::from(window_size.width) * screen.scale).round() as i32, (f32::from(window_size.height) * screen.scale).round() as i32);
    let work = screen.work;
    let origin = (work.x + (work.width - w).max(0) / 2, work.y + (work.height - h).max(0) / 2);
    // The display there, then the window centred on it where the reference centres it (its frame, the half pixel dropped).
    let (bounds, display_id) = crate::actions_toolbar::placement(origin, window_size, cx)?;
    Some((display_id.map_or(bounds, |id| sharex_ui::window_place::centered(Some(id), window_size, cx)), display_id))
}

type Completed = Box<dyn FnOnce(Option<(TaskSettings, String, Option<RouteTarget>)>, &mut App)>;

pub struct AfterCaptureWindow {
    task: TaskSettings,
    file_already_saved: bool,
    empty_preview_text: String,
    goals: Vec<Goal>,
    goal: Goal,
    capture_options: Vec<(AfterCaptureTasks, bool)>,
    upload_options: Vec<(AfterUploadTasks, bool)>,
    destinations: Vec<DestinationOption>,
    destination: Option<usize>,
    /// The destination initially selected when the window opened.
    initial_destination: Option<usize>,
    combo_open: bool,
    file_name: Entity<InputState>,
    preview: Option<PreviewImage>,
    completed: Option<Completed>,
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl AfterCaptureWindow {
    fn new(
        image: Option<Arc<image::RgbaImage>>,
        file_path: Option<std::path::PathBuf>,
        task: TaskSettings,
        file_name: String,
        completed: Completed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_already_saved = file_path.is_some();
        let has_in_memory_image = !file_already_saved && image.is_some();
        let state = AppState::get(cx);
        let routes = state.routes.snapshot();
        // A capture is not saved yet and has only its kind; a recording is a file, and a video is no image.
        let (kind, upload_name) = match &file_path {
            Some(path) => (crate::upload_jobs::find_data_type(path, &task), path.to_string_lossy().into_owned()),
            None => (DataKind::Image, capture_name(&task)),
        };
        let (destinations, destination) = destination_options(&task, &state.uploaders, &routes, kind, &upload_name);
        let can_upload = !crate::upload::uploads_disabled(cx) && !destinations.is_empty();
        let goals = available_goals(has_in_memory_image, can_upload);
        let goal = infer_goal(task.after_capture_job, &goals);
        let preview = image.map(PreviewImage::new);
        let empty_preview_text = file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| tr(m::AfterCaptureWindow_NoPreview).to_string());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(file_name));
        // `OnOpened`: `Activate()`, then the file name box takes the focus with its text selected.
        let s = input.clone();
        window.on_next_frame(move |window, cx| {
            window.activate_window();
            s.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
        });
        Self {
            file_already_saved,
            empty_preview_text,
            goals,
            goal,
            capture_options: capture_options(task.after_capture_job),
            upload_options: upload_options(task.after_upload_job),
            destinations,
            destination,
            initial_destination: destination,
            combo_open: false,
            file_name: input,
            preview,
            completed: Some(completed),
            menu: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            task,
        }
    }

    fn cancel_notify(&mut self, cx: &mut Context<Self>) {
        if let Some(completed) = self.completed.take() {
            cx.defer(move |cx| completed(None, cx));
        }
    }

    /// `AcceptAndClose`: the window closes, then the task runs with the file name typed.
    fn accept(&mut self, explicit_target: Option<RouteTarget>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(completed) = self.completed.take() else { return };
        let task = self.task.clone();
        let name = self.file_name.read(cx).value().to_string();
        window.remove_window();
        cx.defer(move |cx| completed(Some((task, name, explicit_target)), cx));
    }

    fn on_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut capture_checked = AfterCaptureTasks::None;
        for (t, _) in self.capture_options.iter().filter(|(_, on)| *on) {
            capture_checked |= *t;
        }
        let mut upload_checked = AfterUploadTasks::None;
        for (t, _) in self.upload_options.iter().filter(|(_, on)| *on) {
            upload_checked |= *t;
        }
        let explicit_target = if self.goal == Goal::CopyUrl {
            picked_target(self.destination, self.initial_destination, &self.destinations, &self.task, &AppState::get(cx).uploaders)
        } else {
            None
        };
        let destination = self.destination.and_then(|i| self.destinations.get(i)).cloned();
        let choices = Choices {
            goal: self.goal,
            capture_checked,
            upload_checked,
            destination: destination.as_ref(),
            file_already_saved: self.file_already_saved,
        };
        apply_continue(&mut self.task, &choices);
        self.accept(explicit_target, window, cx);
    }

    fn on_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_already_saved {
            return;
        }
        apply_copy(&mut self.task);
        self.accept(None, window, cx);
    }

    /// `Image.ContextMenu`: Copy preview image.
    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let menu = crate::image_preview::preview_menu("after-capture-preview-menu", tr(m::AfterCaptureWindow_CopyPreviewImage), cx.entity().downgrade(), |v| v.preview.as_ref(), |v| v.menu = None, cx);
        self.menu = Some((position, menu));
        cx.notify();
    }

    /// The header's lines (`StackPanel Spacing="2"`): the gap before the subtitle and the stack's height, and the
    /// header's height, all as Avalonia rounds them: the paddings to the nearest device pixel (halves to even), each line
    /// up to whole device pixels, the subtitle's origin from the unrounded sum and the stack's height up (#1436).
    fn header_layout(scale: f32) -> (f32, f32, f32) {
        let (line_gaps, lines_height) = sharex_ui::layout_round::stack(&[sharex_ui::form::text_block_line_scaled(19.0), line()], 2.0, scale);
        let height = 2.0 * sharex_ui::layout_round::round(HEADER_PAD_Y, scale) + lines_height.max(sharex_ui::layout_round::round_up(40.0, scale));
        (line_gaps[0], lines_height, height)
    }

    fn header(&self, p: &Palette) -> impl IntoElement {
        let scale = sharex_ui::border::scale();
        let title_line = sharex_ui::form::text_block_line_scaled(19.0);
        let (subtitle_gap, lines_height, _) = Self::header_layout(scale);
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(sharex_ui::layout_round::round(HEADER_PAD_X, scale)))
            .py(px(sharex_ui::layout_round::round(HEADER_PAD_Y, scale)))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                crate::tool_style::header_icon_tile(i::IMAGE, p),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .min_h(px(lines_height))
                    // Avalonia rounds each line up to whole pixels: 25.3 to 26 and 17.3 to 18 at 100%.
                    .child(div().text_size(px(19.0)).line_height(px(title_line)).text_color(hsla(p.accent_text)).child(tr(m::AfterCaptureWindow_Heading)))
                    .child(div().mt(px(subtitle_gap)).line_height(px(line())).child(tr(m::AfterCaptureWindow_Subtitle))),
            )
    }

    /// Compact single-line goal radio button; the description lives in its hover/screen-reader tooltip (D180).
    fn goal_option(&self, goal: Goal, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = self.goal == goal;
        let (label, description) = goal.text();
        let ring = sharex_ui::form::radio_glyph(checked, "goal", p);
        let text = sharex_ui::form::radio_text(sharex_ui::form::RadioContent::TextBlock, true, p);
        let id = ("after-capture-goal", goal as usize);
        let gap = sharex_ui::layout_round::round(6.0, sharex_ui::border::scale());
        sharex_ui::a11y::radio_button(div().id(id), label, checked)
            .group("goal")
            .min_h(px(GOAL_OPTION_MIN_HEIGHT))
            .flex()
            .items_center()
            .gap(px(gap))
            .text_color(hsla(text.rest))
            .cursor_pointer()
            .child(ring)
            .child(div().line_height(px(line())).child(label))
            .tip(description)
            .on_click(cx.listener(move |this, _, _, cx| {
                // `SelectGoal` and `UpdateGoalControls`.
                this.goal = goal;
                cx.notify();
            }))
            .map(|d| sharex_ui::focus::tab_stop(d, true, p))
    }

    fn section_title(text: &'static str, p: &Palette) -> gpui::Div {
        div().line_height(px(line())).text_color(hsla(p.accent_text)).child(text)
    }

    /// Compact checkbox row for `Required`, `Also`, and `After upload`, wrapping long translations cleanly.
    fn task_option(id: (&'static str, usize), label: &'static str, checked: bool, enabled: bool, p: &Palette, on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
        let gap = sharex_ui::layout_round::round(7.0, sharex_ui::border::scale());
        let label_el = div().min_w_0().child(sharex_ui::line_text::wrapping(label));
        sharex_ui::a11y::name(
            sharex_ui::form::check_box_with(id, label_el, checked, enabled, p, on_toggle),
            label,
        )
        .min_h(px(TASK_OPTION_MIN_HEIGHT))
        .max_w_full()
        .my(px(0.0))
        .mx(px(0.0))
        .gap(px(gap))
    }

    fn two_column_tasks(elements: Vec<gpui::Stateful<gpui::Div>>) -> gpui::Div {
        let (left_items, right_items) = split_two_columns(elements);
        let mut left = div().flex_1().min_w_0().flex().flex_col().gap(px(TASK_ROW_GAP));
        for el in left_items {
            left = left.child(el);
        }
        let mut right = div().flex_1().min_w_0().flex().flex_col().gap(px(TASK_ROW_GAP));
        for el in right_items {
            right = right.child(el);
        }
        div().w_full().flex().items_start().gap(px(8.0)).child(left).child(right)
    }

    fn destination_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = self.destinations.iter().map(|d| SharedString::from(d.label.clone())).collect();
        let select = Rc::new(sharex_ui::fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.combo_open = false;
            if index < this.destinations.len() {
                this.destination = Some(index);
            }
            cx.notify();
        }));
        let set_open = sharex_ui::fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.combo_open = open;
            cx.notify();
        });
        let nav = combo::state("after-capture-destination", window, cx);
        let keys = ComboKeys::new(self.combo_open, names.clone(), self.destination, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let text = self.destination.and_then(|i| names.get(i).cloned());
        let trigger = sharex_ui::fields::combo("after-capture-destination", text, "", true, p)
            .w_full()
            .h(px(COMBO_HEIGHT))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(|this, e, _, cx| {
                if sharex_ui::dismiss::just_closed("after-capture-destination", e) {
                    return;
                }
                this.combo_open = !this.combo_open;
                cx.notify();
            }));
        let trigger = sharex_ui::a11y::name(combo::keyboard(trigger, &nav, keys, p, window, cx), tr(m::AfterCaptureWindow_Destinations));
        let mut el = div().relative().w_full().flex().child(trigger);
        if self.combo_open {
            // The list is drawn inside the window, so it moves up to fit where Avalonia's popup would leave the window.
            let width = LEFT_WIDTH - 2.0 - 8.0 - 16.0;
            let list = sharex_ui::form::combo_list("after-capture-destination-list", names, self.destination.unwrap_or(usize::MAX), width, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    /// The left card: the goals, the tasks the goal needs, the destination, the extras and the after upload tasks.
    fn options_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut goals = div().w_full().flex().flex_wrap().items_center().gap_x(px(14.0)).gap_y(px(4.0));
        for goal in self.goals.clone() {
            goals = goals.child(self.goal_option(goal, p, cx));
        }
        let required = required_tasks(self.goal, self.file_already_saved);
        let scale = window.scale_factor();
        let uploads = self.goal == Goal::CopyUrl;
        let mut content = div()
            .mx(px(sharex_ui::layout_round::round(8.0, scale)))
            .my(px(sharex_ui::layout_round::round(OPTIONS_CONTENT_MARGIN_Y, scale)))
            .flex()
            .flex_col()
            .gap(px(SECTION_GAP))
            .child(section(
                "after-capture-goal-heading",
                vec![Self::section_title(tr(m::AfterCaptureWindow_GoalHeading), p).into_any_element(), goals.into_any_element()],
                2.0,
                window,
                cx,
            ));
        // `RequiredPanel`: shown while the goal needs a task; checked and disabled.
        if !required.is_empty() {
            let mut items = div().w_full().flex().flex_wrap().items_center().gap_x(px(12.0)).gap_y(px(2.0));
            for (index, step) in required.iter().enumerate() {
                items = items.child(Self::task_option(("after-capture-required", index), step.description(), true, false, p, |_, _, _| {}));
            }
            content = content.child(section(
                "after-capture-required",
                vec![Self::section_title(tr(m::AfterCaptureWindow_RequiredHeading), p).into_any_element(), items.into_any_element()],
                2.0,
                window,
                cx,
            ));
        }
        // `DestinationPanel`: for the Copy URL goal.
        if uploads {
            let combo = self.destination_combo(p, window, cx);
            content = content.child(section(
                "after-capture-destination-panel",
                vec![Self::section_title(tr(m::AfterCaptureWindow_Destinations), p).into_any_element(), combo],
                4.0,
                window,
                cx,
            ));
        }
        let mut also_items = Vec::new();
        for (index, (task, checked)) in self.capture_options.iter().copied().enumerate() {
            // `IsVisible="{Binding IsAvailable}"`: a hidden extra keeps its check.
            if !is_extra_available(task, self.goal, self.file_already_saved) {
                continue;
            }
            let entity = cx.entity().downgrade();
            also_items.push(Self::task_option(("after-capture-task", index), after_capture_task_description(task), checked, true, p, move |on, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.capture_options[index].1 = on;
                    cx.notify();
                });
            }));
        }
        content = content.child(section(
            "after-capture-also",
            vec![Self::section_title(tr(m::AfterCaptureWindow_AlsoHeading), p).into_any_element(), Self::two_column_tasks(also_items).into_any_element()],
            2.0,
            window,
            cx,
        ));
        // `AfterUploadPanel`: for the Copy URL goal.
        if uploads {
            let mut upload_items = Vec::new();
            for (index, (task, checked)) in self.upload_options.iter().copied().enumerate() {
                let entity = cx.entity().downgrade();
                upload_items.push(Self::task_option(("after-capture-upload-task", index), after_upload_task_description(task), checked, true, p, move |on, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.upload_options[index].1 = on;
                        cx.notify();
                    });
                }));
            }
            content = content.child(section(
                "after-capture-after-upload",
                vec![Self::section_title(tr(m::AfterCaptureWindow_AfterUpload), p).into_any_element(), Self::two_column_tasks(upload_items).into_any_element()],
                2.0,
                window,
                cx,
            ));
        }
        // `ScrollViewer VerticalScrollBarVisibility="Auto" HorizontalScrollBarVisibility="Disabled"`: stays as a
        // fallback when the window is resized smaller or a translation wraps more lines.
        let scroller = sharex_ui::focus::scroll_viewer(div(), &self.scroll).id("after-capture-options").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(content).vertical_scroll_bar(&self.scroll, cx);
        panel_card(p)
            .flex_1()
            .min_h_0()
            .p(px(OPTIONS_CARD_PADDING))
            .child(div().size_full().relative().child(scroller))
    }

    fn file_name_box(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let focus = gpui::Focusable::focus_handle(&self.file_name, cx);
        let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::form::frame_input(&self.file_name), tr(m::AfterCaptureWindow_FileName)), &self.file_name);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().line_height(px(line())).child(tr(m::AfterCaptureWindow_FileName)))
            // `MinHeight="32" Padding="8,5"`.
            .child(div().flex_1().min_w_0().child(sharex_ui::form::text_box_frame_for(&focus, true, p).h(px(FILE_NAME_HEIGHT)).font_weight(FontWeight::NORMAL).child(input)))
    }

    fn buttons(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let copy_enabled = !self.file_already_saved;
        let copy = IconButton::new("after-capture-copy", i::COPY)
            .size(32.0)
            .icon_size(15.0)
            .disabled(!copy_enabled)
            .tooltip(tr(m::AfterCaptureWindow_CopyImage))
            .on_click(move |_, window, cx| {
                let _ = entity.update(cx, |this, cx| this.on_copy(window, cx));
            });
        let compact = |b: gpui::Stateful<gpui::Div>| b.min_w(px(96.0)).min_h(px(ACTION_BUTTON_HEIGHT)).px(px(14.0)).py(px(4.0));
        let mut row = div().flex_none().flex().items_center().gap(px(7.0)).child(copy).child(div().flex_1());
        for action in FOOTER_ACTIONS {
            row = match action {
                FooterAction::Cancel => row.child(
                    sharex_ui::a11y::name(compact(sharex_ui::dialog::button("after-capture-cancel", p)), tr(m::AfterCaptureWindow_Cancel))
                        .child(tr(m::AfterCaptureWindow_Cancel))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_notify(cx);
                            window.remove_window();
                        }))
                        .map(|d| sharex_ui::focus::tab_stop(d, true, p)),
                ),
                FooterAction::Continue => row.child(
                    sharex_ui::a11y::name(compact(sharex_ui::dialog::primary_button("after-capture-continue", p)), tr(m::AfterCaptureWindow_Continue))
                        .child(tr(m::AfterCaptureWindow_Continue))
                        .on_click(cx.listener(|this, _, window, cx| this.on_continue(window, cx)))
                        .map(|d| sharex_ui::focus::tab_stop(d, true, p)),
                ),
            };
        }
        row
    }

    fn preview_panel(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(preview) = &self.preview else {
            return panel_card(p)
                .id("after-capture-preview")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .relative()
                .overflow_hidden()
                .child(sharex_ui::fields::empty_state(
                    i::FILE_VIDEO,
                    36.0,
                    p.text_secondary,
                    self.empty_preview_text.clone(),
                    p,
                ));
        };
        let entity = cx.entity().downgrade();
        panel_card(p)
            .id("after-capture-preview")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .child(image_preview("after-capture-image", preview, p).on_menu(move |position, _, cx| {
                let _ = entity.update(cx, |this, cx| this.open_menu(position, cx));
            }))
    }
}

/// Right-aligned footer button order under the image preview: Cancel to the left of Continue at bottom right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FooterAction {
    Cancel,
    Continue,
}

const FOOTER_ACTIONS: [FooterAction; 2] = [FooterAction::Cancel, FooterAction::Continue];

/// A section's `StackPanel` (a title over its items, `Spacing` 2 or 4) as Avalonia lays it out in the outer one: each
/// child's origin from the unrounded sum of the sizes and the spacing (halves to even) and the panel's height rounded up
/// as a whole, so at 125% a section with 2px between its lines is a device pixel taller than a flex gap of 2.5 makes it
/// and the next section starts a pixel lower (#1436). Each child is measured ([`sharex_ui::layout_round::Measured`]): a
/// caption can wrap and the item lists change with the goal.
fn section(key: &'static str, children: Vec<gpui::AnyElement>, spacing: f32, window: &mut Window, cx: &mut App) -> gpui::Div {
    let scale = window.scale_factor();
    let measured = window.use_keyed_state(key, cx, |_, _| sharex_ui::layout_round::Measured::default()).read(cx).clone();
    let count = children.len();
    let gaps = measured.gaps(count, spacing, scale);
    let sizes: Option<Vec<f32>> = (0..count).map(|i| measured.size(i)).collect();
    // The last device pixel of the rounded-up height, if the sizes and the gaps leave one.
    let trailing = sizes.map_or(0.0, |sizes| {
        let (gaps, extent) = sharex_ui::layout_round::stack(&sizes, spacing, scale);
        (extent - sizes.iter().sum::<f32>() - gaps.iter().sum::<f32>()).max(0.0)
    });
    div().flex().flex_col().pb(px(trailing)).children(children.into_iter().enumerate().map(|(i, child)| {
        div().relative().flex().flex_col().when(i > 0, |d| d.mt(px(gaps[i - 1]))).child(child).child(measured.probe(i, false))
    }))
}

/// Splits options evenly across two vertical columns, keeping left-side priority items together first.
fn split_two_columns<T>(items: Vec<T>) -> (Vec<T>, Vec<T>) {
    let mid = items.len().div_ceil(2);
    let mut left = items;
    let right = left.split_off(mid);
    (left, right)
}

/// Estimates the tallest options-card content height (`Goal::CopyUrl` with Destinations, Also, and After upload).
#[cfg(test)]
fn estimated_worst_case_content_height(also_count: usize, upload_count: usize, line_height: f32) -> f32 {
    let goal_section = line_height + 2.0 + GOAL_OPTION_MIN_HEIGHT;
    let required_section = line_height + 2.0 + TASK_OPTION_MIN_HEIGHT;
    let destination_section = line_height + 4.0 + COMBO_HEIGHT;
    let also_rows = also_count.div_ceil(2);
    let also_section = line_height
        + 2.0
        + also_rows as f32 * TASK_OPTION_MIN_HEIGHT
        + also_rows.saturating_sub(1) as f32 * TASK_ROW_GAP;
    let upload_rows = upload_count.div_ceil(2);
    let upload_section = line_height
        + 2.0
        + upload_rows as f32 * TASK_OPTION_MIN_HEIGHT
        + upload_rows.saturating_sub(1) as f32 * TASK_ROW_GAP;
    goal_section + required_section + destination_section + also_section + upload_section + 4.0 * SECTION_GAP
}

/// Estimates the visible content height inside the options scroll viewer at `window_height` and `scale`.
/// The options card takes the full body height now that the file name input and footer buttons sit below the preview.
#[cfg(test)]
fn estimated_options_viewport_height(window_height: f32, header_height: f32, scale: f32) -> f32 {
    let (body_top, body_bottom) = body_margins(header_height, scale);
    let body_height = window_height - header_height - body_top - body_bottom;
    let border = 2.0 * sharex_ui::layout_round::round(1.0, scale);
    let content_margin = 2.0 * sharex_ui::layout_round::round(OPTIONS_CONTENT_MARGIN_Y, scale);
    body_height - border - 2.0 * OPTIONS_CARD_PADDING - content_margin
}

/// Estimates the height left for the image preview above the file name input and footer buttons.
#[cfg(test)]
fn estimated_preview_height(window_height: f32, header_height: f32, scale: f32) -> f32 {
    let (body_top, body_bottom) = body_margins(header_height, scale);
    let body_height = window_height - header_height - body_top - body_bottom;
    let below_preview = RIGHT_COLUMN_GAP + FILE_NAME_HEIGHT + RIGHT_COLUMN_GAP + ACTION_BUTTON_HEIGHT;
    body_height - below_preview
}

/// The body's top and bottom margins under a header `header` high (`18,10,18,12`): `ArrangeCore` rounds the
/// body's origin (`header + top`, halves to even), and its height is what is left after both margins, each rounded
/// on its own (#1436).
fn body_margins(header: f32, scale: f32) -> (f32, f32) {
    use sharex_ui::layout_round::{margin_at, round};
    let top = margin_at(header, BODY_MARGIN_TOP, scale);
    (top, round(BODY_MARGIN_TOP, scale) + round(BODY_MARGIN_BOTTOM, scale) - top)
}

impl Render for AfterCaptureWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let menu = self.menu.clone();
        let scale = window.scale_factor();
        let (body_top, body_bottom) = body_margins(Self::header_layout(scale).2, scale);
        // Something in the window holds GPUI's focus, so Escape and Tab reach it once the window is activated.
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("after-capture")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // Continue's `IsDefault`: Enter continues, unless a focused button, check box or open list took it.
            // Cancel's `IsCancel`: Escape closes the window, which drops the capture.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.modifiers.modified() {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "enter" => this.on_continue(window, cx),
                    "escape" => {
                        if this.menu.take().is_some() {
                            cx.notify();
                        } else if this.combo_open {
                            this.combo_open = false;
                            cx.notify();
                        } else {
                            this.cancel_notify(cx);
                            window.remove_window();
                        }
                    }
                    _ => {}
                }
            }))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            // The window's `TextBlock`s: SemiBold in the secondary text color.
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(self.header(&p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pt(px(body_top))
                    .px(px(sharex_ui::layout_round::round(HEADER_PAD_X, scale)))
                    .pb(px(body_bottom))
                    .flex()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w(px(LEFT_WIDTH))
                            .flex_none()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(self.options_card(&p, window, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(RIGHT_COLUMN_GAP))
                            .child(self.preview_panel(&p, cx))
                            .child(self.file_name_box(&p, cx))
                            .child(self.buttons(&p, cx)),
                    ),
            )
            // A `ContextMenu`: a press outside it closes it and goes on to what is under it.
            .when_some(menu, |d, (position, menu)| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_GOALS: [Goal; 3] = [Goal::CopyImage, Goal::CopyFilePath, Goal::CopyUrl];

    fn flags(list: &[AfterCaptureTasks]) -> AfterCaptureTasks {
        list.iter().fold(AfterCaptureTasks::None, |a, b| a | *b)
    }

    #[test]
    fn the_body_starts_where_avalonia_rounds_its_origin() {
        let device = |(top, bottom): (f32, f32), scale: f32| ((top * scale).round(), (bottom * scale).round());
        // Under an 81 device pixel header at 125%: 81 + 12.5 -> 94 (halves to even, delta 13), and round(10) +
        // round(12) = 12 + 15 = 27 -> 14 bottom.
        assert_eq!(device(body_margins(81.0 / 1.25, 1.25), 1.25), (13.0, 14.0));
        assert_eq!(device(body_margins(66.0, 1.0), 1.0), (10.0, 12.0));
        assert_eq!(device(body_margins(108.0 / 1.5, 1.5), 1.5), (15.0, 18.0));
    }

    #[test]
    fn goals_depend_on_the_image_and_upload() {
        assert_eq!(available_goals(true, true), ALL_GOALS.to_vec());
        assert_eq!(available_goals(true, false), vec![Goal::CopyImage, Goal::CopyFilePath]);
        assert_eq!(available_goals(false, true), vec![Goal::CopyFilePath, Goal::CopyUrl]);
    }

    #[test]
    fn the_goal_is_inferred_in_the_order_the_tasks_overwrite_the_clipboard() {
        use AfterCaptureTasks as T;
        // ShareX's default: copy image, save, upload: the URL is copied last.
        assert_eq!(infer_goal(flags(&[T::CopyImageToClipboard, T::SaveImageToFile, T::UploadImageToHost]), &ALL_GOALS), Goal::CopyUrl);
        assert_eq!(infer_goal(flags(&[T::CopyImageToClipboard, T::CopyFilePathToClipboard]), &ALL_GOALS), Goal::CopyFilePath);
        assert_eq!(infer_goal(flags(&[T::CopyImageToClipboard]), &ALL_GOALS), Goal::CopyImage);
        assert_eq!(infer_goal(flags(&[T::SaveImageToFile]), &ALL_GOALS), Goal::None);
        // Upload turned off: the upload goal isn't offered, so nothing is selected.
        assert_eq!(infer_goal(flags(&[T::UploadImageToHost]), &available_goals(true, false)), Goal::None);
    }

    #[test]
    fn required_tasks_per_goal() {
        use AfterCaptureTasks as T;
        assert_eq!(required_tasks(Goal::CopyImage, false), vec![Step::Capture(T::CopyImageToClipboard)]);
        assert_eq!(required_tasks(Goal::CopyFilePath, false), vec![Step::Capture(T::SaveImageToFile), Step::Capture(T::CopyFilePathToClipboard)]);
        assert_eq!(required_tasks(Goal::CopyFilePath, true), vec![Step::Capture(T::CopyFilePathToClipboard)]);
        assert_eq!(required_tasks(Goal::CopyUrl, false), vec![Step::Capture(T::UploadImageToHost), Step::Upload(AfterUploadTasks::CopyURLToClipboard)]);
        assert!(required_tasks(Goal::None, false).is_empty());
        assert_eq!(Step::Capture(T::SaveImageToFile).description(), "Save image to file");
    }

    #[test]
    fn extras_offered_per_goal() {
        use AfterCaptureTasks as T;
        for goal in ALL_GOALS {
            for t in GOAL_CAPTURE_TASKS {
                assert!(!is_extra_available(t, goal, false));
            }
        }
        // Save and delete are required, or pointless, when the clipboard gets the file path.
        assert!(is_extra_available(T::SaveImageToFile, Goal::CopyImage, false));
        assert!(!is_extra_available(T::SaveImageToFile, Goal::CopyFilePath, false));
        assert!(is_extra_available(T::DeleteFile, Goal::CopyUrl, false));
        assert!(!is_extra_available(T::DeleteFile, Goal::CopyFilePath, false));
        assert!(is_extra_available(T::ShowBeforeUploadWindow, Goal::CopyUrl, false));
        assert!(!is_extra_available(T::ShowBeforeUploadWindow, Goal::CopyImage, false));
        // A recording: the image tasks aren't offered.
        assert!(!is_extra_available(T::AnnotateImage, Goal::CopyFilePath, true));
        assert!(is_extra_available(T::AnnotateImage, Goal::CopyFilePath, false));
        assert!(is_extra_available(T::ShowInExplorer, Goal::None, true));
    }

    #[test]
    fn the_option_lists_leave_out_the_goal_tasks() {
        use AfterCaptureTasks as T;
        let options = capture_options(flags(&[T::SaveImageToFile, T::CopyImageToClipboard]));
        let tasks: Vec<_> = options.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            tasks,
            vec![
                T::BeautifyImage,
                T::AddImageEffects,
                T::AnnotateImage,
                T::OpenInPhotoEditor,
                T::PinToScreen,
                T::SendImageToPrinter,
                T::SaveImageToFile,
                T::SaveImageToFileWithDialog,
                T::SaveThumbnailImageToFile,
                T::PerformActions,
                T::ShowInExplorer,
                T::AnalyzeImage,
                T::ScanQRCode,
                T::DoOCR,
                T::ShowBeforeUploadWindow,
                T::DeleteFile,
            ]
        );
        assert!(options.iter().all(|(t, on)| *on == (*t == T::SaveImageToFile)));
        let uploads: Vec<_> = upload_options(AfterUploadTasks::OpenURL).into_iter().collect();
        assert_eq!(
            uploads,
            vec![
                (AfterUploadTasks::ShowAfterUploadWindow, false),
                (AfterUploadTasks::UseURLShortener, false),
                (AfterUploadTasks::ShareURL, false),
                (AfterUploadTasks::OpenURL, true),
                (AfterUploadTasks::ShowQRCode, false),
            ]
        );
    }

    #[test]
    fn continue_resolves_the_goal_and_the_extras() {
        use AfterCaptureTasks as T;
        let mut task = TaskSettings {
            after_capture_job: flags(&[T::CopyImageToClipboard, T::SaveImageToFile, T::UploadImageToHost, T::ShowAfterCaptureWindow]),
            after_upload_job: AfterUploadTasks::CopyURLToClipboard,
            ..Default::default()
        };
        // Copy file path, with Delete file still checked from before: it is hidden for this goal, so it is dropped.
        let choices = Choices {
            goal: Goal::CopyFilePath,
            capture_checked: flags(&[T::ShowInExplorer, T::DeleteFile]),
            upload_checked: AfterUploadTasks::OpenURL,
            destination: None,
            file_already_saved: false,
        };
        apply_continue(&mut task, &choices);
        assert_eq!(task.after_capture_job, flags(&[T::SaveImageToFile, T::CopyFilePathToClipboard, T::ShowInExplorer]));
        // The saved "Copy URL" stays, with the after upload extras.
        assert_eq!(task.after_upload_job, AfterUploadTasks::CopyURLToClipboard | AfterUploadTasks::OpenURL);
        // The window is never shown again for this capture.
        assert!(!task.after_capture_job.contains(T::ShowAfterCaptureWindow));
    }

    #[test]
    fn continue_with_copy_url_uploads_to_the_chosen_destination() {
        use AfterCaptureTasks as T;
        let mut task = TaskSettings { after_upload_job: AfterUploadTasks::None, ..Default::default() };
        let file = DestinationOption { label: "FTP".into(), image: "FileUploader".into(), file: Some("FTP".into()), instance: None, preserve_route: false };
        let choices = Choices { goal: Goal::CopyUrl, capture_checked: T::DeleteFile, upload_checked: AfterUploadTasks::None, destination: Some(&file), file_already_saved: false };
        apply_continue(&mut task, &choices);
        assert_eq!(task.after_capture_job, flags(&[T::UploadImageToHost, T::DeleteFile]));
        assert_eq!(task.after_upload_job, AfterUploadTasks::CopyURLToClipboard);
        assert_eq!((task.image_destination.as_str(), task.image_file_destination.as_str()), ("FileUploader", "FTP"));
        // Another goal leaves the destination alone.
        let mut task = TaskSettings::default();
        let before = task.image_destination.clone();
        let choices = Choices { goal: Goal::CopyImage, capture_checked: T::None, upload_checked: AfterUploadTasks::None, destination: Some(&file), file_already_saved: false };
        apply_continue(&mut task, &choices);
        assert_eq!(task.image_destination, before);
        assert_eq!(task.after_capture_job, T::CopyImageToClipboard);
    }

    #[test]
    fn copy_keeps_only_copy_image() {
        let mut task = TaskSettings { after_upload_job: AfterUploadTasks::OpenURL, ..Default::default() };
        apply_copy(&mut task);
        assert_eq!(task.after_capture_job, AfterCaptureTasks::CopyImageToClipboard);
        assert_eq!(task.after_upload_job, AfterUploadTasks::OpenURL);
    }

    #[test]
    fn the_typed_name_gets_the_image_extension() {
        assert_eq!(file_name_with_extension("shot", "png"), "shot.png");
        // `AppendExtension` drops trailing dots; `ChangeExtension` replaces only the appended one.
        assert_eq!(file_name_with_extension("shot...", "jpg"), "shot.jpg");
        assert_eq!(file_name_with_extension("my.shot", ".png"), "my.shot.png");
        assert_eq!(file_name_with_extension("shot.png", "jpg"), "shot.png.jpg");
    }

    #[test]
    fn destinations_list_what_is_set_up() {
        let mut config = UploadersConfig::default();
        let routes = FileTypeRouteTable::default();
        let mut task = TaskSettings { image_destination: "Imgur".into(), ..Default::default() };
        let (options, selected) = destination_options(&task, &config, &routes, DataKind::Image, "capture.png");
        // Imgur works anonymously; File uploader itself is never listed, a custom uploader only with one set up.
        assert_eq!(options.first().map(|o| o.image.as_str()), Some("Imgur"));
        assert_eq!(selected, Some(0));
        assert!(options.iter().all(|o| o.image != "CustomImageUploader" && o.file.as_deref() != Some("CustomFileUploader")));
        assert!(!options.iter().any(|o| o.file.is_none() && o.image == "FileUploader"));
        let files: Vec<_> = options.iter().filter_map(|o| o.file.as_deref()).collect();
        // Dropbox needs an authorized account, so it isn't listed.
        assert!(!files.contains(&"Dropbox"));

        config.custom_uploaders_list.push(sharex_uploaders::custom::CustomUploaderItem { name: "Local".into(), ..Default::default() });
        task.image_destination = "FileUploader".into();
        task.image_file_destination = "CustomFileUploader".into();
        let (options, selected) = destination_options(&task, &config, &routes, DataKind::Image, "capture.png");
        let custom_image = options.iter().find(|o| o.image == "CustomImageUploader").unwrap();
        assert_eq!(custom_image.label, "Custom [Local]");
        let custom_file = options.iter().position(|o| o.file.as_deref() == Some("CustomFileUploader")).unwrap();
        assert_eq!(selected, Some(custom_file));
        assert_eq!(options[custom_file].label, "Custom [Local]");
    }

    #[test]
    fn destinations_list_compatible_my_destinations_and_override_only_when_changed() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        for (id, name, uploader, accepts) in [
            ("s3", "My S3", "AmazonS3", vec![PremadeFileType::Images]),
            ("fish", "img.fish", "ImgFish", vec![PremadeFileType::Images]),
            ("docs", "Docs Only", "FTP", vec![PremadeFileType::Documents]),
        ] {
            table.instances.push(sharex_uploaders::DestinationInstance {
                id: id.into(),
                name: name.into(),
                uploader: uploader.into(),
                settings: Default::default(),
                accepts,
                secret_ref: None,
            });
        }
        table
            .set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), "s3")
            .unwrap();
        let mut task = TaskSettings::default();
        let (options, selected) = destination_options(&task, &config, &table, DataKind::Image, "capture.png");
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["My S3", "img.fish"]);
        assert_eq!(selected, Some(0));

        // Unchanged selection returns None so configured routes are preserved.
        assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
        // Changing to another instance produces an explicit RouteTarget::Instance override.
        options[1].select(&mut task);
        assert!(task.route_overrides.is_empty());
        assert_eq!(
            picked_target(Some(1), selected, &options, &task, &config),
            Some(RouteTarget::Instance {
                id: "fish".into(),
                name: "img.fish".into(),
                uploader: "ImgFish".into(),
            })
        );
    }

    #[test]
    fn a_route_beats_the_tasks_destination_without_my_destinations() {
        let config = UploadersConfig::default();
        let task = TaskSettings { image_destination: "Imgur".into(), file_destination: "Imgur".into(), ..Default::default() };
        let route = |extension: &str, target: &str| FileTypeRouteTable {
            file_type_overrides: vec![sharex_uploaders::FileTypeRoute { extension: extension.into(), target: target.into() }],
            ..Default::default()
        };
        // A route to a listed destination selects it, for a capture and for a recording, and leaving it keeps the route.
        for (kind, name, extension) in [(DataKind::Image, "capture.png", "png"), (DataKind::File, "/videos/clip.mp4", "mp4")] {
            let (options, selected) = destination_options(&task, &config, &route(extension, "Uguu"), kind, name);
            assert_eq!(selected.and_then(|i| options[i].file.as_deref()), Some("Uguu"));
            assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
        }
        // A route to a destination that isn't set up, and so isn't listed, or that is gone: named first and kept.
        for target in ["Dropbox", "instance:missing"] {
            let (options, selected) = destination_options(&task, &config, &route("png", target), DataKind::Image, "capture.png");
            assert_eq!(selected, Some(0));
            assert!(options[0].preserve_route);
        }
        // A route for another file type leaves the task's own destination.
        let (options, selected) = destination_options(&task, &config, &route("jpg", "Uguu"), DataKind::Image, "capture.png");
        assert_eq!(selected.map(|i| options[i].image.as_str()), Some("Imgur"));
    }

    #[test]
    fn the_route_of_a_capture_follows_its_image_format() {
        let config = UploadersConfig::default();
        let table = FileTypeRouteTable {
            file_type_overrides: vec![sharex_uploaders::FileTypeRoute { extension: "jpg".into(), target: "Uguu".into() }],
            ..Default::default()
        };
        let mut task = TaskSettings { image_destination: "Imgur".into(), ..Default::default() };
        assert_eq!(capture_name(&task), "capture.png");
        task.image_settings = Some(sharex_core::settings::TaskSettingsImage { image_format: sharex_core::ImageFormat::JPEG, ..Default::default() });
        let (options, selected) = destination_options(&task, &config, &table, DataKind::Image, &capture_name(&task));
        assert_eq!(selected.and_then(|i| options[i].file.as_deref()), Some("Uguu"));
    }

    #[test]
    fn preserves_unlisted_builtin_and_broken_routes() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        table.instances.push(sharex_uploaders::DestinationInstance {
            id: "s3".into(),
            name: "My S3".into(),
            uploader: "AmazonS3".into(),
            settings: Default::default(),
            accepts: vec![PremadeFileType::Images],
            secret_ref: None,
        });
        for (target, broken) in [("Imgur", false), ("instance:missing", true)] {
            table.file_type_overrides = vec![sharex_uploaders::FileTypeRoute {
                extension: "png".into(),
                target: target.into(),
            }];
            let task = TaskSettings::default();
            let defaults = crate::upload::destinations(&task);
            let normal = resolve_upload_route_for_task(
                &config,
                &defaults,
                &table,
                &task.route_overrides,
                &task.upload().uploader_filters,
                None,
                DataKind::Image,
                "capture.png",
            );
            assert_eq!(matches!(&normal, RouteOutcome::BrokenRoute { .. }), broken);

            let (options, selected) = destination_options(&task, &config, &table, DataKind::Image, "capture.png");
            assert_eq!(selected, Some(0));
            assert!(options[0].preserve_route);
            assert_eq!(options[0].label, normal.host_name());
            assert_eq!(picked_target(selected, selected, &options, &task, &config), None);
            assert_eq!(options[0].route_target(&task, &config), None);
            assert_eq!(
                picked_target(Some(1), selected, &options, &task, &config),
                Some(RouteTarget::Instance {
                    id: "s3".into(),
                    name: "My S3".into(),
                    uploader: "AmazonS3".into(),
                })
            );
        }
    }

    #[test]
    fn a_video_recording_offers_only_destinations_that_take_it() {
        let config = UploadersConfig::default();
        let mut table = FileTypeRouteTable::default();
        let mut task = TaskSettings { image_destination: "Imgur".into(), file_destination: "Uguu".into(), ..Default::default() };

        // With nothing in My destinations: the file destinations, with the one for files selected.
        let (options, selected) = destination_options(&task, &config, &table, DataKind::File, "/videos/clip.mp4");
        assert!(options.iter().all(|o| o.file.is_some()), "an image destination takes no video");
        assert_eq!(selected.and_then(|i| options[i].file.as_deref()), Some("Uguu"));
        let other = options.iter().position(|o| o.file.as_deref() != Some("Uguu")).unwrap();
        options[other].select(&mut task);
        assert_eq!(Some(&task.file_destination), options[other].file.as_ref());
        assert_eq!(task.image_destination, "Imgur", "the destination of images stays");
        assert!(matches!(picked_target(Some(other), selected, &options, &task, &config), Some(RouteTarget::BuiltIn(UploaderService::File(_)))));

        // An instance for images only is not offered for a video, one for videos is.
        for (id, uploader, accepts) in [("pictures", "ImgFish", PremadeFileType::Images), ("videos", "AmazonS3", PremadeFileType::Videos)] {
            table.instances.push(sharex_uploaders::DestinationInstance {
                id: id.into(),
                name: id.into(),
                uploader: uploader.into(),
                settings: Default::default(),
                accepts: vec![accepts],
                secret_ref: None,
            });
        }
        table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Videos), "videos").unwrap();
        let (options, selected) = destination_options(&task, &config, &table, DataKind::File, "/videos/clip.mp4");
        assert_eq!(options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["videos"]);
        assert_eq!(selected, Some(0));
    }

    #[test]
    fn file_only_recording_handoff_drops_image_tasks_and_keeps_file_goals() {
        use AfterCaptureTasks as T;
        let goals = available_goals(false, true);
        assert!(!goals.contains(&Goal::CopyImage));
        assert!(goals.contains(&Goal::CopyFilePath));
        assert!(goals.contains(&Goal::CopyUrl));

        // Saved recordings skip SaveImageToFile when CopyFilePath is chosen, and drop image-only extras.
        let mut task = TaskSettings::default();
        let choices = Choices {
            goal: Goal::CopyFilePath,
            capture_checked: flags(&[T::AnnotateImage, T::ShowInExplorer]),
            upload_checked: AfterUploadTasks::None,
            destination: None,
            file_already_saved: true,
        };
        apply_continue(&mut task, &choices);
        assert_eq!(task.after_capture_job, flags(&[T::CopyFilePathToClipboard, T::ShowInExplorer]));
    }

    #[test]
    fn after_capture_goals_omit_copy_file_and_folder_path_and_fit_on_one_screen() {
        use AfterCaptureTasks as T;
        assert_eq!(infer_goal(T::CopyFileToClipboard, &ALL_GOALS), Goal::None);
        assert_eq!(infer_goal(T::CopyFolderPathToClipboard, &ALL_GOALS), Goal::None);
        let option_tasks: Vec<_> = capture_options(AfterCaptureTasks::None).into_iter().map(|(t, _)| t).collect();
        assert!(!option_tasks.contains(&T::CopyFileToClipboard));
        assert!(!option_tasks.contains(&T::CopyFolderPathToClipboard));
        assert!(!is_extra_available(T::CopyFileToClipboard, Goal::CopyImage, false));
        assert!(!is_extra_available(T::CopyFolderPathToClipboard, Goal::CopyImage, false));

        let (left16, right16) = split_two_columns((0..16).collect());
        assert_eq!((left16.len(), right16.len()), (8, 8));
        let (left15, right15) = split_two_columns((0..15).collect());
        assert_eq!((left15.len(), right15.len()), (8, 7));
        let (left13, right13) = split_two_columns((0..13).collect());
        assert_eq!((left13.len(), right13.len()), (7, 6));
        let (left5, right5) = split_two_columns((0..5).collect());
        assert_eq!((left5.len(), right5.len()), (3, 2));

        let also_count = capture_options(AfterCaptureTasks::None).len();
        let upload_count = upload_options(AfterUploadTasks::None).len();
        for scale in [1.0_f32, 1.25, 1.5] {
            let line_height = (13.0 * (4.0 / 3.0) * scale).ceil() / scale;
            let title_height = (19.0 * (4.0 / 3.0) * scale).ceil() / scale;
            let header_height = 2.0 * sharex_ui::layout_round::round(HEADER_PAD_Y, scale)
                + (title_height + 2.0 + line_height).max(40.0);
            let content = estimated_worst_case_content_height(also_count, upload_count, line_height);
            let viewport = estimated_options_viewport_height(WINDOW_SIZE.1, header_height, scale);
            assert!(content < viewport, "scale {scale}: content {content} should fit in viewport {viewport}");
            let preview_height = estimated_preview_height(MIN_SIZE.1, header_height, scale);
            assert!(preview_height > 300.0, "scale {scale}: preview height {preview_height} should leave ample room at min size");
        }
        assert_eq!(FOOTER_ACTIONS, [FooterAction::Cancel, FooterAction::Continue]);
    }
}
