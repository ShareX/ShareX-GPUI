//! Uploading in a task (`WorkerTask.DoUploadJob` and `DoAfterUploadJobs`): the upload runs on a background thread
//! with its progress shown in the task list; afterwards the URL is shortened, copied and opened as configured and
//! the task is recorded in the history. With the after capture `DeleteFile` task, the capture's own saved file is
//! removed after a successful upload — unless the user saved it on purpose or it changed meanwhile; files the
//! user picked themselves are always kept (issue #135).

use sharex_core::files::{file_name, file_stem};
use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::App;
use sharex_core::settings::{ApplicationConfig, TaskSettings};
use sharex_core::task_helpers::TaskMetadata;
use sharex_core::{AfterCaptureTasks, AfterUploadTasks, NotificationSound, TaskJob, TaskStatus};
use sharex_uploaders::{DataKind, Destinations, Job, Progress, UploadData, UploadResult, UploadersConfig};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// The proxy a job sends through (`HttpClientFactory` applying `HelpersOptions.CurrentProxy`):
/// the `ProxySettings` of `ApplicationConfig`, resolved per request.
pub fn job_proxy(config: &ApplicationConfig) -> Option<sharex_uploaders::http::ProxySettings> {
    Some(sharex_uploaders::http::ProxySettings {
        method: config.other_str("ProxySettings.ProxyMethod"),
        host: config.other_str("ProxySettings.Host"),
        port: config.other_i64("ProxySettings.Port", 0),
        username: config.other_str("ProxySettings.Username"),
        password: config.other_str("ProxySettings.Password"),
    })
}

/// The destinations of a task, with `UseDefaultDestinations` applied.
pub fn destinations(task: &TaskSettings) -> Destinations {
    Destinations {
        image: task.image_destination.clone(),
        image_file: task.image_file_destination.clone(),
        text: task.text_destination.clone(),
        text_file: task.text_file_destination.clone(),
        file: task.file_destination.clone(),
        url_shortener: task.url_shortener_destination.clone(),
    }
}

/// The uploader settings for a task: a task can override the custom uploader (`OverrideCustomUploader`) and the FTP account (`OverrideFTP`) to use,
/// and hands its text format to the text uploaders (`WorkerTask.CreateTaskReferenceHelper`).
fn config_for(task: &TaskSettings, config: &UploadersConfig) -> UploadersConfig {
    let mut config = config.clone();
    config.task_text_format = task.advanced().text_format;
    if task.override_custom_uploader && !config.custom_uploaders_list.is_empty() {
        // `CustomFileUploaderService.CreateUploader`: `BetweenOrDefault(0, Count - 1)` takes uploader 0 for an index out of range.
        let index = if (0..config.custom_uploaders_list.len() as i32).contains(&task.custom_uploader_index) { task.custom_uploader_index } else { 0 };
        config.custom_image_uploader_selected = index;
        config.custom_text_uploader_selected = index;
        config.custom_file_uploader_selected = index;
        config.custom_url_shortener_selected = index;
        config.custom_url_sharing_service_selected = index;
    }
    if task.override_ftp && !config.ftp_account_list.is_empty() {
        // `FTPFileUploaderService.CreateUploader`: `BetweenOrDefault(0, Count - 1)` takes account 0 for an index out of range.
        let index = if (0..config.ftp_account_list.len() as i32).contains(&task.ftp_index) { task.ftp_index } else { 0 };
        config.ftp_selected_image = index;
        config.ftp_selected_text = index;
        config.ftp_selected_file = index;
    }
    config
}

/// Which jobs delete their file after the upload (`WorkerTask.ThreadDoWork` deletes `Info.FilePath`): only the
/// capture's own saved file, `TaskJob::Job`, which the clipboard image path also uses. Files the user picked
/// themselves — Upload file, Upload folder, command line files (`TaskJob::FileUpload`) — are kept even with the
/// task set: a deliberate safety decision recorded in
/// [issue #135](https://github.com/ShareX/ShareX-Rust/issues/135), which a lead can flip here by adding the file
/// upload arm back (the legacy deletes those too, with `UseAfterCaptureTasksDuringFileUpload`).
fn deletes_file_after_upload(job: TaskJob, task: &TaskSettings) -> bool {
    job == TaskJob::Job && task.after_capture_job.contains(AfterCaptureTasks::DeleteFile)
}

/// The file an upload may delete once it finishes: the path captured when the upload started, with the file's
/// length and modified time, so a file that changed in between is recognized and kept.
#[derive(Clone, Debug)]
struct CapturedFile {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}

impl CapturedFile {
    /// Reads the fingerprint. A file that cannot be read now is never deleted later.
    fn capture(path: PathBuf) -> Option<Self> {
        let m = std::fs::metadata(&path).ok()?;
        Some(Self { path, len: m.len(), modified: m.modified().ok()? })
    }
}

/// `UploadInfoParser.Parse`: `$result`, `$url`, `$shorturl`, `$thumbnailurl`, `$deletionurl`, `$filename`,
/// `$filenamenoext`, `$filepath`, `$folderpath`, `$foldername`, `$thumbnailfilename`, `$thumbnailfilenamenoext`
/// and `$uploadtime`, after the name parser.
pub fn parse_upload_info(pattern: &str, item: &TaskItem, result: &UploadResult, upload_ms: u128) -> String {
    let text = sharex_core::name_parser::NameParser::parse_with(sharex_core::name_parser::NameParserType::Text, pattern);
    replace_upload_info(text, item, result, Some(upload_ms))
}

/// The `$` variables of `UploadInfoParser.Parse` in `out`, which has already been through a name parser. `$uploadtime`
/// is replaced only when there is an upload time (`Info.UploadDuration`).
pub fn replace_upload_info(mut out: String, item: &TaskItem, result: &UploadResult, upload_ms: Option<u128>) -> String {
    let file_path = item.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut best = result.best_url().to_string();
    if best.is_empty() {
        best = file_path.clone();
    }
    let stem = |p: &str| file_stem(p);
    let name = |p: &str| file_name(p);
    let folder = item.file_path.as_ref().and_then(|p| p.parent()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let thumb = item.thumbnail_file.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    for (k, v) in [
        ("$result", best),
        ("$url", result.url.clone()),
        ("$shorturl", result.shortened_url.clone()),
        ("$thumbnailurl", result.thumbnail_url.clone()),
        ("$deletionurl", result.deletion_url.clone()),
        ("$filenamenoext", stem(&item.file_name)),
        ("$filename", item.file_name.clone()),
        ("$filepath", file_path),
        ("$folderpath", folder.clone()),
        ("$foldername", name(&folder)),
        ("$thumbnailfilenamenoext", stem(&thumb)),
        ("$thumbnailfilename", name(&thumb)),
    ] {
        out = out.replace(k, &v);
    }
    if let Some(ms) = upload_ms {
        out = out.replace("$uploadtime", &ms.to_string());
    }
    out
}

/// What a task sends.
pub enum Payload {
    Data(DataKind, UploadData),
    /// A URL to shorten (`TaskJob.ShortenURL`).
    ShortenUrl(String),
    /// A URL to share (`TaskJob.ShareURL`).
    ShareUrl(String),
    /// A file to download into `path` (`DownloadFromURL`), then upload when `upload` is set (`TaskJob.DownloadUpload`);
    /// without it the task ends with the saved file (`TaskJob.Download`).
    Download { url: String, path: std::path::PathBuf, kind: DataKind, upload: bool },
    /// A download that failed before its upload (`DownloadFromURL` returned false): the task ends with this error, or
    /// as stopped when it was cancelled.
    DownloadFailed(String),
}

/// Uploads the data of a task and finishes it (`DoUploadJob`). `job` is the task's `TaskJob`, and `file_path`
/// the file the data came from (`Info.FilePath`): with the after capture `DeleteFile` task it is removed after a
/// successful upload, and `deletes_file_after_upload` decides which jobs that is.
///
/// Data larger than `ShowLargeFileSizeWarning` MB opens the Large file upload window first; Cancel stops the task
/// (`Stop()`), and "Don't show this message again." sets the limit to 0. A download that uploads finishes first, as
/// `DownloadFromURL` runs before `DoUploadJob`, so the downloaded file gets the same check and Before upload window.
pub fn start(item_id: u64, payload: Payload, job: TaskJob, task: TaskSettings, file_path: Option<PathBuf>, metadata: TaskMetadata, cx: &mut App) {
    // `TaskManager.StartTasks`: with `UploadLimit` tasks already running, this one waits in the queue.
    if over_upload_limit(item_id, cx) {
        queue(item_id, Box::new(move |cx| start_now(item_id, payload, job, task, file_path, metadata, cx)), cx);
        return;
    }
    start_now(item_id, payload, job, task, file_path, metadata, cx);
}

/// [`start`] once the task may run.
///
/// `TaskHelpers.IsUploadAllowed` runs here, after `prepare` and before the large-file check. A download that
/// uploads is downloaded first (`DoThreadJob` before the check); the check runs when those bytes come back
/// through [`start`]. A refusal shows the C# message and ends the task with no request.
fn start_now(item_id: u64, payload: Payload, job: TaskJob, task: TaskSettings, file_path: Option<PathBuf>, metadata: TaskMetadata, cx: &mut App) {
    // The task is preparing, and can be stopped, from here on, also while a window below waits for an answer.
    prepare(item_id, matches!(payload, Payload::Download { .. }), cx);
    let (system_disabled, setting_disabled) = disable_upload_flags(cx);
    match upload_gate(job, &payload, system_disabled, setting_disabled) {
        // `downloads_first` is only a download that uploads, so the payload is that variant.
        UploadGate::DownloadFirst => {
            let Payload::Download { url, path, kind, .. } = payload else { return };
            return download_then_upload(item_id, url, path, kind, job, task, file_path, metadata, cx);
        }
        UploadGate::Refused(refusal) => {
            if stop_requested(item_id, cx) {
                stop_before_upload(item_id, cx);
            } else {
                refuse_upload(item_id, job, task, metadata, refusal, cx);
            }
            return;
        }
        UploadGate::Proceed => {}
    }
    let size = match &payload {
        Payload::Data(_, data) => Some(data.len()),
        _ => None,
    };
    let config = &AppState::get(cx).config;
    let limit = crate::upload_confirmation_window::large_file_limit(config.show_large_file_size_warning, config.binary_units);
    if let (Some(size), Some(limit)) = (size, limit)
        && size > limit
    {
        let answer = crate::upload_confirmation_window::ask(crate::upload_confirmation_window::Kind::LargeFile, cx);
        cx.spawn(async move |cx| {
            let answer = answer.recv().await.unwrap_or_default();
            cx.update(|cx| {
                if answer.dont_show_again {
                    let state = AppState::get_mut(cx);
                    state.config.show_large_file_size_warning = 0;
                    state.save();
                }
                if answer.confirmed && !stop_requested(item_id, cx) {
                    before_upload(item_id, payload, job, task, file_path, metadata, cx);
                } else {
                    stop_before_upload(item_id, cx);
                }
            });
        })
        .detach();
        return;
    }
    before_upload(item_id, payload, job, task, file_path, metadata, cx);
}

/// The tasks waiting for a free upload slot, in the order they came (`TaskStatus.InQueue`).
#[derive(Default)]
struct UploadQueue(std::collections::VecDeque<(u64, QueuedStart)>);

/// What starts a queued task.
type QueuedStart = Box<dyn FnOnce(&mut App)>;

impl gpui::Global for UploadQueue {}

/// Whether a task (preparing, working or stopping, not queued) counts against `UploadLimit` (`WorkerTask.IsWorking`).
fn is_working(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Preparing | TaskStatus::Working | TaskStatus::Stopping)
}

/// How many tasks may start now: all of them without a limit (`UploadLimit` 0), else what the running ones leave of it.
fn free_slots(limit: i32, working: usize) -> usize {
    match usize::try_from(limit) {
        Ok(0) | Err(_) => usize::MAX,
        Ok(limit) => limit.saturating_sub(working),
    }
}

/// Whether `item_id` has to wait: `UploadLimit` tasks are running already.
fn over_upload_limit(item_id: u64, cx: &App) -> bool {
    let state = AppState::get(cx);
    let working = state.tasks.iter().filter(|t| t.id != item_id && is_working(t.status)).count();
    free_slots(state.config.upload_limit, working) == 0
}

/// Puts the task in the queue, stoppable, until [`start_queued`] runs `start`.
fn queue(item_id: u64, start: QueuedStart, cx: &mut App) {
    if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
        t.status = TaskStatus::InQueue;
        t.upload_cancel.get_or_insert_with(Default::default);
    }
    cx.default_global::<UploadQueue>().0.push_back((item_id, start));
    crate::main_window::refresh(cx);
}

/// `TaskManager.StartTasks`, after a task ends: starts the queued tasks the limit has room for, oldest first. A task
/// stopped or removed while it waited is dropped from the queue.
pub fn start_queued(cx: &mut App) {
    loop {
        let state = AppState::get(cx);
        let working = state.tasks.iter().filter(|t| is_working(t.status)).count();
        if free_slots(state.config.upload_limit, working) == 0 {
            return;
        }
        let Some((id, start)) = cx.try_global::<UploadQueue>().is_some().then(|| cx.global_mut::<UploadQueue>().0.pop_front()).flatten() else { return };
        let waiting = AppState::get(cx).tasks.iter().any(|t| t.id == id && t.status == TaskStatus::InQueue);
        if waiting && !stop_requested(id, cx) {
            start(cx);
        }
    }
}

/// `Status = TaskStatus.Preparing` with a stop flag, which the upload keeps using once it begins. `downloading` marks a
/// task that downloads its file first, which then shows "Downloading" rather than "Starting".
fn prepare(item_id: u64, downloading: bool, cx: &mut App) {
    if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
        t.status = TaskStatus::Preparing;
        t.upload_cancel.get_or_insert_with(Default::default);
        t.downloading = downloading;
    }
    crate::main_window::refresh(cx);
}

/// A download that uploads (`TaskJob.DownloadUpload`) is downloaded before anything else, as `DoThreadJob` runs
/// `DownloadFromURL` before `DoUploadJob`.
fn downloads_first(payload: &Payload) -> bool {
    matches!(payload, Payload::Download { upload: true, .. })
}

/// The data the Before upload window shows for a payload: none for a download that only saves, or one that failed.
fn before_upload_data(payload: &Payload) -> Option<crate::before_upload_window::DataType> {
    use crate::before_upload_window::DataType;
    match payload {
        Payload::Data(DataKind::Image, _) => Some(DataType::Image),
        Payload::Data(DataKind::Text, _) => Some(DataType::Text),
        Payload::Data(DataKind::File, _) => Some(DataType::File),
        Payload::ShortenUrl(_) | Payload::ShareUrl(_) => Some(DataType::Url),
        Payload::Download { .. } | Payload::DownloadFailed(_) => None,
    }
}

/// `DownloadFromURL(upload: true)`: downloads the file while the task is "Downloading", then uploads what it downloaded
/// through [`start`] as data, with the large file check and the Before upload window. A downloaded image becomes the
/// task's thumbnail. A failed or stopped download ends the task there.
#[allow(clippy::too_many_arguments)]
fn download_then_upload(item_id: u64, url: String, path: PathBuf, kind: DataKind, job: TaskJob, task: TaskSettings, file_path: Option<PathBuf>, metadata: TaskMetadata, cx: &mut App) {
    let state = AppState::get(cx);
    let cancel = state.tasks.iter().find(|t| t.id == item_id).and_then(|t| t.upload_cancel.clone()).unwrap_or_default();
    let download_job = Job { progress: None, cancel, proxy: job_proxy(&state.config), known_hosts: None, early_url: None };
    let work = sharex_ui::large_stack::spawn("upload-download-source", move || {
        // The downloaded file is uploaded from disk, as it is read; only an image is loaded, for the thumbnail.
        let data = sharex_uploaders::http::download_file(&download_job, &url, &path).and_then(|_| {
            sharex_core::files::mark_downloaded(&path, Some(&url));
            Ok(UploadData::from_file(&path)?)
        });
        let image = data.as_ref().ok().filter(|_| kind == DataKind::Image).and_then(|_| crate::upload_jobs::thumbnail_image(&path));
        (data.map_err(|e| e.to_string()), image)
    });
    cx.spawn(async move |cx| {
        let (data, image) = work.await.unwrap_or_else(|e| (Err(e.to_string()), None));
        cx.update(|cx| match data {
            // `if (!StopRequested)` after `DoThreadJob`: a task stopped (or removed) while its file was read neither uploads
            // nor opens a window.
            Ok(_) if stop_requested(item_id, cx) => stop_before_upload(item_id, cx),
            Ok(data) => {
                if let (Some(image), Some(t)) = (image, AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id)) {
                    t.image.get_or_insert(image);
                }
                start(item_id, Payload::Data(kind, data), job, task, file_path, metadata, cx);
            }
            Err(error) => begin(item_id, Payload::DownloadFailed(error), job, task, file_path, metadata, None, cx),
        });
    })
    .detach();
}

/// Whether the task was stopped (`StopRequested`) while it waited for a window.
fn stop_requested(item_id: u64, cx: &App) -> bool {
    AppState::get(cx)
        .tasks
        .iter()
        .find(|t| t.id == item_id)
        .is_none_or(|t| t.upload_cancel.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)))
}

/// Whether a task goes on after something it waited for: not once it was removed from the main window (which stops it,
/// `TaskManager.Remove`), nor once it was stopped, which ends it here.
pub(crate) fn still_wanted(item_id: u64, cx: &mut App) -> bool {
    let Some(status) = AppState::get(cx).tasks.iter().find(|t| t.id == item_id).map(|t| t.status) else { return false };
    if status == TaskStatus::Stopped {
        return false;
    }
    if stop_requested(item_id, cx) {
        stop_before_upload(item_id, cx);
        return false;
    }
    true
}

/// A task stopped before its upload began (`WorkerTask.Stop` from `DoUploadJob`).
fn stop_before_upload(item_id: u64, cx: &mut App) {
    if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
        t.status = TaskStatus::Stopped;
        t.upload_cancel = None;
    }
    crate::tasks::release_image(item_id, cx);
    crate::main_window::refresh(cx);
    crate::tasks::task_completed(cx);
}

/// Whether a task of `job` already had `AutoClearClipboard` applied before its jobs ran
/// ([`crate::tasks::auto_clear_clipboard`]): a capture (`TaskJob::Job`, its after capture tasks) and a file upload with
/// "Use after capture tasks during file upload" (its file jobs).
fn cleared_before_jobs(job: TaskJob, task: &TaskSettings) -> bool {
    job == TaskJob::Job || (job == TaskJob::FileUpload && task.advanced().use_after_capture_tasks_during_file_upload)
}

/// `MaxUploadFailRetry` as a number of extra tries: none when it is 0 or less.
fn retry_count(setting: i32) -> u32 {
    u32::try_from(setting).unwrap_or(0)
}

/// `DoUploadJob`: runs `attempt`, and while its result `failed` tries it again after `wait` (a second), up to `retries`
/// more times, unless the task was `cancelled`. The last try's result is the task's.
fn with_retries<T>(retries: u32, cancelled: impl Fn() -> bool, failed: impl Fn(&T) -> bool, wait: impl Fn(), mut attempt: impl FnMut() -> T) -> T {
    let mut result = attempt();
    for _ in 0..retries {
        if !failed(&result) || cancelled() {
            break;
        }
        log::info!("Upload failed. Retrying upload.");
        wait();
        if cancelled() {
            break;
        }
        result = attempt();
    }
    result
}

/// The Before upload window, when the After capture task "Show before upload window" is on (`DoUploadJob`): Upload
/// uploads with the destination picked there, anything else leaves the task without an upload (`cancelUpload`, which
/// completes it with `IsURLExpected = false`). A download that uploads reaches it as data, once downloaded.
fn before_upload(item_id: u64, payload: Payload, job: TaskJob, task: TaskSettings, file_path: Option<PathBuf>, metadata: TaskMetadata, cx: &mut App) {
    use crate::before_upload_window as window;
    let data = before_upload_data(&payload);
    let Some(data) = data.filter(|_| task.after_capture_job.contains(AfterCaptureTasks::ShowBeforeUploadWindow)) else {
        return begin(item_id, payload, job, task, file_path, metadata, None, cx);
    };
    // `Status = TaskStatus.Working` ("Uploading...") before the window opens.
    if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
        t.status = TaskStatus::Working;
    }
    crate::main_window::refresh(cx);
    let (file_name, image) = AppState::get(cx).tasks.iter().find(|t| t.id == item_id).map(|t| (t.file_name.clone(), t.image.clone())).unwrap_or_default();
    // `Info.Metadata.Image`, else the task's image file (`LoadImage(FilePath)`), read off the UI thread.
    let file = file_path.clone().filter(|p| image.is_none() && sharex_core::files::is_image_file(p));
    let loading = file.map(|path| sharex_ui::large_stack::spawn_opt("before-upload-load", move || sharex_imaging::load_image(&path).ok().map(Arc::new)));
    cx.spawn(async move |cx| {
        let image = match loading {
            Some(loading) => loading.await,
            None => image,
        };
        // No window for a task that was stopped while its image was read.
        let answer = cx.update(|cx| (!stop_requested(item_id, cx)).then(|| window::ask(window::Info { data, file_name, image }, task.clone(), cx)));
        let picked = match answer {
            Some(answer) => answer.recv().await.ok().flatten(),
            None => None,
        };
        cx.update(|cx| match picked {
            _ if stop_requested(item_id, cx) => stop_before_upload(item_id, cx),
            Some(window::Picked { task, target }) => begin(item_id, payload, job, task, file_path, metadata, target, cx),
            None => skip_upload(item_id, job, &task, metadata, cx),
        });
    })
    .detach();
}

/// A task whose upload was cancelled in the Before upload window: it completes without a URL (`IsURLExpected = false`),
/// with its history, notification and the After upload window as for any other completed task. Its file is kept even
/// with the after capture task "Delete file", which only follows a successful upload here (issue #135).
fn skip_upload(item_id: u64, job: TaskJob, task: &TaskSettings, metadata: TaskMetadata, cx: &mut App) {
    finish(item_id, skipped_upload_result(), 0, false, task.after_upload_job, task.advanced(), task.general(), job, None, String::new(), Vec::new(), metadata, cx);
}

/// What a task whose upload was cancelled ends with: no URL, and none expected.
fn skipped_upload_result() -> UploadResult {
    UploadResult { is_url_expected: false, ..Default::default() }
}

/// [`start`] once the data may be uploaded. `explicit` is a destination the user picked for this upload, which wins
/// over the routes.
#[allow(clippy::too_many_arguments)]
fn begin(
    item_id: u64,
    payload: Payload,
    job: TaskJob,
    task: TaskSettings,
    file_path: Option<PathBuf>,
    metadata: TaskMetadata,
    explicit: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let kind = match &payload {
        Payload::Data(k, _) | Payload::Download { kind: k, .. } => *k,
        Payload::ShortenUrl(_) | Payload::ShareUrl(_) | Payload::DownloadFailed(_) => DataKind::File,
    };
    let shorten_only = matches!(payload, Payload::ShortenUrl(_));
    let share_only = matches!(payload, Payload::ShareUrl(_));
    let download_only = matches!(payload, Payload::Download { upload: false, .. } | Payload::DownloadFailed(_));
    // The file to delete after the upload, captured now with its fingerprint: the one the data came from, never
    // a path a Save with dialog writes into the task later, and only removed at the end if the file is still
    // this unchanged one.
    let task_job = job;
    let delete_file = if deletes_file_after_upload(job, &task) { file_path.and_then(CapturedFile::capture) } else { None };
    let state = AppState::get(cx);
    let destinations = destinations(&task);
    let sharing_service = task.url_sharing_service_destination.clone();
    let config = config_for(&task, &state.uploaders);
    let routes = state.routes.snapshot();
    let task_route_overrides = task.route_overrides.clone();
    let upload_settings = task.upload();
    let raw_file_name = state.tasks.iter().find(|t| t.id == item_id).map(|t| t.file_name.clone()).unwrap_or_default();
    let file_name = if upload_settings.file_upload_replace_problematic_characters { replace_reserved(&raw_file_name) } else { raw_file_name };
    let (host, route_tags) = if download_only {
        // `TaskInfo.UploaderHost` is empty for a task that uploads nothing.
        (String::new(), Vec::new())
    } else if shorten_only {
        (sharex_uploaders::shortener_name(&destinations), Vec::new())
    } else if share_only {
        (sharex_uploaders::sharing_service_name(&sharing_service), Vec::new())
    } else {
        let outcome = sharex_uploaders::resolve_upload_route_for_task(
            &config,
            &destinations,
            &routes,
            &task_route_overrides,
            &upload_settings.uploader_filters,
            explicit.as_ref(),
            kind,
            &file_name,
        );
        let tags = match &outcome {
            sharex_uploaders::RouteOutcome::Resolved(r) => r.history_tags(),
            sharex_uploaders::RouteOutcome::BrokenRoute { .. } => Vec::new(),
        };
        (outcome.host_name(), tags)
    };
    let proxy = job_proxy(&state.config);
    // `MaxUploadFailRetry`: how many more times a failed upload is tried.
    let retries = retry_count(state.config.max_upload_fail_retry);
    let progress: Arc<Mutex<Option<Progress>>> = Arc::new(Mutex::new(None));
    // A download task has its stop flag from the moment it is listed (`upload_jobs::begin_download_row`).
    let cancel = state.tasks.iter().find(|t| t.id == item_id).and_then(|t| t.upload_cancel.clone()).unwrap_or_default();
    // `EarlyURLCopyRequested`: with Copy URL to clipboard and "Early copy URL", the URL an uploader knows before it
    // sends the file goes to the clipboard at once.
    let early_copied: Arc<Mutex<Option<String>>> = Arc::default();
    let early_copy = task.after_upload_job.contains(AfterUploadTasks::CopyURLToClipboard) && task.advanced().early_copy_url;
    let job = Job {
        progress: Some({
            let p = progress.clone();
            Arc::new(move |pr| *p.lock().unwrap() = Some(pr))
        }),
        cancel: cancel.clone(),
        proxy,
        known_hosts: state.paths.sftp_known_hosts_file(),
        early_url: early_copy.then(|| {
            let copied = early_copied.clone();
            let f: sharex_uploaders::http::EarlyUrlFn = Arc::new(move |url: &str| {
                if crate::tasks::copy_text(url).is_ok() {
                    *copied.lock().unwrap() = Some(url.to_string());
                }
            });
            f
        }),
    };
    // `DownloadFromURL` runs while the task is `Preparing`, without progress; an upload is working (`DoUploadJob`).
    let downloads = matches!(payload, Payload::Download { .. } | Payload::DownloadFailed(_));
    if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
        t.status = if downloads { TaskStatus::Preparing } else { TaskStatus::Working };
        t.upload_cancel = Some(cancel);
        t.host = host.clone();
    }
    crate::main_window::refresh(cx);

    let after = task.after_upload_job;
    let advanced = task.advanced();
    let general = task.general();
    // `DoThreadJob`: `AutoClearClipboard` empties the clipboard as an upload task starts (`IsUploadJob`). A task that
    // ran its after capture or file jobs first cleared it before them, so what they copied stays.
    if !download_only && !cleared_before_jobs(task_job, &task) {
        crate::tasks::auto_clear_clipboard(&task);
    }
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(crate::upload_dialogs::AppInteraction::new(cx));
    let secrets = AppState::get(cx).secrets.clone();
    let work = sharex_ui::large_stack::spawn("upload-task", move || {
        let mut config = config;
        let started = std::time::Instant::now();
        // A downloaded image, for the task thumbnail.
        let mut downloaded_image = None;
        let mut routed = None;
        let mut result = match payload {
            Payload::Data(kind, data) => {
                let mut refreshed: Option<sharex_uploaders::oauth::RefreshedOAuth> = None;
                let upload = || {
                    let r = sharex_uploaders::upload_routed_for_task_with_secrets(
                        &job,
                        &config,
                        &destinations,
                        &routes,
                        Some(secrets.as_ref()),
                        &task_route_overrides,
                        &upload_settings.uploader_filters,
                        explicit.as_ref(),
                        kind,
                        data.clone(),
                        &file_name,
                        &interaction,
                    );
                    if let Some(new) = &r.result.refreshed_oauth {
                        note_refreshed_oauth(&mut refreshed, &mut config, new);
                    }
                    r
                };
                // Nothing was sent without a resolution: a broken route, or the destination picker was cancelled.
                let failed = |r: &sharex_uploaders::RoutedUpload| r.result.is_error() && r.resolution.is_some();
                let r = with_retries(retries, || job.is_cancelled(), failed, || std::thread::sleep(std::time::Duration::from_secs(1)), upload);
                routed = r.resolution;
                UploadResult { refreshed_oauth: refreshed, ..r.result }
            }
            Payload::ShortenUrl(url) => sharex_uploaders::UploadResult { url, ..Default::default() },
            Payload::ShareUrl(url) => sharex_uploaders::UploadResult { url, is_url_expected: false, ..Default::default() },
            Payload::DownloadFailed(error) => download_failed(&error, job.is_cancelled()),
            // A download that only saves (`TaskJob.Download`); one that uploads is downloaded in `download_then_upload`.
            Payload::Download { url, path, kind, .. } => {
                let download_job = Job { progress: None, ..job.clone() };
                // The file is read back to show a downloaded image as the task's thumbnail.
                let read_back = kind == DataKind::Image;
                let downloaded = sharex_uploaders::http::download_file(&download_job, &url, &path).and_then(|_| {
                    sharex_core::files::mark_downloaded(&path, Some(&url));
                    Ok(if read_back { std::fs::read(&path)? } else { Vec::new() })
                });
                match downloaded {
                    Ok(data) => {
                        if kind == DataKind::Image {
                            downloaded_image = image::load_from_memory(&data).ok().map(|i| Arc::new(i.to_rgba8()));
                        }
                        // `DownloadFromURL(upload: false)`: the task ends with the saved file, and no URL is expected
                        // (`IsURLExpected = false`).
                        UploadResult { is_url_expected: false, ..Default::default() }
                    }
                    Err(e) => download_failed(&e.to_string(), job.is_cancelled()),
                }
            }
        };
        let elapsed = started.elapsed().as_millis();
        if !job.is_cancelled() && !result.url.is_empty() && !shorten_only && !share_only {
            if upload_settings.url_regex_replace {
                // `Regex.Replace`: the pattern and the replacement are .NET's (`$1_thumb` is group 1, then `_thumb`).
                match sharex_uploaders::custom::dotnet_regex_replace(&result.url, &upload_settings.url_regex_replace_pattern, &upload_settings.url_regex_replace_replacement) {
                    Ok(url) => result.url = url,
                    Err(e) => log::error!("the URL regex replacement was not applied: {e}"),
                }
            }
            if advanced.result_force_https {
                result.force_https();
            }
            let auto_shorten = advanced.auto_shorten_url_length > 0 && result.url.chars().count() > advanced.auto_shorten_url_length as usize;
            if after.contains(AfterUploadTasks::UseURLShortener) || auto_shorten {
                let short = sharex_uploaders::shorten_url(&job, &config, &destinations, &result.url, &interaction);
                result.shortened_url = short.shortened_url;
                result.errors.extend(short.errors);
            }
            if after.contains(AfterUploadTasks::ShareURL) {
                let to_share = result.best_url().to_string();
                let shared = sharex_uploaders::share_url(&job, &config, &sharing_service, &to_share, &interaction);
                add_errors(&mut result, shared);
            }
        }
        if shorten_only && !job.is_cancelled() {
            let short = sharex_uploaders::shorten_url(&job, &config, &destinations, &result.url, &interaction);
            result.shortened_url = short.shortened_url;
            result.errors.extend(short.errors);
        }
        if share_only && !job.is_cancelled() {
            let shared = sharex_uploaders::share_url(&job, &config, &sharing_service, &result.url, &interaction);
            add_errors(&mut result, shared);
            result.is_url_expected = false;
        }
        (result, elapsed, job.is_cancelled(), downloaded_image, routed)
    });
    // Show the progress while uploading.
    let poll = progress.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let p = *poll.lock().unwrap();
            let running = cx
                .update(|cx| {
                    // Read first: `get_mut` wakes every observer of the app state, and a stalled upload's progress
                    // doesn't move for many ticks.
                    let Some(t) = AppState::get(cx).tasks.iter().find(|t| t.id == item_id) else { return false };
                    if t.status != TaskStatus::Working {
                        return t.status == TaskStatus::Preparing;
                    }
                    let moved = p.is_some() && t.progress.map(|x| x.position) != p.map(|x| x.position);
                    if moved {
                        if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
                            t.progress = p;
                        }
                        crate::main_window::refresh(cx);
                    }
                    true
                });
            if !running {
                break;
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let (result, elapsed, cancelled, downloaded_image, routed) = work.await.unwrap_or_else(|e| {
            (UploadResult { errors: vec![e.to_string()], ..Default::default() }, 0, false, None, None)
        });
        let (host, route_tags) = final_route(routed.as_ref(), host, route_tags);
        let last_progress = *progress.lock().unwrap();
        // `ThreadDoWork`: a URL copied early that the upload never got (stopped, or no URL) is taken off the clipboard,
        // when the clipboard still holds it.
        let early = early_copied.lock().unwrap().take();
        if let Some(url) = early.filter(|_| cancelled || result.url.is_empty())
            && arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).is_some_and(|text| text == url)
        {
            let _ = sharex_core::clipboard::clear();
        }
        let mut result = result;
        let refreshed = result.refreshed_oauth.take();
        cx.update(|cx| {
            if let Some(refreshed) = refreshed {
                store_refreshed_oauth(AppState::get_mut(cx), &refreshed);
            }
            if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) {
                if let Some(image) = downloaded_image {
                    t.image.get_or_insert(image);
                }
                // The last progress reported, which the poll may not have seen yet (`TaskInfo.Progress` stays after the
                // upload).
                if last_progress.is_some() {
                    t.progress = last_progress;
                }
            }
            finish(item_id, result, elapsed, cancelled, after, advanced, general, task_job, delete_file, host, route_tags, metadata, cx)
        });
    })
    .detach();
}

/// Keeps a token an upload attempt refreshed: in `config`, so a retry starts from it (Box takes each refresh token
/// once), and in `refreshed`, merged with an earlier attempt's, for the app to store when the task ends (#1799).
fn note_refreshed_oauth(
    refreshed: &mut Option<sharex_uploaders::oauth::RefreshedOAuth>,
    config: &mut sharex_uploaders::UploadersConfig,
    new: &sharex_uploaders::oauth::RefreshedOAuth,
) {
    new.apply_to_snapshot(config);
    *refreshed = Some(match refreshed.take() {
        Some(earlier) => earlier.merge(new.clone()),
        None => new.clone(),
    });
}

/// Stores a token a built-in uploader refreshed in the uploader settings and saves them (C# keeps it in
/// `OAuth2Info.Token`, which its next save writes). A sign-out or new sign-in made during the upload wins (#1799).
pub(crate) fn store_refreshed_oauth(state: &mut AppState, refreshed: &sharex_uploaders::oauth::RefreshedOAuth) -> bool {
    let stored = refreshed.store_into(&mut state.uploaders);
    if stored {
        state.save_uploaders();
    }
    stored
}

/// The Host and Route* tags History records: the destination that actually received the file (it differs from the
/// routed one after a per-upload picker swap), else the ones computed before the upload.
fn final_route(routed: Option<&sharex_uploaders::RouteResolution>, host: String, tags: Vec<(String, String)>) -> (String, Vec<(String, String)>) {
    match routed {
        Some(r) => (r.target.display_name(), r.history_tags()),
        None => (host, tags),
    }
}

/// `WorkerTask.ReplaceReservedCharacters`-like file names: characters that break URLs become `_`.
fn replace_reserved(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || "-._~".contains(c) { c } else { '_' }).collect()
}

/// `Info.Result.Errors.Add(result.Errors)`: another result's errors, and its error title when this one has none.
fn add_errors(result: &mut UploadResult, other: UploadResult) {
    result.errors.extend(other.errors);
    if result.error_title.is_empty() {
        result.error_title = other.error_title;
    }
}

/// Whether a finished upload expected a URL (`IsURLExpected`), reported no error and still has no URL.
fn url_missing(cancelled: bool, result: &UploadResult) -> bool {
    !cancelled && result.is_url_expected && !result.is_error() && result.url.is_empty()
}

/// Whether the upload succeeded: the condition the after upload jobs also need (`DoAfterUploadJobs` runs when
/// the result is not an error and there is a URL, unless none was expected), and never a stopped upload.
fn upload_succeeded(cancelled: bool, result: &UploadResult, url: &str) -> bool {
    !cancelled && !result.is_error() && (!url.is_empty() || !result.is_url_expected)
}

/// The result of a download that failed (`UploadManager_DownloadAndUploadFile_Download_failed`), for both download
/// jobs: the task fails with the error, which Show errors, the main window and the error notification show. The
/// reference shows it in a message box and stops the task instead. A stopped download has no error.
fn download_failed(error: &str, cancelled: bool) -> UploadResult {
    let message = sharex_l10n::tr(sharex_l10n::main::UploadManager_DownloadAndUploadFile_Download_failed).replace("{0}", error);
    UploadResult { errors: if cancelled { Vec::new() } else { vec![message] }, ..Default::default() }
}

/// Whether a task of `job` uploads (`TaskInfo.IsUploadJob` for the jobs that reach `upload::start`). A download-only
/// task (`TaskJob.Download`) runs no after upload jobs (`IsURLExpected` is false) and opens no After upload window.
fn uploads(job: TaskJob) -> bool {
    job != TaskJob::Download
}

/// Why `TaskHelpers.IsUploadAllowed` refuses. The Windows `DisableUpload` system policy wins, then the setting.
/// They are not one flag: the policy is `SystemOptions.DisableUpload` (the registry, always off outside Windows)
/// and the setting is `ApplicationConfig.DisableUpload`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadRefusal {
    /// `SystemOptions.DisableUpload`.
    SystemPolicy,
    /// `ApplicationConfig.DisableUpload`.
    Setting,
}

impl UploadRefusal {
    /// The C# string (`YourSystemAdminDisabledTheUploadFeature` or
    /// `ThisFeatureWillNotWorkWhenDisableUploadOptionIsEnabled`).
    fn message(self) -> &'static str {
        use sharex_l10n::main as m;
        match self {
            Self::SystemPolicy => sharex_l10n::tr(m::YourSystemAdminDisabledTheUploadFeature),
            Self::Setting => sharex_l10n::tr(m::ThisFeatureWillNotWorkWhenDisableUploadOptionIsEnabled),
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_DISABLE_UPLOAD_POLICY: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn disable_upload_policy() -> bool {
    #[cfg(test)]
    if let Some(policy) = TEST_DISABLE_UPLOAD_POLICY.with(std::cell::Cell::get) {
        return policy;
    }
    sharex_core::sys::disable_upload_policy()
}

#[cfg(test)]
pub(crate) fn with_disable_upload_policy_for_test<R>(policy: bool, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_DISABLE_UPLOAD_POLICY.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_DISABLE_UPLOAD_POLICY.with(|c| c.replace(Some(policy)));
    let _reset = Reset(prev);
    f()
}

/// `SystemOptions.DisableUpload` and `ApplicationConfig.DisableUpload`.
pub(crate) fn disable_upload_flags(cx: &App) -> (bool, bool) {
    (disable_upload_policy(), AppState::get(cx).config.disable_upload)
}

/// Whether the menus leave out their upload entries: the `DisableUpload` system policy (`MainMenuBuilder`'s
/// `uploadsEnabled`), or the Disable upload setting (D149).
pub(crate) fn upload_menus_hidden(cx: &App) -> bool {
    let (system_disabled, setting_disabled) = disable_upload_flags(cx);
    menus_hide_uploads(system_disabled, setting_disabled)
}

/// [`upload_menus_hidden`] for the policy and the setting.
fn menus_hide_uploads(system_disabled: bool, setting_disabled: bool) -> bool {
    system_disabled || setting_disabled
}

/// Whether Destination settings and Custom uploader settings are shown and can open: unless the `DisableUpload`
/// system policy is on (`MainMenuBuilder`'s `uploadsEnabled`). Unlike the upload menus (D149), the Disable upload
/// setting leaves them available so destinations and custom uploaders can be inspected and prepared (#1536).
pub(crate) fn uploader_settings_enabled(cx: &App) -> bool {
    let (system_disabled, setting_disabled) = disable_upload_flags(cx);
    uploader_settings_allowed(system_disabled, setting_disabled)
}

pub(crate) fn uploader_settings_allowed(system_disabled: bool, _setting_disabled: bool) -> bool {
    !system_disabled
}

/// Whether a window may offer an upload: neither flag is on.
pub(crate) fn upload_offered(system_disabled: bool, setting_disabled: bool) -> bool {
    !system_disabled && !setting_disabled
}

/// `TaskHelpers.IsUploadAllowed`: returns `true` when uploads are allowed, or shows the refusal message box and
/// returns `false`.
pub(crate) fn is_upload_allowed(cx: &mut App) -> bool {
    let (system_disabled, setting_disabled) = disable_upload_flags(cx);
    let Some(refusal) = refusal(system_disabled, setting_disabled) else {
        return true;
    };
    crate::message_box::show_over_active(refusal_message_box(refusal), |_, _, _| {}, cx);
    false
}

/// The text `IsUploadAllowed` would show, for an upload with no window (`sharex upload`). `None` when uploads are
/// allowed.
pub fn disabled_upload_message(setting_disabled: bool) -> Option<&'static str> {
    refusal(disable_upload_policy(), setting_disabled).map(UploadRefusal::message)
}

/// The system policy wins, then the setting.
fn refusal(system_disabled: bool, setting_disabled: bool) -> Option<UploadRefusal> {
    if system_disabled {
        Some(UploadRefusal::SystemPolicy)
    } else if setting_disabled {
        Some(UploadRefusal::Setting)
    } else {
        None
    }
}

/// What [`start_now`] does before any upload request. `Proceed` is the only arm that reaches [`begin`], which is
/// where a request is built. `DownloadFirst` saves the file and calls [`start`] again with the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadGate {
    DownloadFirst,
    Refused(UploadRefusal),
    Proceed,
}

/// `IsUploadJob` then `IsUploadAllowed`, without the message box. A download-only job is not asked, so it still
/// downloads. A download that uploads is [`UploadGate::DownloadFirst`]: the refusal is decided on the bytes.
fn upload_gate(job: TaskJob, payload: &Payload, system_disabled: bool, setting_disabled: bool) -> UploadGate {
    if downloads_first(payload) {
        return UploadGate::DownloadFirst;
    }
    if !uploads(job) {
        return UploadGate::Proceed;
    }
    refusal(system_disabled, setting_disabled).map_or(UploadGate::Proceed, UploadGate::Refused)
}

/// `MessageBox.Show(text, "ShareX", OK, Information)`, the box `IsUploadAllowed` shows.
fn refusal_message_box(refusal: UploadRefusal) -> crate::message_box::MessageBox {
    use crate::message_box::{Buttons, Icon, MessageBox};
    MessageBox::new(refusal.message(), "ShareX", Buttons::Ok).icon(Icon::Information)
}

/// The result a refused upload ends with: no URL, none expected, not an error (`IsURLExpected = false`).
fn refused_upload_result() -> UploadResult {
    UploadResult { is_url_expected: false, ..Default::default() }
}

/// `DoAfterUploadJobs` runs only when a URL was expected and the upload was not stopped or an error.
fn runs_after_upload_jobs(cancelled: bool, result: &UploadResult, url: &str, job: TaskJob) -> bool {
    upload_succeeded(cancelled, result, url) && uploads(job) && result.is_url_expected
}

/// Shows the refusal, then completes the task once the box closes (or at once if it cannot open). No request and
/// no after-upload jobs, and the file stays (only a successful upload deletes it, #135). The task is still an upload
/// job, so as in C# the clipboard is cleared when set (`DoThreadJob`) and it completes with its history,
/// notification and After upload window.
fn refuse_upload(item_id: u64, job: TaskJob, task: TaskSettings, metadata: TaskMetadata, refusal: UploadRefusal, cx: &mut App) {
    if !cleared_before_jobs(job, &task) {
        crate::tasks::auto_clear_clipboard(&task);
    }
    let after = task.after_upload_job;
    let advanced = task.advanced();
    let general = task.general();
    let mb = refusal_message_box(refusal);
    crate::message_box::show_over_active(
        mb,
        move |_, _, cx| {
            if stop_requested(item_id, cx) {
                stop_before_upload(item_id, cx);
                return;
            }
            finish(item_id, refused_upload_result(), 0, false, after, advanced, general, job, None, String::new(), Vec::new(), metadata, cx);
        },
        cx,
    );
}

/// What happened to the file an upload could delete once it finished: the decision `finish` makes, carried out
/// and returned so tests can see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileDelete {
    /// The file was removed after a successful upload.
    Deleted,
    /// Nothing was up for deletion: the task saved no file, or its job keeps files (issue #135).
    Nothing,
    /// The file was kept: the upload did not succeed — it failed, was stopped, or gave no URL.
    UploadNotSucceeded,
    /// The file was kept: the user saved it on purpose, so the task's path is no longer the captured one.
    SavedByUser,
    /// The file was kept: it changed since the upload started (its length or modified time), or can no longer
    /// be read — a Save with dialog may have rewritten it over the same path, or another task.
    Changed,
    /// The file was kept: it is already gone.
    Missing,
    /// The file was kept: removing it failed; the error is logged.
    RemoveFailed,
}

/// The decision `finish` makes about the captured file, carried out (`File.Delete(Info.FilePath)` in
/// `ThreadDoWork`). The legacy deletes the file whatever the upload result; here it only goes when the upload
/// succeeded, the task still points at the captured path — never a file the user saved on purpose — and the
/// file is unchanged since the upload started, so a file another task replaced is never removed either. Every
/// kept file is logged with its reason.
fn delete_captured_file(captured: Option<&CapturedFile>, task_path: Option<&Path>, succeeded: bool) -> FileDelete {
    let Some(captured) = captured else { return FileDelete::Nothing };
    let path = captured.path.as_path();
    if !succeeded {
        log::info!("File kept, the upload did not succeed: {}", path.display());
        return FileDelete::UploadNotSucceeded;
    }
    // Never delete a file the user saved on purpose: after a Save with dialog the task's path is the dialog's
    // choice, not the one the upload started from.
    if task_path != Some(path) {
        log::info!("File kept, the user saved it on purpose: {}", path.display());
        return FileDelete::SavedByUser;
    }
    let metadata = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("File kept, it is already gone: {}", path.display());
            return FileDelete::Missing;
        }
        Err(_) => {
            // The file cannot be read, so it cannot be verified as the captured one: treated as changed.
            log::info!("File kept, it cannot be read: {}", path.display());
            return FileDelete::Changed;
        }
    };
    if metadata.len() != captured.len || metadata.modified().ok() != Some(captured.modified) {
        log::info!("File kept, it changed since the upload started: {}", path.display());
        return FileDelete::Changed;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {
            log::info!("File deleted: {}", path.display());
            FileDelete::Deleted
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("File kept, it is already gone: {}", path.display());
            FileDelete::Missing
        }
        Err(e) => {
            log::warn!("deleting {} failed: {e}", path.display());
            FileDelete::RemoveFailed
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(
    item_id: u64,
    result: UploadResult,
    elapsed: u128,
    cancelled: bool,
    after: AfterUploadTasks,
    advanced: sharex_core::settings::TaskSettingsAdvanced,
    general: sharex_core::settings::task::TaskSettingsGeneral,
    job: TaskJob,
    delete_file: Option<CapturedFile>,
    host: String,
    route_tags: Vec<(String, String)>,
    metadata: TaskMetadata,
    cx: &mut App,
) {
    let Some(item) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == item_id) else {
        // Removed while it uploaded: it still ends (`TaskCompleted`), which starts the next queued task.
        return crate::tasks::task_completed(cx);
    };
    // The progress stays for the task list's transfer columns; only a working task shows it as progress.
    item.upload_cancel = None;
    let mut result = result;
    // `ThreadDoWork`: an upload that should have given a URL and gave none fails ("URL is empty.").
    if url_missing(cancelled, &result) {
        result.errors.push(sharex_l10n::tr(sharex_l10n::main::UploadTask_ThreadDoWork_URL_is_empty_).to_string());
    }
    let url = result.best_url().to_string();
    if cancelled {
        item.status = TaskStatus::Stopped;
    } else {
        item.url = (!result.url.is_empty()).then(|| result.url.clone());
        item.thumbnail_url = (!result.thumbnail_url.is_empty()).then(|| result.thumbnail_url.clone());
        item.deletion_url = (!result.deletion_url.is_empty()).then(|| result.deletion_url.clone());
        item.shortened_url = (!result.shortened_url.is_empty()).then(|| result.shortened_url.clone());
        item.upload_result = Some(result.clone());
        if result.is_error() {
            item.status = TaskStatus::Failed;
            item.error = Some(result.errors_text());
            // Never the full report: it holds the request URL (a shortener's `?key=`), response headers and body.
            let summary = if result.error_title.is_empty() {
                sharex_uploaders::http::log_line(result.errors.first().map(String::as_str).unwrap_or_default())
            } else {
                result.error_title.clone()
            };
            log::warn!("upload failed: {summary}");
        } else {
            item.status = TaskStatus::Completed;
        }
    }
    // The task's file is only deleted after a successful upload, the same condition the after upload jobs use.
    let succeeded = upload_succeeded(cancelled, &result, &url);
    let item = item.clone();
    crate::tasks::task_completed(cx);
    delete_captured_file(delete_file.as_ref(), item.file_path.as_deref(), succeeded);
    if cancelled {
        crate::tasks::release_image(item_id, cx);
        crate::main_window::refresh(cx);
        return;
    }
    // `ThreadDoWork` runs `DoAfterUploadJobs` only for a result that expects a URL: not for a cancelled upload, a
    // shared URL, or one `IsUploadAllowed` refused.
    if runs_after_upload_jobs(cancelled, &result, &url, job) {
        if after.contains(AfterUploadTasks::CopyURLToClipboard) {
            let text = if advanced.clipboard_content_format.is_empty() { url.clone() } else { parse_upload_info(&advanced.clipboard_content_format, &item, &result, elapsed) };
            if !text.is_empty() {
                crate::tasks::log_copy_failure(crate::tasks::copy_text(&text));
            }
        }
        if after.contains(AfterUploadTasks::OpenURL) {
            let target = if advanced.open_url_format.is_empty() { url.clone() } else { parse_upload_info(&advanced.open_url_format, &item, &result, elapsed) };
            if !target.is_empty() {
                sharex_core::shell::open_url(&target);
            }
        }
        // `TaskHelpers.OpenQRCode(Info.Result.ToString())`: the QR code window with the URL.
        if after.contains(AfterUploadTasks::ShowQRCode) {
            crate::qr_code_window::show(crate::qr_code_window::Start::Text(url.clone()), cx);
        }
    }
    let kind = crate::tasks::history_kind(item.data_kind);
    crate::tasks::add_to_history_with_tags(&item, kind, &host, &metadata, &route_tags, cx);
    if result.is_error() {
        // The uploader's error title ("{0} error"), else the first error, as before the title was kept apart.
        let error = if result.error_title.is_empty() { result.errors.first().cloned().unwrap_or_default() } else { result.error_title.clone() };
        crate::sound::play_general(NotificationSound::Error, &general);
        crate::main_window::show_message(&error, cx);
        crate::notification::show_task_error(&general, &error, cx);
    } else if job != TaskJob::ShareURL {
        // `hasResult`: a URL, or the file the task holds.
        let has_result = !url.is_empty() || item.file_path.is_some();
        if has_result {
            crate::sound::play_general(NotificationSound::TaskCompleted, &general);
        }
        // `hasResult || task.Image != null`, the condition around both the toast and the window in C#.
        let has_image = item.data_kind == DataKind::Image && item.image.is_some();
        show_completed(
            cx,
            shows_after_upload_window(after, job, has_result || has_image),
            |cx| notify_upload_done(&item, &result, elapsed, &advanced, &general, cx),
            |cx| crate::after_upload_window::show(item.clone(), Some(elapsed), advanced.auto_close_after_upload_form, cx),
        );
    }
    crate::tasks::release_image(item_id, cx);
    crate::main_window::refresh(cx);
}

/// Whether a finished task opens the After upload window: it has a result or an image, the task's "Show After upload
/// window" is on and the task uploads. The toast settings (`ShowToastNotificationAfterTaskCompleted`,
/// `DisableNotificationsOnFullscreen`) play no part (D119).
fn shows_after_upload_window(after: AfterUploadTasks, job: TaskJob, has_result_or_image: bool) -> bool {
    has_result_or_image && after.contains(AfterUploadTasks::ShowAfterUploadWindow) && uploads(job)
}

/// What a completed upload shows, in order: the toast (which decides for itself whether to show), then, when `window`
/// is set, the After upload window.
fn show_completed<C>(cx: &mut C, window: bool, toast: impl FnOnce(&mut C) -> bool, after_upload_window: impl FnOnce(&mut C)) {
    toast(cx);
    if window {
        after_upload_window(cx);
    }
}

/// The notification of a finished upload (`TaskManager.Task_TaskCompleted`): the URL, or the file path when there is
/// none, after `BalloonTipContentFormat`, with the image when one was captured or downloaded. Returns whether it was
/// shown.
fn notify_upload_done(
    item: &TaskItem,
    result: &UploadResult,
    elapsed: u128,
    advanced: &sharex_core::settings::TaskSettingsAdvanced,
    general: &sharex_core::settings::task::TaskSettingsGeneral,
    cx: &mut App,
) -> bool {
    let mut text = result.best_url().to_string();
    if text.is_empty() {
        text = item.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    }
    if !text.is_empty() && !advanced.balloon_tip_content_format.is_empty() {
        text = parse_upload_info(&advanced.balloon_tip_content_format, item, result, elapsed);
    }
    let image = (item.data_kind == DataKind::Image).then(|| item.image.clone()).flatten();
    let notification = crate::notification::TaskResult { text, url: Some(result.best_url().to_string()), file_path: item.file_path.clone(), image };
    crate::notification::show_task_completed(general, notification, cx)
}

/// `TaskManager.StopAllTasks`: stops the running uploads. A preparing or working task is stopping until its upload
/// returns (`WorkerTask.Stop`), so it no longer counts in the upload percentage.
pub fn stop_all(cx: &mut App) {
    let ids: Vec<u64> = AppState::get(cx).tasks.iter().map(|t| t.id).collect();
    stop(&ids, cx);
}

/// `WorkerTask.Stop` for the tasks `ids`: their uploads are told to stop.
pub fn stop(ids: &[u64], cx: &mut App) {
    let mut stopping = false;
    let mut queued = Vec::new();
    for t in AppState::get_mut(cx).tasks.iter_mut().filter(|t| ids.contains(&t.id) && crate::tasks::is_busy(t.status)) {
        // A task whose upload hasn't begun has no flag yet: what it waits for finds this one ([`still_wanted`]).
        t.upload_cancel.get_or_insert_with(Default::default).store(true, std::sync::atomic::Ordering::Relaxed);
        if t.status == TaskStatus::InQueue {
            queued.push(t.id);
        } else {
            t.status = TaskStatus::Stopping;
            stopping = true;
        }
    }
    // A queued task ends at once (`Stop` calls `OnTaskCompleted` for `InQueue`); the queue drops it.
    for id in queued {
        stop_before_upload(id, cx);
    }
    if stopping {
        crate::main_window::refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The After upload window depends only on its own setting: not on the toast being on, nor on a full screen
    /// application suppressing it (C# nests the window inside the toast's condition). Runs the
    /// dispatch `finish` uses, so nesting the window in the toast again fails it, and checks the order.
    #[test]
    fn the_after_upload_window_ignores_the_toast_settings() {
        for toast_on in [false, true] {
            for suppress_on_fullscreen in [false, true] {
                for fullscreen_in_front in [false, true] {
                    for window_on in [false, true] {
                        let general = sharex_core::settings::task::TaskSettingsGeneral {
                            show_toast_notification_after_task_completed: toast_on,
                            disable_notifications_on_fullscreen: suppress_on_fullscreen,
                            ..Default::default()
                        };
                        let after = if window_on { AfterUploadTasks::ShowAfterUploadWindow } else { AfterUploadTasks::None };
                        let mut shown: Vec<&str> = Vec::new();
                        show_completed(
                            &mut shown,
                            shows_after_upload_window(after, TaskJob::FileUpload, true),
                            |shown| {
                                let toast = crate::notification::completed_toast_allowed(&general, || fullscreen_in_front);
                                if toast {
                                    shown.push("toast");
                                }
                                toast
                            },
                            |shown| shown.push("window"),
                        );
                        let toast = toast_on && !(suppress_on_fullscreen && fullscreen_in_front);
                        let expected: Vec<&str> = [toast.then_some("toast"), window_on.then_some("window")].into_iter().flatten().collect();
                        let label = format!("toast {toast_on}, suppress {suppress_on_fullscreen}, fullscreen {fullscreen_in_front}, window {window_on}");
                        assert_eq!(shown, expected, "{label}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_after_upload_window_needs_an_upload_and_a_result_or_an_image() {
        let on = AfterUploadTasks::ShowAfterUploadWindow;
        assert!(shows_after_upload_window(on, TaskJob::FileUpload, true));
        // A task with nothing to show (a text upload that was not saved, or one skipped in the Before upload window).
        assert!(!shows_after_upload_window(on, TaskJob::FileUpload, false));
        // A task that does not upload.
        assert!(!shows_after_upload_window(on, TaskJob::Download, true));
        assert!(!shows_after_upload_window(AfterUploadTasks::None, TaskJob::FileUpload, true));
    }

    #[test]
    fn the_clipboard_is_cleared_before_the_jobs_that_copy_to_it() {
        // A capture and a file upload with its file jobs clear it before those jobs; the rest as the upload starts.
        let mut task = TaskSettings::default();
        task.advanced_settings.get_or_insert_default().use_after_capture_tasks_during_file_upload = false;
        assert!(cleared_before_jobs(TaskJob::Job, &task));
        for job in [TaskJob::FileUpload, TaskJob::TextUpload, TaskJob::DownloadUpload, TaskJob::ShortenURL, TaskJob::ShareURL] {
            assert!(!cleared_before_jobs(job, &task), "{job:?}");
        }
        task.advanced_settings.get_or_insert_default().use_after_capture_tasks_during_file_upload = true;
        assert!(cleared_before_jobs(TaskJob::FileUpload, &task));
        assert!(!cleared_before_jobs(TaskJob::TextUpload, &task));
    }

    #[test]
    fn the_upload_limit_leaves_room_for_what_it_allows() {
        // 0 is no limit; otherwise what the running tasks leave of it, none once they fill it.
        assert_eq!(free_slots(0, 7), usize::MAX);
        assert_eq!(free_slots(-1, 7), usize::MAX);
        assert_eq!(free_slots(3, 1), 2);
        assert_eq!(free_slots(3, 3), 0);
        assert_eq!(free_slots(2, 5), 0);
        // Queued, failed and done tasks don't count; preparing, working and stopping ones do.
        assert!(is_working(TaskStatus::Preparing) && is_working(TaskStatus::Working) && is_working(TaskStatus::Stopping));
        assert!(!is_working(TaskStatus::InQueue) && !is_working(TaskStatus::Completed) && !is_working(TaskStatus::Failed));
    }

    #[test]
    fn a_failed_upload_is_tried_again_up_to_the_retry_count() {
        use std::cell::Cell;
        // Fails twice, then succeeds: with two retries the third try's result is kept, a wait before each retry.
        let (tries, waits) = (Cell::new(0), Cell::new(0));
        let attempt = || {
            tries.set(tries.get() + 1);
            tries.get() >= 3
        };
        let ok = with_retries(2, || false, |ok: &bool| !*ok, || waits.set(waits.get() + 1), attempt);
        assert!(ok);
        assert_eq!((tries.get(), waits.get()), (3, 2));
        // One retry is not enough: the second failure is the result.
        tries.set(0);
        let ok = with_retries(1, || false, |ok: &bool| !*ok, || {}, || {
            tries.set(tries.get() + 1);
            false
        });
        assert!(!ok);
        assert_eq!(tries.get(), 2);
        // A success, or a stopped task, is not tried again.
        tries.set(0);
        let _ = with_retries(5, || false, |ok: &bool| !*ok, || {}, || {
            tries.set(tries.get() + 1);
            true
        });
        assert_eq!(tries.get(), 1);
        tries.set(0);
        let _ = with_retries(5, || true, |ok: &bool| !*ok, || {}, || {
            tries.set(tries.get() + 1);
            false
        });
        assert_eq!(tries.get(), 1);
        assert_eq!((retry_count(-1), retry_count(0), retry_count(3)), (0, 0, 3));
    }

    #[test]
    fn a_shared_url_keeps_the_share_service_error_title() {
        // A share-only task starts from an empty result, so the notification shows the service's "{0} error" title.
        let mut result = UploadResult { url: "https://u".into(), ..Default::default() };
        add_errors(&mut result, UploadResult { errors: vec!["denied".into()], error_title: "Twitter error".into(), ..Default::default() });
        assert_eq!((result.errors.as_slice(), result.error_title.as_str()), (&["denied".to_string()][..], "Twitter error"));
        // An upload's own title stays.
        add_errors(&mut result, UploadResult { errors: vec!["again".into()], error_title: "Other error".into(), ..Default::default() });
        assert_eq!(result.error_title, "Twitter error");
        assert_eq!(result.errors.len(), 2);
    }

    /// Only the legacy selection (`FTPSelected*`) that an unmigrated built-in FTP destination reads; which instance a
    /// migrated hotkey uploads to is decided by its route overrides (see the migration tests), not here.
    #[test]
    fn config_for_applies_a_task_ftp_override_to_the_legacy_selection() {
        let config = UploadersConfig { ftp_account_list: vec![Default::default(), Default::default(), Default::default()], ftp_selected_image: 2, ..Default::default() };
        let mut task = TaskSettings::default();
        // Not overriding: the legacy choices stay.
        assert_eq!(config_for(&task, &config).ftp_selected_image, 2);
        task.override_ftp = true;
        task.ftp_index = 1;
        let c = config_for(&task, &config);
        assert_eq!((c.ftp_selected_image, c.ftp_selected_text, c.ftp_selected_file), (1, 1, 1));
        task.ftp_index = 7;
        let c = config_for(&task, &config);
        assert_eq!((c.ftp_selected_image, c.ftp_selected_text, c.ftp_selected_file), (0, 0, 0));
        // No accounts: nothing to select.
        assert_eq!(config_for(&task, &UploadersConfig::default()).ftp_selected_image, 0);
    }

    /// #1761: `WorkerTask.CreateTaskReferenceHelper` hands the task's `AdvancedSettings.TextFormat` to the text uploaders.
    #[test]
    fn config_for_hands_over_the_task_text_format() {
        let config = UploadersConfig::default();
        assert_eq!(config_for(&TaskSettings::default(), &config).task_text_format, "text");
        let mut task = TaskSettings::default();
        let mut advanced = task.advanced();
        advanced.text_format = "csharp".into();
        task.advanced_settings = Some(advanced);
        assert_eq!(config_for(&task, &config).task_text_format, "csharp");
    }

    #[test]
    fn config_for_applies_custom_uploader_override_with_zero_fallback() {
        let config = UploadersConfig {
            custom_uploaders_list: vec![Default::default(), Default::default(), Default::default()],
            custom_image_uploader_selected: 2,
            custom_text_uploader_selected: 1,
            custom_file_uploader_selected: 2,
            custom_url_shortener_selected: 1,
            custom_url_sharing_service_selected: 2,
            ..Default::default()
        };
        let custom_fields = |c: &UploadersConfig| {
            (
                c.custom_image_uploader_selected,
                c.custom_text_uploader_selected,
                c.custom_file_uploader_selected,
                c.custom_url_shortener_selected,
                c.custom_url_sharing_service_selected,
            )
        };

        // Override disabled: existing selections stay unchanged.
        let off = TaskSettings { override_custom_uploader: false, custom_uploader_index: 1, ..Default::default() };
        assert_eq!(custom_fields(&config_for(&off, &config)), (2, 1, 2, 1, 2));

        // Empty list: existing selections stay unchanged.
        let empty = UploadersConfig {
            custom_image_uploader_selected: 2,
            custom_text_uploader_selected: 1,
            custom_file_uploader_selected: 2,
            custom_url_shortener_selected: 1,
            custom_url_sharing_service_selected: 2,
            ..Default::default()
        };
        let on = TaskSettings { override_custom_uploader: true, custom_uploader_index: 1, ..Default::default() };
        assert_eq!(custom_fields(&config_for(&on, &empty)), (2, 1, 2, 1, 2));

        // In-range index: sets all 5 custom uploader selections.
        assert_eq!(custom_fields(&config_for(&on, &config)), (1, 1, 1, 1, 1));

        // Out-of-range negative and high indices fall back to 0 (not len - 1).
        for bad in [-1, 3, 99] {
            let t = TaskSettings { override_custom_uploader: true, custom_uploader_index: bad, ..Default::default() };
            assert_eq!(custom_fields(&config_for(&t, &config)), (0, 0, 0, 0, 0), "index {bad}");
        }
    }

    #[test]
    fn config_for_applies_ftp_override_with_zero_fallback_across_all_fields() {
        let config = UploadersConfig {
            ftp_account_list: vec![Default::default(), Default::default(), Default::default()],
            ftp_selected_image: 2,
            ftp_selected_text: 1,
            ftp_selected_file: 2,
            ..Default::default()
        };
        let ftp_fields = |c: &UploadersConfig| (c.ftp_selected_image, c.ftp_selected_text, c.ftp_selected_file);

        // Override disabled: existing selections stay unchanged.
        let off = TaskSettings { override_ftp: false, ftp_index: 1, ..Default::default() };
        assert_eq!(ftp_fields(&config_for(&off, &config)), (2, 1, 2));

        // Empty list: existing selections stay unchanged.
        let empty = UploadersConfig { ftp_selected_image: 2, ftp_selected_text: 1, ftp_selected_file: 2, ..Default::default() };
        let on = TaskSettings { override_ftp: true, ftp_index: 1, ..Default::default() };
        assert_eq!(ftp_fields(&config_for(&on, &empty)), (2, 1, 2));

        // Valid index: sets all 3 FTP selections.
        assert_eq!(ftp_fields(&config_for(&on, &config)), (1, 1, 1));

        // Out-of-range negative and high indices fall back to 0.
        for bad in [-1, 3, 7] {
            let t = TaskSettings { override_ftp: true, ftp_index: bad, ..Default::default() };
            assert_eq!(ftp_fields(&config_for(&t, &config)), (0, 0, 0), "index {bad}");
        }
    }

    fn oauth_token(access: &str, refresh: &str) -> sharex_uploaders::oauth::OAuth2Token {
        sharex_uploaders::oauth::OAuth2Token { access_token: access.into(), refresh_token: refresh.into(), expires_in: 3600, ..Default::default() }
    }

    fn box_account(token: Option<sharex_uploaders::oauth::OAuth2Token>) -> Option<sharex_uploaders::oauth::OAuth2Info> {
        Some(sharex_uploaders::oauth::OAuth2Info { token, ..sharex_uploaders::oauth::OAuth2Info::new("box-cid", "box-sec") })
    }

    /// #1799: a retry starts from the token the failed attempt refreshed (Box takes each refresh token once), and the
    /// task ends with one refresh to store: from the token the task started with to the last one.
    #[test]
    fn note_refreshed_oauth_feeds_the_retry_and_merges_attempts() {
        use sharex_uploaders::oauth::{OAuthAccount, RefreshedOAuth};
        let mut config = UploadersConfig { box_oauth2_info: box_account(Some(oauth_token("t1", "r1"))), ..Default::default() };
        let mut refreshed = None;
        let first = RefreshedOAuth { account: OAuthAccount::Box, initial_token: Some(oauth_token("t1", "r1")), token: oauth_token("t2", "r2") };
        note_refreshed_oauth(&mut refreshed, &mut config, &first);
        assert_eq!(config.box_oauth2_info.as_ref().unwrap().token, Some(oauth_token("t2", "r2")));
        let second = RefreshedOAuth { account: OAuthAccount::Box, initial_token: Some(oauth_token("t2", "r2")), token: oauth_token("t3", "r3") };
        note_refreshed_oauth(&mut refreshed, &mut config, &second);
        let merged = refreshed.unwrap();
        assert_eq!((merged.initial_token, merged.token), (Some(oauth_token("t1", "r1")), oauth_token("t3", "r3")));
    }

    /// #1799: the app stores the refreshed token and saves `UploadersConfig.json`, unless the account was signed out
    /// (or signed in again) during the upload.
    #[test]
    fn store_refreshed_oauth_saves_unless_the_account_changed_meanwhile() {
        use sharex_uploaders::oauth::{OAuthAccount, RefreshedOAuth};
        let dir = sharex_test_support::temp_dir("app-refreshed-oauth");
        let paths = sharex_core::AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false };
        let mut state = AppState::load(paths.clone());
        let file = paths.uploaders_config_file_for(&state.config);
        let refreshed = RefreshedOAuth { account: OAuthAccount::Box, initial_token: Some(oauth_token("t1", "r1")), token: oauth_token("t2", "r2") };

        // Signed out during the upload: nothing stored, nothing saved.
        state.uploaders.box_oauth2_info = box_account(None);
        assert!(!store_refreshed_oauth(&mut state, &refreshed));
        assert!(!file.exists());

        state.uploaders.box_oauth2_info = box_account(Some(oauth_token("t1", "r1")));
        assert!(store_refreshed_oauth(&mut state, &refreshed));
        assert_eq!(state.uploaders.box_oauth2_info.as_ref().unwrap().token, Some(oauth_token("t2", "r2")));
        let saved = UploadersConfig::load(&file, None);
        let token = saved.box_oauth2_info.and_then(|i| i.token).unwrap();
        assert_eq!((token.access_token.as_str(), token.refresh_token.as_str()), ("t2", "r2"));
    }

    #[test]
    fn final_route_prefers_the_destination_that_received_the_file() {
        use sharex_uploaders::{RouteResolution, RouteSource, RouteTarget};
        let routed_tags = vec![("RouteSource".to_string(), "default".to_string())];
        // Nothing was sent (refused or broken route): keep the pre-upload snapshot.
        let (host, tags) = final_route(None, "Routed".into(), routed_tags.clone());
        assert_eq!((host.as_str(), tags), ("Routed", routed_tags.clone()));
        // A picker swap: the chosen instance's name and a picker source.
        let res = RouteResolution {
            target: RouteTarget::Instance { id: "i2".into(), name: "Chosen".into(), uploader: "AmazonS3".into() },
            source: RouteSource::ExplicitOverride,
            rule_description: String::new(),
            route_name: Some("Images".into()),
            instance_id: Some("i2".into()),
        };
        let (host, tags) = final_route(Some(&res), "Routed".into(), routed_tags);
        assert_eq!(host, "Chosen");
        assert!(tags.contains(&("RouteSource".to_string(), "picker".to_string())));
        assert!(tags.contains(&("RouteInstanceId".to_string(), "i2".to_string())));
    }

    /// A real file, like a saved screenshot.
    fn temp_file(name: &str) -> PathBuf {
        let dir = sharex_test_support::temp_dir("upload");
        let file = dir.join(name);
        std::fs::write(&file, b"png").unwrap();
        file
    }

    /// A task with a file, like one that saved a screenshot.
    fn task_item(file_path: Option<PathBuf>) -> TaskItem {
        TaskItem::new(1, file_path.as_ref().map(sharex_core::files::file_name).unwrap_or_default(), file_path, DataKind::Image, TaskStatus::Completed, None)
    }

    #[test]
    fn only_the_capture_job_deletes_its_file() {
        let mut task = TaskSettings::default();
        task.after_capture_job = AfterCaptureTasks::DeleteFile;
        // Only the capture's own file is deleted; uploads of files the user picked keep them (issue #135).
        assert!(deletes_file_after_upload(TaskJob::Job, &task));
        assert!(!deletes_file_after_upload(TaskJob::FileUpload, &task));
        assert!(!deletes_file_after_upload(TaskJob::TextUpload, &task));
        assert!(!deletes_file_after_upload(TaskJob::ShortenURL, &task));
        // A downloaded file is not the capture's own file either.
        assert!(!deletes_file_after_upload(TaskJob::Download, &task));
        assert!(!deletes_file_after_upload(TaskJob::DownloadUpload, &task));
    }

    #[test]
    fn a_download_that_uploads_is_downloaded_then_checked_like_other_data() {
        use crate::before_upload_window::DataType;
        let download = |upload| Payload::Download { url: "https://example.com/a.png".into(), path: PathBuf::from("a.png"), kind: DataKind::Image, upload };
        assert!(downloads_first(&download(true)));
        assert!(!downloads_first(&download(false)));
        assert!(!downloads_first(&Payload::Data(DataKind::File, UploadData::from(Vec::new()))));
        // Once downloaded it is data, which the Before upload window shows; a download that only saves, or failed, is not.
        assert_eq!(before_upload_data(&Payload::Data(DataKind::File, UploadData::from(Vec::new()))), Some(DataType::File));
        assert_eq!(before_upload_data(&Payload::Data(DataKind::Image, UploadData::from(Vec::new()))), Some(DataType::Image));
        assert_eq!(before_upload_data(&download(false)), None);
        assert_eq!(before_upload_data(&Payload::DownloadFailed("404".into())), None);
    }

    #[test]
    fn a_failed_download_fails_the_task_with_its_error() {
        let result = download_failed("Response status code does not indicate success: 404 (Not Found).", false);
        assert!(result.is_error());
        assert!(result.errors[0].contains("404 (Not Found)"), "{:?}", result.errors);
        assert!(!upload_succeeded(false, &result, result.best_url()));
        // A download the user stopped is not an error.
        assert!(!download_failed("cancelled", true).is_error());
    }

    #[test]
    fn a_download_only_task_succeeds_without_a_url_and_runs_no_after_upload_jobs() {
        // `DownloadFromURL(upload: false)` ends with `IsURLExpected = false`, so the task completes without a URL.
        let result = UploadResult { is_url_expected: false, ..Default::default() };
        assert!(upload_succeeded(false, &result, result.best_url()));
        assert!(!upload_succeeded(true, &result, result.best_url()));
        // `DoAfterUploadJobs` and the After upload window are for tasks that upload.
        assert!(!uploads(TaskJob::Download));
        for job in [TaskJob::Job, TaskJob::FileUpload, TaskJob::DataUpload, TaskJob::TextUpload, TaskJob::DownloadUpload, TaskJob::ShortenURL, TaskJob::ShareURL] {
            assert!(uploads(job), "{job:?}");
        }
    }

    #[test]
    fn a_cancelled_before_upload_completes_without_a_url() {
        // `cancelUpload`: `IsURLExpected = false`, so the task completes (and runs no after upload job that needs a URL).
        let result = skipped_upload_result();
        assert!(!result.is_error());
        assert!(upload_succeeded(false, &result, result.best_url()));
        assert!(result.best_url().is_empty());
    }

    #[test]
    fn the_delete_file_task_needs_the_flag() {
        let task = TaskSettings::default();
        assert!(!deletes_file_after_upload(TaskJob::Job, &task));
    }

    #[test]
    fn the_upload_must_succeed_for_the_file_to_be_deleted() {
        let url = "https://example.com/shot.png";
        let ok = UploadResult { url: url.into(), ..Default::default() };
        assert!(upload_succeeded(false, &ok, url));
        // An error keeps the file.
        let failed = UploadResult::error("upload failed");
        assert!(failed.is_error());
        assert!(!upload_succeeded(false, &failed, ""));
        // A stopped upload keeps the file.
        assert!(!upload_succeeded(true, &ok, url));
        // An empty URL with no errors keeps the file: the delete uses the condition of the after upload jobs.
        let no_url = UploadResult::default();
        assert!(!no_url.is_error());
        assert!(!upload_succeeded(false, &no_url, ""));
        // An upload that never promised a URL can still delete.
        let not_expected = UploadResult { is_url_expected: false, ..Default::default() };
        assert!(upload_succeeded(false, &not_expected, ""));
    }

    #[test]
    fn a_successful_upload_deletes_the_file() {
        let file = temp_file("shot.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        let succeeded = upload_succeeded(false, &UploadResult { url: "https://example.com/shot.png".into(), ..Default::default() }, "https://example.com/shot.png");
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), succeeded), FileDelete::Deleted);
        assert!(!file.exists());
        // A task that saved nothing has no file to delete.
        assert_eq!(delete_captured_file(None, None, true), FileDelete::Nothing);
    }

    #[test]
    fn a_failed_upload_keeps_the_file() {
        let file = temp_file("kept-failed.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        let succeeded = upload_succeeded(false, &UploadResult::error("upload failed"), "");
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), succeeded), FileDelete::UploadNotSucceeded);
        assert!(file.exists());
    }

    #[test]
    fn a_cancelled_upload_keeps_the_file() {
        let file = temp_file("kept-cancelled.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        let succeeded = upload_succeeded(true, &UploadResult { url: "https://example.com/shot.png".into(), ..Default::default() }, "https://example.com/shot.png");
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), succeeded), FileDelete::UploadNotSucceeded);
        assert!(file.exists());
    }

    #[test]
    fn an_upload_without_a_url_keeps_the_file() {
        let file = temp_file("kept-no-url.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        let succeeded = upload_succeeded(false, &UploadResult::default(), "");
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), succeeded), FileDelete::UploadNotSucceeded);
        assert!(file.exists());
    }

    #[test]
    fn a_save_dialog_path_is_never_deleted() {
        // The Save with dialog prompt suggests the auto-saved file's name, so the user may save anywhere: the
        // captured file is never removed once the task's path is the dialog's choice.
        let saved = temp_file("dialog-saved.png");
        let dialog = temp_file("dialog-chosen.png");
        let captured = CapturedFile::capture(saved.clone()).unwrap();
        assert_eq!(delete_captured_file(Some(&captured), Some(dialog.as_path()), true), FileDelete::SavedByUser);
        // Both the auto-saved file and the dialog's file are kept.
        assert!(saved.exists());
        assert!(dialog.exists());
    }

    #[test]
    fn a_file_the_dialog_saved_over_is_kept() {
        // Saving over the very file the upload would delete: the dialog rewrites the same bytes over the same
        // path, so only the modified time moves — the fingerprint no longer matches and the file is kept.
        let file = temp_file("dialog-over.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        let f = std::fs::File::options().write(true).open(&file).unwrap();
        f.set_times(std::fs::FileTimes::new().set_modified(SystemTime::now() + Duration::from_secs(3600))).unwrap();
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), true), FileDelete::Changed);
        assert!(file.exists());
    }

    #[test]
    fn a_file_changed_by_another_task_is_kept() {
        // Another task overwrites the file after the upload started: the length no longer matches.
        let file = temp_file("replaced.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        std::fs::write(&file, b"another task wrote different bytes").unwrap();
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), true), FileDelete::Changed);
        assert!(file.exists());
    }

    #[test]
    fn a_file_that_is_already_gone_is_kept() {
        let file = temp_file("gone.png");
        let captured = CapturedFile::capture(file.clone()).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(delete_captured_file(Some(&captured), Some(file.as_path()), true), FileDelete::Missing);
        assert!(!file.exists());
    }

    #[test]
    fn a_file_upload_keeps_the_users_file() {
        // What `start` captures for a FileUpload job: the gate says no (issue #135), so the user's file is
        // never up for deletion.
        let mut task = TaskSettings::default();
        task.after_capture_job = AfterCaptureTasks::DeleteFile;
        let user_file = temp_file("user.png");
        let delete_file = if deletes_file_after_upload(TaskJob::FileUpload, &task) { Some(user_file.clone()).and_then(CapturedFile::capture) } else { None };
        assert_eq!(delete_captured_file(delete_file.as_ref(), Some(user_file.as_path()), true), FileDelete::Nothing);
        assert!(user_file.exists());
    }

    #[test]
    fn after_the_delete_the_history_record_still_holds_the_path() {
        // `finish` deletes the captured file, never the task's own record: the history item keeps the path of
        // the deleted file, like the legacy `Info.FilePath`.
        let file = temp_file("history.png");
        let item = task_item(Some(file.clone()));
        let captured = CapturedFile::capture(file.clone()).unwrap();
        assert_eq!(delete_captured_file(Some(&captured), item.file_path.as_deref(), true), FileDelete::Deleted);
        assert!(!file.exists());
        assert_eq!(item.file_path.as_deref(), Some(file.as_path()));
    }

    use serde_json::Value;

    #[test]
    fn an_upload_that_expected_a_url_and_got_none_fails() {
        let expected = UploadResult { is_url_expected: true, ..Default::default() };
        assert!(url_missing(false, &expected));
        // Stopped, already failing, with a URL, or not expecting one (a shared folder copy): nothing added.
        assert!(!url_missing(true, &expected));
        assert!(!url_missing(false, &UploadResult { errors: vec!["x".into()], ..expected.clone() }));
        assert!(!url_missing(false, &UploadResult { url: "https://a".into(), ..expected.clone() }));
        assert!(!url_missing(false, &UploadResult { is_url_expected: false, ..Default::default() }));
    }

    #[test]
    fn job_proxy_reads_the_settings() {
        // As the settings window saves them (the method is the enum's name) and legacy files carry them.
        let config: ApplicationConfig =
            serde_json::from_str(r#"{"ProxySettings":{"ProxyMethod":"Manual","Host":"proxy.local","Port":8080,"Username":"user","Password":"pass"}}"#).unwrap();
        let settings = job_proxy(&config).unwrap();
        assert_eq!(settings.method, "Manual");
        assert_eq!(settings.host, "proxy.local");
        assert_eq!(settings.port, 8080);
        assert_eq!(settings.username, "user");
        assert_eq!(settings.password, "pass");
        assert_eq!(settings.url_for("https://example.com/x").as_deref(), Some("http://user:pass@proxy.local:8080"));
    }

    #[test]
    fn job_proxy_follows_the_settings_window_writes() {
        let mut config = ApplicationConfig::default();
        config.set_other("ProxySettings.ProxyMethod", Value::String("Manual".into()));
        config.set_other("ProxySettings.Host", Value::String("proxy.local".into()));
        config.set_other("ProxySettings.Port", Value::from(3128));
        assert_eq!(job_proxy(&config).unwrap().url_for("https://example.com/x").as_deref(), Some("http://proxy.local:3128"));
    }

    #[test]
    fn job_proxy_without_settings_sends_direct() {
        // A first run carries no ProxySettings at all: the method defaults to Manual, whose empty
        // host is not a valid proxy, so every request goes direct.
        let settings = job_proxy(&ApplicationConfig::default()).unwrap();
        assert_eq!(settings.method, "");
        assert_eq!(settings.url_for("https://example.com/x"), None);
    }

    fn data_payload() -> Payload {
        Payload::Data(DataKind::File, UploadData::from(Vec::new()))
    }

    fn download_payload(upload: bool) -> Payload {
        Payload::Download { url: "https://example.com/a.png".into(), path: PathBuf::from("a.png"), kind: DataKind::Image, upload }
    }

    /// Every job that reaches `upload::start` except a download-only task.
    fn upload_jobs() -> [TaskJob; 7] {
        [TaskJob::Job, TaskJob::DataUpload, TaskJob::FileUpload, TaskJob::TextUpload, TaskJob::ShortenURL, TaskJob::ShareURL, TaskJob::DownloadUpload]
    }

    #[test]
    fn a_disabled_upload_sends_no_request() {
        let data = data_payload();
        for job in upload_jobs() {
            // The setting refuses before `begin`, the only place a request is built.
            assert_eq!(upload_gate(job, &data, false, true), UploadGate::Refused(UploadRefusal::Setting), "{job:?}");
            // The system policy wins when both are on, and also sends nothing.
            assert_eq!(upload_gate(job, &data, true, true), UploadGate::Refused(UploadRefusal::SystemPolicy), "{job:?}");
            assert_eq!(upload_gate(job, &data, true, false), UploadGate::Refused(UploadRefusal::SystemPolicy), "{job:?}");
            assert_eq!(upload_gate(job, &data, false, false), UploadGate::Proceed, "{job:?}");
        }
        // A download that uploads is saved first. The refusal is decided when the bytes come back as data.
        let pending = download_payload(true);
        assert_eq!(upload_gate(TaskJob::DownloadUpload, &pending, false, true), UploadGate::DownloadFirst);
        assert_eq!(upload_gate(TaskJob::DownloadUpload, &data, false, true), UploadGate::Refused(UploadRefusal::Setting));
        // A download-only task is not an upload job: it still downloads, and neither flag asks.
        assert_eq!(upload_gate(TaskJob::Download, &download_payload(false), true, true), UploadGate::Proceed);
        assert!(!uploads(TaskJob::Download));
    }

    #[test]
    fn a_refused_upload_expects_no_url_and_runs_no_after_upload_work() {
        let result = refused_upload_result();
        assert!(!result.is_error());
        assert!(!result.is_url_expected);
        assert!(result.url.is_empty());
        assert!(result.errors.is_empty());
        assert!(result.best_url().is_empty());
        let url = result.best_url();
        for job in upload_jobs() {
            // Not an error: the task completes. After-upload jobs still do not run, because no URL was expected.
            assert!(upload_succeeded(false, &result, url), "{job:?}");
            assert!(!runs_after_upload_jobs(false, &result, url, job), "{job:?}");
            // `info.IsUploadJob` stays true for a refused upload, so the After upload window opens as in C#.
            assert!(shows_after_upload_window(AfterUploadTasks::ShowAfterUploadWindow, job, true), "{job:?}");
        }
    }

    #[test]
    fn either_disable_upload_flag_takes_the_upload_offer_away() {
        assert!(upload_offered(false, false));
        for (system, setting) in [(true, false), (false, true), (true, true)] {
            assert!(!upload_offered(system, setting), "{system} {setting}");
        }
    }

    #[test]
    fn the_policy_and_the_setting_both_hide_the_upload_menus() {
        assert!(!menus_hide_uploads(false, false));
        // `SystemOptions.DisableUpload`, as in C#.
        assert!(menus_hide_uploads(true, false));
        // The Disable upload setting too, which C# leaves the menus showing for (D149).
        assert!(menus_hide_uploads(false, true));
        assert!(menus_hide_uploads(true, true));

        // Destination settings and Custom uploader settings follow `SystemOptions.DisableUpload` only, so they still
        // open while the user's Disable upload setting is on (#1536).
        assert!(uploader_settings_allowed(false, false));
        assert!(uploader_settings_allowed(false, true));
        assert!(!uploader_settings_allowed(true, false));
        assert!(!uploader_settings_allowed(true, true));
    }

    #[test]
    fn the_refusal_message_is_the_csharp_box() {
        use crate::message_box::{Buttons, Icon};
        let setting = refusal_message_box(UploadRefusal::Setting);
        assert_eq!(setting.text, "This feature will not work when \"DisableUpload\" option is enabled!");
        assert_eq!(setting.caption, "ShareX");
        assert_eq!(setting.buttons, Buttons::Ok);
        assert_eq!(setting.icon, Icon::Information);
        let policy = refusal_message_box(UploadRefusal::SystemPolicy);
        assert_eq!(policy.text, "Your system admin disabled the upload feature.");
        assert_eq!(policy.caption, "ShareX");
        assert_eq!(policy.buttons, Buttons::Ok);
        assert_eq!(policy.icon, Icon::Information);
        // The system policy's text stays the admin string even when the setting is also on.
        assert_eq!(upload_gate(TaskJob::FileUpload, &data_payload(), true, true), UploadGate::Refused(UploadRefusal::SystemPolicy));
    }
}
