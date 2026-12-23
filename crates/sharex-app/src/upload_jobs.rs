//! The upload jobs (`UploadManager`): uploading files and folders, the clipboard, text and URLs to shorten.

use sharex_core::files::file_name;
use crate::state::AppState;
use crate::tasks::TaskItem;
use crate::upload::Payload;
use gpui::{App, Global};
use sharex_core::settings::TaskSettings;
use sharex_core::task_helpers::{self, ExistingFile, TaskMetadata};
use sharex_core::{AfterCaptureTasks, TaskJob, TaskStatus};
use sharex_l10n::{main as m, tr};
use sharex_uploaders::{DataKind, UploadData};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The `TaskJob` of each upload entry point, as the legacy constructors set them: `CreateFileUploaderTask`,
/// `CreateTextUploaderTask`, `CreateURLShortenerTask`. Named so a test can pin them — the delete rules depend
/// on which job an upload is (issue #135 keeps `FileUpload`'s files).
const FILE_UPLOAD_JOB: TaskJob = TaskJob::FileUpload;
const TEXT_UPLOAD_JOB: TaskJob = TaskJob::TextUpload;
const SHORTEN_URL_JOB: TaskJob = TaskJob::ShortenURL;

/// `TaskHelpers.FindDataType`: images and text by the task's extension lists, everything else is a file.
pub fn find_data_type(path: &Path, task: &TaskSettings) -> DataKind {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let advanced = task.advanced();
    if advanced.image_extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
        DataKind::Image
    } else if advanced.text_extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
        DataKind::Text
    } else {
        DataKind::File
    }
}

/// Adds a task to the task list, in the queue.
fn add_task(file_name: String, file_path: Option<PathBuf>, kind: DataKind, image: Option<Arc<image::RgbaImage>>, cx: &mut App) -> u64 {
    let state = AppState::get_mut(cx);
    let id = state.alloc_task_id();
    state.tasks.push(TaskItem::new(id, file_name, file_path, kind, TaskStatus::InQueue, image));
    id
}

/// `WorkerTask.CreateFileUploaderTask`: uploads a file, named by the name pattern when `FileUploadUseNamePattern`.
pub fn upload_file(path: PathBuf, task: TaskSettings, cx: &mut App) {
    if path.is_dir() {
        // The folder is walked off the UI thread: it can hold thousands of files.
        let walking = cx.background_executor().spawn(async move {
            let mut files = Vec::new();
            collect_files(&path, &mut files);
            files
        });
        cx.spawn(async move |cx| {
            let files = walking.await;
            cx.update(|cx| upload_files(files, task, cx));
        })
        .detach();
        return;
    }
    if !path.is_file() {
        return;
    }
    // `CreateFileUploaderTask`: with `ProcessImagesDuringFileUpload`, an image file runs as a capture would
    // (`TaskJob.Job`), its after capture tasks and image settings and all, named as the file unless the name pattern is on.
    // Decoded off the UI thread; a file that doesn't decode is uploaded as a file.
    if task.advanced().process_images_during_file_upload && find_data_type(&path, &task) == DataKind::Image {
        let source = path.clone();
        let decoding = sharex_ui::large_stack::spawn_opt("file-upload-decode", move || sharex_tools::image_converter::load_image(&source));
        cx.spawn(async move |cx| {
            let image = decoding.await;
            cx.update(|cx| match image {
                Some(image) => {
                    let name = (!task.upload().file_upload_use_name_pattern).then(|| path.file_stem().map(|s| s.to_string_lossy().into_owned())).flatten();
                    crate::tasks::run_file_image_task(image, task, name, cx);
                }
                None => upload_file_unprocessed(path, task, cx),
            });
        })
        .detach();
        return;
    }
    upload_file_unprocessed(path, task, cx);
}

/// [`upload_file`] for a file that isn't processed as an image: the file jobs, then the upload.
fn upload_file_unprocessed(path: PathBuf, task: TaskSettings, cx: &mut App) {
    // `UseAfterCaptureTasksDuringFileUpload`: the file jobs (actions, copy, open folder, analyze, QR) first.
    if task.advanced().use_after_capture_tasks_during_file_upload {
        let original = path.clone();
        let kind = find_data_type(&path, &task);
        // Listed while they run, which can take minutes: it can be stopped, and `-AutoClose` waits for it.
        let id = add_task(file_name(&path), Some(path.clone()), kind, None, cx);
        if let Some(item) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == id) {
            item.status = TaskStatus::Working;
        }
        crate::main_window::refresh(cx);
        // `DoThreadJob` clears the clipboard before the file jobs, so a path they copy stays.
        crate::tasks::auto_clear_clipboard(&task);
        crate::tasks::file_upload_jobs(path, task.clone(), kind == DataKind::Image, cx, move |path, cx| {
            // Removed from the list or stopped meanwhile.
            if !crate::upload::still_wanted(id, cx) {
                return;
            }
            let Some(item) = AppState::get(cx).tasks.iter().find(|t| t.id == id).cloned() else { return };
            match path {
                Some(path) => upload_existing_file(path, Some(original), Some(id), task, cx),
                None => crate::tasks::stop_task(item, "an action's result file does not exist", cx),
            }
        });
        return;
    }
    upload_existing_file(path, None, None, task, cx);
}

/// The image of a file being uploaded, for its thumbnail in the task list, read as its content says (as the bytes
/// were before files were streamed): a file whose extension is not its format still shows.
pub(crate) fn thumbnail_image(path: &std::path::Path) -> Option<Arc<image::RgbaImage>> {
    let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    Some(Arc::new(reader.decode().ok()?.into_rgba8()))
}

/// The upload of a file that exists. `original` is the file an action replaced: the task keeps its name with the new
/// file's extension (`ChangeFileNameExtension`). `listed` is its row when it has one already.
fn upload_existing_file(path: PathBuf, original: Option<PathBuf>, listed: Option<u64>, task: TaskSettings, cx: &mut App) {
    let kind = find_data_type(&path, &task);
    let file_name = if task.upload().file_upload_use_name_pattern {
        let orig_name = file_name(&path);
        let state = AppState::get_mut(cx);
        let kept_ext = state.routes.extension_to_keep(&orig_name);
        let ext = (!kept_ext.is_empty()).then_some(kept_ext);
        task_helpers::get_file_name(&mut state.config, &task, ext.as_deref(), &TaskMetadata::default())
    } else {
        match original.filter(|o| *o != path) {
            Some(original) => {
                let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                original.file_name().map(|n| Path::new(n).with_extension(ext).to_string_lossy().into_owned()).unwrap_or_default()
            }
            None => file_name(&path),
        }
    };
    // Listed right away, so several files keep their order. The file is sent as it is read (a video can be gigabytes),
    // and only an image is loaded, off the UI thread, for its thumbnail.
    let row = listed.and_then(|id| AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == id));
    let id = match row {
        Some(item) => {
            item.file_name = file_name;
            item.file_path = Some(path.clone());
            item.data_kind = kind;
            item.status = TaskStatus::InQueue;
            item.id
        }
        None => add_task(file_name, Some(path.clone()), kind, None, cx),
    };
    let source = path.clone();
    let reading = sharex_ui::large_stack::spawn("file-upload-read", move || {
        let data = UploadData::from_file(&source)?;
        // Images get a thumbnail in the task list. It is read from the file there, except an image under an extension
        // that isn't an image's.
        let image = (kind == DataKind::Image && !sharex_core::files::is_image_file(&source)).then(|| thumbnail_image(&source)).flatten();
        Ok::<_, std::io::Error>((data, image))
    });
    cx.spawn(async move |cx| {
        let read = reading.await.map_err(std::io::Error::from).and_then(|r| r);
        cx.update(|cx| {
            if !crate::upload::still_wanted(id, cx) {
                return;
            }
            let state = AppState::get_mut(cx);
            let Some(at) = state.tasks.iter().position(|t| t.id == id) else { return };
            match read {
                Ok((data, image)) => {
                    state.tasks[at].image = image;
                    crate::main_window::refresh(cx);
                    // The user's own file: it is passed as the data's source, but the delete gate keeps it (#135).
                    crate::upload::start(id, Payload::Data(kind, data), FILE_UPLOAD_JOB, task, Some(path), TaskMetadata::default(), cx);
                }
                Err(e) => {
                    log::error!("cannot read {}: {e}", path.display());
                    state.tasks.remove(at);
                    crate::main_window::refresh(cx);
                    // `LoadFileStream`: `e.ShowError()`.
                    let text = format!("{}\n\n{e}", path.display());
                    crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx);
                    // Its slot is free: the next queued upload starts, and `-AutoClose` exits once nothing is left.
                    crate::tasks::task_completed(cx);
                }
            }
        });
    })
    .detach();
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            let Ok(kind) = e.file_type() else { continue };
            // `Directory.GetFiles` doesn't descend into linked folders: one that points at a parent would recurse
            // until the stack overflows. A linked file is still taken.
            if kind.is_dir() {
                collect_files(&p, out);
            } else if !(kind.is_symlink() && p.is_dir()) {
                out.push(p);
            }
        }
    }
}

/// Queued multi-file upload batch waiting for user confirmation.
#[derive(Clone, Debug)]
struct QueuedMultiUpload {
    files: Vec<PathBuf>,
    task: TaskSettings,
}

/// Pure FIFO queue serializing multi-file upload confirmation prompts so overlapping batches ask sequentially.
#[derive(Debug)]
struct MultiUploadQueue<T> {
    active: Option<T>,
    pending: VecDeque<T>,
}

impl<T> Default for MultiUploadQueue<T> {
    fn default() -> Self {
        Self { active: None, pending: VecDeque::new() }
    }
}

impl<T> MultiUploadQueue<T> {
    fn enqueue(&mut self, batch: T) -> Option<&T> {
        if self.active.is_none() {
            self.active = Some(batch);
            self.active.as_ref()
        } else {
            self.pending.push_back(batch);
            None
        }
    }

    fn complete_active(&mut self, needs_confirmation: impl Fn(&T) -> bool) -> (Option<T>, Vec<T>, Option<&T>) {
        let finished = self.active.take();
        let mut upload_directly = Vec::new();
        while let Some(next) = self.pending.pop_front() {
            if needs_confirmation(&next) {
                self.active = Some(next);
                break;
            }
            upload_directly.push(next);
        }
        (finished, upload_directly, self.active.as_ref())
    }
}

#[derive(Default)]
struct MultiUploadQueueGlobal(MultiUploadQueue<QueuedMultiUpload>);

impl Global for MultiUploadQueueGlobal {}

fn dispatch_files(files: Vec<PathBuf>, task: TaskSettings, cx: &mut App) {
    for f in files {
        upload_file(f, task.clone(), cx);
    }
}

fn prompt_active_multi_upload(count: usize, cx: &mut App) {
    let answer = crate::upload_confirmation_window::ask(crate::upload_confirmation_window::Kind::MultiUpload(count), cx);
    cx.spawn(async move |cx| {
        let answer = answer.recv().await.unwrap_or_default();
        cx.update(|cx| {
            if answer.dont_show_again {
                let state = AppState::get_mut(cx);
                state.config.show_multi_upload_warning = false;
                state.save();
            }
            let show_warning = AppState::get(cx).config.show_multi_upload_warning;
            let (finished, direct, next) = cx
                .global_mut::<MultiUploadQueueGlobal>()
                .0
                .complete_active(|batch| crate::upload_confirmation_window::needs_multi_upload_confirmation(batch.files.len(), show_warning));
            let next_prompt = next.map(|batch| batch.files.len());
            if let Some(batch) = finished
                && answer.confirmed
            {
                dispatch_files(batch.files, batch.task, cx);
            }
            for batch in direct {
                dispatch_files(batch.files, batch.task, cx);
            }
            if let Some(next_count) = next_prompt {
                prompt_active_multi_upload(next_count, cx);
            }
        });
    })
    .detach();
}

/// Uploads several files (`UploadManager.UploadFile(string[])`); more than 10 open the Upload files window first while
/// `ShowMultiUploadWarning` is on (`IsUploadConfirmed`), and its "Don't show this message again." turns that off,
/// whichever button closed it.
///
/// Concurrent confirmations are serialized FIFO, and the window opens as C#'s does: `CenterScreen`, no owner, whichever
/// window the files came from.
pub fn upload_files(files: Vec<PathBuf>, task: TaskSettings, cx: &mut App) {
    if files.is_empty() {
        return;
    }
    if crate::upload_confirmation_window::needs_multi_upload_confirmation(files.len(), AppState::get(cx).config.show_multi_upload_warning) {
        if !cx.has_global::<MultiUploadQueueGlobal>() {
            cx.set_global(MultiUploadQueueGlobal::default());
        }
        let queued = QueuedMultiUpload { files, task };
        let start = cx.global_mut::<MultiUploadQueueGlobal>().0.enqueue(queued).map(|b| b.files.len());
        if let Some(count) = start {
            prompt_active_multi_upload(count, cx);
        }
        return;
    }
    dispatch_files(files, task, cx);
}
/// The upload pickers' start folder (`UploadManager.UploadFile`, `UploadFolder`): `FileUploadDefaultDirectory` when it
/// exists, else the desktop folder when it exists.
fn upload_start_folder(configured: &str, desktop: Option<PathBuf>) -> Option<PathBuf> {
    sharex_ui::open_dialog::existing_folder(configured).or_else(|| desktop.and_then(sharex_ui::open_dialog::existing_folder))
}

fn start_directory(cx: &App) -> Option<PathBuf> {
    upload_start_folder(&AppState::get(cx).config.file_upload_default_directory, dirs::desktop_dir())
}

/// `UploadManager.UploadFile`: picks files and uploads them.
pub fn upload_file_dialog(task: TaskSettings, cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_paths(
        sharex_ui::open_dialog::OpenOptions::file()
            .file_types(crate::picker_types::every_file_types())
            .multiple(true)
            .start_folder_opt(start_directory(cx))
            .title(format!("ShareX - {}", tr(m::UploadManager_UploadFile_File_upload))),
        cx,
    );
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await {
            cx.update(|cx| {
                if let Some(dir) = paths.first().and_then(|p| p.parent()) {
                    AppState::get_mut(cx).config.file_upload_default_directory = dir.to_string_lossy().into_owned();
                }
                upload_files(paths, task, cx);
            });
        }
    })
    .detach();
}

/// `UploadManager.UploadFolder`: picks a folder and uploads its files.
pub fn upload_folder_dialog(task: TaskSettings, cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_paths(
        sharex_ui::open_dialog::OpenOptions::folder()
            .start_folder_opt(start_directory(cx))
            .title(format!("ShareX - {}", tr(m::UploadManager_UploadFolder_Folder_upload))),
        cx,
    );
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await {
            if let Some(dir) = paths.into_iter().next() {
                cx.update(|cx| {
                    AppState::get_mut(cx).config.file_upload_default_directory = dir.to_string_lossy().into_owned();
                    upload_file(dir, task, cx);
                });
            }
        }
    })
    .detach();
}

/// `URLHelpers.IsValidURL` for clipboard text: a single http, https or ftp URL.
pub fn is_url(text: &str) -> bool {
    let t = text.trim();
    let lower = t.to_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("ftp://")) && !t.contains(char::is_whitespace) && t.len() > 8
}

/// What the clipboard has to upload.
pub enum ClipboardContent {
    Image(image::RgbaImage),
    Text(String),
    Files(Vec<PathBuf>),
}

/// Another program held the clipboard each time it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardInUse;

/// What the first of `reads` to find something found; `None` when none did, or [`ClipboardInUse`] when that is because
/// another program held the clipboard.
fn first_found<T>(reads: [&dyn Fn() -> Result<Option<T>, arboard::Error>; 3]) -> Result<Option<T>, ClipboardInUse> {
    let mut in_use = false;
    for read in reads {
        match read() {
            Ok(Some(found)) => return Ok(Some(found)),
            Ok(None) => {}
            Err(e) => in_use |= matches!(e, arboard::Error::ClipboardOccupied),
        }
    }
    if in_use { Err(ClipboardInUse) } else { Ok(None) }
}

/// The clipboard's image, else its text, else its files, in that order as C# reads them; `None` for an empty clipboard.
/// Off Windows files come first: Finder and the GTK file managers put a copied file's name or path beside it as text.
/// It is read on a thread of its own, as the clipboard's owner can take its time.
pub async fn read_clipboard() -> Result<Option<ClipboardContent>, ClipboardInUse> {
    sharex_core::clipboard_read::read_bounded(|| {
        let files = || Ok(Some(arboard::Clipboard::new()?.get().file_list()?).filter(|f| !f.is_empty()).map(ClipboardContent::Files));
        let image = || Ok(sharex_core::clipboard_read::image_blocking().map(ClipboardContent::Image));
        let text = || Ok(Some(arboard::Clipboard::new()?.get_text()?).filter(|t| !t.is_empty()).map(ClipboardContent::Text));
        Some(if cfg!(windows) { first_found([&image, &text, &files]) } else { first_found([&files, &image, &text]) })
    })
    .await
    .unwrap_or(Ok(None))
}

/// The question when another program holds the clipboard (`WouldYouLikeToRetryClipboardUpload`).
fn clipboard_in_use_box() -> crate::message_box::MessageBox {
    use crate::message_box::{Buttons, Icon, MessageBox};
    let text = format!("{}\n\n{}", tr(m::ClipboardUpload_InUse), tr(m::WouldYouLikeToRetryClipboardUpload));
    MessageBox::new(text, format!("ShareX - {}", tr(m::ClipboardUpload)), Buttons::YesNo).icon(Icon::Warning)
}

/// `UploadManager.ClipboardUpload`: uploads what [`read_clipboard`] finds, and asks whether to try again when another
/// program holds the clipboard.
pub fn clipboard_upload(task: TaskSettings, cx: &mut App) {
    cx.spawn(async move |cx| {
        let content = read_clipboard().await;
        cx.update(|cx| match content {
            Ok(Some(ClipboardContent::Image(image))) => process_image_upload(image, task, cx),
            Ok(Some(ClipboardContent::Text(text))) => process_text_upload(text, task, cx),
            Ok(Some(ClipboardContent::Files(files))) => upload_files(files, task, cx),
            Ok(None) => {}
            Err(ClipboardInUse) => {
                log::warn!("the clipboard could not be read: another program is using it");
                crate::message_box::show_over_active(
                    clipboard_in_use_box(),
                    move |answer, _, cx| {
                        if answer == crate::message_box::DialogResult::Yes {
                            clipboard_upload(task, cx);
                        }
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}

/// `ProcessImageUpload`: the after capture tasks run only with `ProcessImagesDuringClipboardUpload`.
pub fn process_image_upload(image: image::RgbaImage, mut task: TaskSettings, cx: &mut App) {
    if !task.advanced().process_images_during_clipboard_upload {
        task.after_capture_job = AfterCaptureTasks::UploadImageToHost;
    }
    crate::tasks::run_capture_task(image, TaskMetadata::default(), task, cx);
}

/// `UploadManager.DragDropUpload` for what a drop target read: the files, else the bitmap as an image task with the
/// task's after capture jobs (`RunImageTask`), else the text with the custom text format. The bitmap is decoded off the
/// UI thread; when it cannot be (`TryGetBitmap` returns null), the text goes instead.
pub fn drag_drop_upload(upload: sharex_ui::drop_target::DropUpload, task: TaskSettings, cx: &mut App) {
    use sharex_ui::drop_target::DropUpload;
    match upload {
        DropUpload::Files(files) => upload_files(files, task, cx),
        DropUpload::Text(text) => upload_text(text, task, true, cx),
        DropUpload::Image { bitmap, or_text } => {
            let decoding = sharex_ui::large_stack::spawn_opt("drop-upload-decode", move || bitmap.decode());
            cx.spawn(async move |cx| {
                let image = decoding.await;
                cx.update(|cx| match image {
                    Some(image) => crate::tasks::run_capture_task(image, TaskMetadata::default(), task, cx),
                    None => {
                        if let Some(text) = or_text {
                            upload_text(text, task, true, cx);
                        }
                    }
                });
            })
            .detach();
        }
    }
}

/// `ProcessTextUpload`: URLs can be shortened instead; text is uploaded with the custom text format.
pub fn process_text_upload(text: String, task: TaskSettings, cx: &mut App) {
    if text.is_empty() {
        return;
    }
    let url = text.trim();
    let upload = task.upload();
    if is_url(url) && upload.clipboard_upload_url_contents {
        download_and_upload_file(url.to_string(), task, cx);
        return;
    }
    if is_url(url) && upload.clipboard_upload_shorten_url {
        shorten_url(url.to_string(), task, cx);
        return;
    }
    if is_url(url) && upload.clipboard_upload_share_url {
        share_url(url.to_string(), task, cx);
        return;
    }
    if upload.clipboard_upload_auto_index_folder && is_folder_path(&text) {
        crate::directory_indexer_window::index_folder(PathBuf::from(text), task, cx);
        return;
    }
    upload_text(text, task, true, cx);
}

/// Whether the text is the path of a folder: at most 260 characters, which .NET counts in UTF-16 units. In bytes, a path
/// in a script that takes three of them a letter was too long from 87 letters on, and was uploaded as text.
fn is_folder_path(text: &str) -> bool {
    text.encode_utf16().nth(260).is_none() && Path::new(text).is_dir()
}

/// `UploadManager.UploadText` and `DoTextJobs`: the text, saved as a file first with `TextTaskSaveAsFile`.
pub fn upload_text(mut text: String, task: TaskSettings, allow_custom_text: bool, cx: &mut App) {
    if text.is_empty() {
        return;
    }
    let advanced = task.advanced();
    if allow_custom_text && !advanced.text_custom.is_empty() {
        if advanced.text_custom_encode_input {
            text = html_encode(&text);
        }
        text = advanced.text_custom.replace("%input", &text);
    }
    upload_text_with_extension(text, task, &advanced.text_file_extension, cx);
}

/// `WorkerTask.CreateTextUploaderTask` with its file name's extension changed to `extension`
/// (`Path.ChangeExtension`), as the Directory indexer uploads its output; then `DoTextJobs`.
pub fn upload_text_with_extension(text: String, task: TaskSettings, extension: &str, cx: &mut App) {
    if text.is_empty() {
        return;
    }
    let state = AppState::get_mut(cx);
    let file_name = task_helpers::get_file_name(&mut state.config, &task, Some(extension), &TaskMetadata::default());
    let target = text_save_target(&state.paths, &state.config, &task, &file_name);
    let id = add_task(file_name, None, DataKind::Text, None, cx);
    match target {
        // "Ask what to do": the task is listed while the File exists window waits for the answer.
        Some(ExistingFile::Ask(path)) => {
            crate::main_window::refresh(cx);
            cx.spawn(async move |cx| {
                let chosen = cx.update(|cx| crate::file_exist_window::ask(path, cx)).recv().await.ok().flatten();
                cx.update(|cx| {
                    // Removed from the main window meanwhile: the task was stopped.
                    if AppState::get(cx).tasks.iter().any(|t| t.id == id) {
                        save_text_and_upload(id, text, chosen, task, cx);
                    }
                });
            })
            .detach();
        }
        Some(ExistingFile::Use(path)) => save_text_and_upload(id, text, Some(path), task, cx),
        Some(ExistingFile::Cancel) | None => save_text_and_upload(id, text, None, task, cx),
    }
}

/// The screenshots-folder target for `TextTaskSaveAsFile`, or `None` when disabled or in `-sandbox` mode.
fn text_save_target(
    paths: &sharex_core::AppPaths,
    config: &sharex_core::settings::ApplicationConfig,
    task: &TaskSettings,
    file_name: &str,
) -> Option<ExistingFile> {
    if paths.sandbox || !task.advanced().text_task_save_as_file {
        return None;
    }
    let folder = task_helpers::get_screenshots_folder(paths, config, task, &TaskMetadata::default());
    Some(task_helpers::handle_exists_file(folder.join(file_name), task.image().file_exist_action))
}

/// Destination folder for URL downloads (`DownloadFile` / `DownloadAndUploadFile`): uses a temporary sandbox directory
/// in `-sandbox` mode so nothing is written into the user's personal folder.
fn download_target_folder(
    paths: &sharex_core::AppPaths,
    config: &sharex_core::settings::ApplicationConfig,
    task: &TaskSettings,
) -> PathBuf {
    if paths.sandbox {
        crate::state::sandbox_temp_folder()
    } else {
        task_helpers::get_screenshots_folder(paths, config, task, &TaskMetadata::default())
    }
}

/// `DoTextJobs`: saves the text to `path` (`TaskInfo.FilePath`, which also names the task after it), then uploads it.
fn save_text_and_upload(id: u64, text: String, path: Option<PathBuf>, task: TaskSettings, cx: &mut App) {
    let mut file_path = None;
    if let Some(path) = path {
        let saved = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, text.as_bytes()));
        match saved {
            Ok(()) => {
                log::info!("Text saved to file: {}", path.display());
                if let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == id) {
                    t.file_name = file_name(&path);
                    t.file_path = Some(path.clone());
                }
                file_path = Some(path);
            }
            Err(e) => log::error!("saving the text failed: {e}"),
        }
    }
    crate::upload::start(id, Payload::Data(DataKind::Text, UploadData::from(text.into_bytes())), TEXT_UPLOAD_JOB, task, file_path, TaskMetadata::default(), cx);
}

fn html_encode(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// `URLHelpers.IsValidURL` for CLI HTTP/HTTPS URLs: an `http://` or `https://` URL with a valid host and no whitespace.
pub fn is_valid_http_url(text: &str) -> bool {
    let trimmed = text.trim();
    let Some((scheme, _)) = trimmed.split_once("://") else { return false };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !trimmed.contains(char::is_whitespace)
        && is_supported_url(trimmed)
}

/// `URLInputValidation.IsSupported`: what the URL dialogs accept, an absolute http, https or ftp URL with a host.
pub fn is_supported_url(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once("://") else { return false };
    if !["http", "https", "ftp"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match host_port.strip_prefix('[') {
        // An IPv6 literal: `[::1]:8080`.
        Some(v6) => match v6.split_once(']') {
            Some((h, rest)) => (h, rest.strip_prefix(':').unwrap_or(rest)),
            None => return false,
        },
        None => host_port.split_once(':').unwrap_or((host_port, "")),
    };
    port.chars().all(|c| c.is_ascii_digit())
        && !host.is_empty() && !host.contains(char::is_whitespace) && !host.contains(['<', '>', '"', '\\', '^', '`', '{', '|', '}'])
}

/// The file name of a URL (`URLHelpers.GetFileName` after `URLDecode(url, 10)`), sanitized.
fn url_file_name(url: &str) -> String {
    let mut decoded = url.to_string();
    for _ in 0..10 {
        let next = sharex_uploaders::url::url_decode(&decoded);
        if next == decoded {
            break;
        }
        decoded = next;
    }
    let mut name = decoded.rsplit('/').next().unwrap_or_default();
    name = name.split('?').next().unwrap_or_default();
    name = name.split('#').next().unwrap_or_default();
    sharex_core::name_parser::sanitize_file_name(name)
}

/// `UploadManager.DownloadAndUploadFile` (`WorkerTask.CreateDownloadTask`, `DownloadFromURL`): downloads the URL into
/// the screenshots folder and uploads the file. The file is named by the server's `Content-Disposition`, the URL,
/// or the name pattern with `FileUploadUseNamePattern`.
pub fn download_and_upload_file(url: String, task: TaskSettings, cx: &mut App) {
    download_url(url, true, task, cx);
}

/// `UploadManager.DownloadFile` ("Download selected URL", `TaskJob.Download`): downloads the URL into the screenshots
/// folder, named as `download_and_upload_file` names it, and the task ends with the saved file.
pub fn download_file(url: String, task: TaskSettings, cx: &mut App) {
    download_url(url, false, task, cx);
}

/// `UploadManager.DownloadFile(url, upload, taskSettings)`: the download task, uploading the file when `upload` is set.
fn download_url(url: String, upload: bool, task: TaskSettings, cx: &mut App) {
    let url = url.trim().to_string();
    let mut file_name = url_file_name(&url);
    let use_pattern = task.upload().file_upload_use_name_pattern;
    // A URL whose path names no file ("https://example.com/?id=5"), where the reference does nothing, takes the name
    // pattern's name too, which the server's own name replaces.
    if use_pattern || file_name.is_empty() {
        let ext = Path::new(&file_name).extension().map(|e| e.to_string_lossy().into_owned());
        file_name = task_helpers::get_file_name(&mut AppState::get_mut(cx).config, &task, ext.as_deref(), &TaskMetadata::default());
    }
    if file_name.is_empty() {
        return;
    }
    // `CreateDownloadTask` adds the task at once and `DownloadFromURL` asks the server for the file name inside it, so
    // the row is listed as "Starting" (`Prepare`) during the request, and Stop reaches it through its stop flag.
    let id = add_task(file_name.clone(), None, DataKind::File, None, cx);
    let cancel = {
        let Some(t) = AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == id) else { return };
        begin_download_row(t)
    };
    let head_job = sharex_uploaders::Job { progress: None, cancel, proxy: crate::upload::job_proxy(&AppState::get(cx).config), known_hosts: None, early_url: None };
    crate::main_window::refresh(cx);
    cx.spawn(async move |cx| {
        let server_name = if use_pattern {
            None
        } else {
            let head_url = url.clone();
            sharex_ui::large_stack::spawn_opt("upload-head-filename", move || sharex_uploaders::http::file_name_from_server(&head_job, &head_url)).await
        };
        let file_name = downloaded_file_name(server_name, file_name);
        let requested = cx.update(|cx| {
            let state = AppState::get(cx);
            download_target_folder(&state.paths, &state.config, &task).join(&file_name)
        });
        // "Ask what to do" waits for the File exists window here, with the row still "Starting".
        let path = crate::file_exist_window::handle_exists_file(requested, task.image().file_exist_action, cx).await;
        cx.update(|cx| {
            let kind = find_data_type(Path::new(&file_name), &task);
            let proceed = match AppState::get_mut(cx).tasks.iter_mut().find(|t| t.id == id) {
                Some(t) => finish_head(t, file_name, path.clone(), kind),
                // The row was removed while the server answered: its slot is free for a queued task.
                None => return crate::tasks::task_completed(cx),
            };
            crate::main_window::refresh(cx);
            if !proceed {
                // Stopped before the download: the task ends here (`TaskCompleted`), so the queue moves on.
                crate::tasks::task_completed(cx);
            } else if let Some(path) = path {
                // A file downloaded from a URL is not the capture's own file, so DeleteFile leaves it alone (issue #135).
                let job = if upload { TaskJob::DownloadUpload } else { TaskJob::Download };
                crate::upload::start(id, Payload::Download { url, path: path.clone(), kind, upload }, job, task, Some(path), TaskMetadata::default(), cx);
            }
        });
    })
    .detach();
}

/// `Prepare` for a download task: "Starting" with a stop flag, which `upload::start` reuses for the download. The row
/// has no file yet, which is what tells "Starting" from "Downloading" in the list.
pub(crate) fn begin_download_row(item: &mut TaskItem) -> Arc<std::sync::atomic::AtomicBool> {
    let cancel: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    item.status = TaskStatus::Preparing;
    item.upload_cancel = Some(cancel.clone());
    item.downloading = true;
    cancel
}

/// The end of the file name request. Returns whether the download goes on. A stop requested meanwhile, or a
/// `HandleExistsFile` that gave no path (`DownloadFromURL` returns false), ends the row as Stopped without
/// downloading; otherwise the row gets its file and keeps its stop flag. The row is named after the path, as setting
/// `TaskInfo.FilePath` names it, so a unique name for an existing file shows.
pub(crate) fn finish_head(item: &mut TaskItem, file_name: String, path: Option<PathBuf>, kind: DataKind) -> bool {
    let stop_requested = item.upload_cancel.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    let Some(path) = path.filter(|_| !stop_requested) else {
        item.status = TaskStatus::Stopped;
        item.upload_cancel = None;
        return false;
    };
    item.file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(file_name);
    item.file_path = Some(path);
    item.data_kind = kind;
    true
}

/// `DownloadFromURL`: the name the server gives the file, sanitized, replaces the one from the URL or the name pattern
/// when it is not empty.
fn downloaded_file_name(server_name: Option<String>, current: String) -> String {
    server_name.map(|n| sharex_core::name_parser::sanitize_file_name(&n)).filter(|n| !n.is_empty()).unwrap_or(current)
}

/// Handles `NativeMessagingAction::UploadImage`: decodes `data:image/...;base64,...` data URLs directly,
/// downloads and processes remote images when `ProcessImagesDuringExtensionUpload` is enabled, or falls back to
/// [`download_and_upload_file`].
pub fn upload_data_url_or_download_image(url: String, task: TaskSettings, cx: &mut App) {
    // Decoded off the UI thread: a page's image can be megabytes of base64.
    if is_data_url(&url) {
        let data = url.clone();
        let decoding = sharex_ui::large_stack::spawn_opt("upload-data-url", move || decode_data_url_image(&data));
        cx.spawn(async move |cx| {
            let image = decoding.await;
            cx.update(|cx| match image {
                Some(image) => crate::tasks::run_capture_task(image, TaskMetadata::default(), task, cx),
                None => download_image(url, task, cx),
            });
        })
        .detach();
        return;
    }
    download_image(url, task, cx);
}

/// [`upload_data_url_or_download_image`] for a URL that isn't a data URL, or one that didn't decode.
fn download_image(url: String, task: TaskSettings, cx: &mut App) {
    if task.advanced().process_images_during_extension_upload && is_valid_http_url(&url) {
        let download_url = url.trim().to_string();
        let job = sharex_uploaders::Job {
            proxy: crate::upload::job_proxy(&AppState::get(cx).config),
            ..Default::default()
        };
        cx.spawn(async move |cx| {
            let loaded = sharex_ui::large_stack::spawn_opt("upload-url-image", move || {
                let nonce = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let temp_path = std::env::temp_dir().join(format!("sharex-ext-{}-{nonce}.tmp", std::process::id()));
                let res = sharex_uploaders::http::download_file(&job, &download_url, &temp_path)
                    .and_then(|()| sharex_imaging::load_image(&temp_path));
                let _ = std::fs::remove_file(&temp_path);
                res.ok()
            })
            .await;
            cx.update(|cx| match loaded {
                Some(image) => crate::tasks::run_capture_task(image, TaskMetadata::default(), task, cx),
                None => download_and_upload_file(url, task, cx),
            });
        })
        .detach();
        return;
    }
    download_and_upload_file(url, task, cx);
}

/// Whether `url` starts with `data:`. `get`, not `[..5]`: the URL comes from the browser and byte 5 can fall inside a
/// character.
fn is_data_url(url: &str) -> bool {
    url.trim().get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

fn decode_data_url_image(url: &str) -> Option<image::RgbaImage> {
    let trimmed = url.trim();
    if !is_data_url(trimmed) {
        return None;
    }
    let (meta, payload) = trimmed[5..].split_once(',')?;
    if !meta.to_ascii_lowercase().contains(";base64") {
        return None;
    }
    let bytes = decode_base64(payload)?;
    image::load_from_memory(&bytes).ok().map(|img| img.into_rgba8())
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    let mut chars: usize = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        chars += 1;
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    if chars % 4 == 1 {
        return None;
    }
    Some(out)
}

/// `WorkerTask.CreateURLShortenerTask`.
pub fn shorten_url(url: String, task: TaskSettings, cx: &mut App) {
    if url.is_empty() {
        return;
    }
    let destinations = crate::upload::destinations(&task);
    let name = sharex_l10n::tr(sharex_l10n::main::UploadTask_CreateURLShortenerTask_Shorten_URL___0__).replace("{0}", &sharex_uploaders::shortener_name(&destinations));
    let id = add_task(name, None, DataKind::File, None, cx);
    crate::upload::start(id, Payload::ShortenUrl(url), SHORTEN_URL_JOB, task, None, TaskMetadata::default(), cx);
}

/// `WorkerTask.CreateShareURLTask`.
pub fn share_url(url: String, task: TaskSettings, cx: &mut App) {
    if url.is_empty() {
        return;
    }
    let service = sharex_uploaders::sharing_service_name(&task.url_sharing_service_destination);
    let name = sharex_l10n::tr(sharex_l10n::main::UploadTask_CreateShareURLTask_Share_URL___0__).replace("{0}", &service);
    let id = add_task(name, None, DataKind::File, None, cx);
    crate::upload::start(id, Payload::ShareUrl(url), TaskJob::ShareURL, task, None, TaskMetadata::default(), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(is_url("https://example.com/a"));
        assert!(is_url(" http://x.io "));
        assert!(!is_url("https://a b"));
        assert!(!is_url("example.com"));
    }

    #[test]
    fn a_clipboard_another_program_holds_is_not_an_empty_one() {
        use arboard::Error::{ClipboardOccupied, ContentNotAvailable};
        type Read<'a> = &'a dyn Fn() -> Result<Option<u8>, arboard::Error>;
        let (found, empty): (Read, Read) = (&|| Ok(Some(1)), &|| Ok(None));
        let (occupied, missing): (Read, Read) = (&|| Err(ClipboardOccupied), &|| Err(ContentNotAvailable));
        assert_eq!(first_found([missing, empty, missing]), Ok(None));
        assert_eq!(first_found([empty, occupied, missing]), Err(ClipboardInUse));
        // It was let go before the last read.
        assert_eq!(first_found([occupied, occupied, found]), Ok(Some(1)));
        let question = clipboard_in_use_box();
        assert_eq!((question.buttons, question.icon), (crate::message_box::Buttons::YesNo, crate::message_box::Icon::Warning));
    }

    #[test]
    fn a_folder_path_is_measured_in_characters() {
        let dir = sharex_test_support::temp_dir("folder-path");
        // Over 260 bytes and well under 260 characters.
        let folder = dir.join("\u{753b}".repeat(50)).join("\u{50cf}".repeat(50));
        std::fs::create_dir_all(&folder).unwrap();
        let text = folder.to_string_lossy().into_owned();
        assert!(text.len() > 260);
        assert!(is_folder_path(&text));
        assert!(!is_folder_path(&format!("{text}-missing")));
        assert!(!is_folder_path(&"a".repeat(261)));
    }

    #[test]
    fn a_thumbnail_is_read_by_content_not_extension() {
        let dir = sharex_test_support::temp_dir("thumbnail-image");
        // A PNG saved with a JPEG name.
        let path = dir.join("shot.jpg");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255])).save_with_format(&path, image::ImageFormat::Png).unwrap();
        let image = thumbnail_image(&path).expect("the image is read");
        assert_eq!(image.dimensions(), (3, 2));
        std::fs::write(&path, b"not an image").unwrap();
        assert!(thumbnail_image(&path).is_none());
    }

    #[test]
    fn supported_urls() {
        assert!(is_supported_url("https://example.com/files/a.png"));
        assert!(is_supported_url("HTTP://user:pw@example.com:8080/x?y#z"));
        assert!(is_supported_url("ftp://[::1]:21/file"));
        assert!(!is_supported_url("example.com"));
        assert!(!is_supported_url("mailto://someone"));
        assert!(!is_supported_url("https://"));
        assert!(!is_supported_url("https://exa mple.com"));
        assert!(!is_supported_url("https://example.com:80a/"));
    }

    #[test]
    fn url_file_names() {
        assert_eq!(url_file_name("https://example.com/a/My%2520File.png?x=1#y"), "My File.png");
        assert_eq!(url_file_name("https://example.com/"), "");
    }

    #[test]
    fn the_server_name_replaces_the_url_name_when_it_is_not_empty() {
        let name = |server: Option<&str>| downloaded_file_name(server.map(str::to_string), "from-url.png".into());
        assert_eq!(name(Some("a:b.txt")), sharex_core::name_parser::sanitize_file_name("a:b.txt"));
        assert_eq!(name(Some("")), "from-url.png");
        assert_eq!(name(None), "from-url.png");
    }

    fn download_row() -> (TaskItem, Arc<std::sync::atomic::AtomicBool>) {
        let mut row = TaskItem::new(7, "from-url.png".into(), None, DataKind::File, TaskStatus::InQueue, None);
        let cancel = begin_download_row(&mut row);
        (row, cancel)
    }

    #[test]
    fn the_download_row_is_listed_as_starting_with_a_stop_flag_before_the_head_request() {
        let (row, _) = download_row();
        assert_eq!(row.status, TaskStatus::Preparing);
        assert!(row.upload_cancel.is_some());
        assert!(row.file_path.is_none());
    }

    #[test]
    fn the_row_is_filled_in_after_the_head_request_and_keeps_its_stop_flag() {
        let (mut row, cancel) = download_row();
        assert!(finish_head(&mut row, "server.zip".into(), Some(PathBuf::from("/s/server.zip")), DataKind::File));
        assert_eq!((row.file_name.as_str(), row.file_path.as_deref()), ("server.zip", Some(Path::new("/s/server.zip"))));
        assert_eq!(row.status, TaskStatus::Preparing);
        assert!(Arc::ptr_eq(row.upload_cancel.as_ref().unwrap(), &cancel));
    }

    #[test]
    fn the_row_takes_the_unique_name_of_an_existing_file() {
        let (mut row, _) = download_row();
        assert!(finish_head(&mut row, "a.png".into(), Some(PathBuf::from("/s/a (2).png")), DataKind::Image));
        assert_eq!(row.file_name, "a (2).png");
    }

    #[test]
    fn a_stop_during_the_head_request_ends_the_row_stopped_without_downloading() {
        let (mut row, cancel) = download_row();
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(!finish_head(&mut row, "a.png".into(), Some(PathBuf::from("/s/a.png")), DataKind::Image));
        assert_eq!(row.status, TaskStatus::Stopped);
        assert!(row.upload_cancel.is_none() && row.file_path.is_none());
    }

    #[test]
    fn cancelling_the_existing_file_prompt_keeps_the_row_stopped() {
        let (mut row, _) = download_row();
        assert!(!finish_head(&mut row, "a.png".into(), None, DataKind::Image));
        assert_eq!(row.status, TaskStatus::Stopped);
    }

    #[test]
    fn data_types() {
        let task = TaskSettings::default();
        assert_eq!(find_data_type(Path::new("a.PNG"), &task), DataKind::Image);
        assert_eq!(find_data_type(Path::new("a.txt"), &task), DataKind::Text);
        assert_eq!(find_data_type(Path::new("a.zip"), &task), DataKind::File);
    }

    #[test]
    fn valid_http_urls() {
        assert!(is_valid_http_url("https://example.com/a.png"));
        assert!(is_valid_http_url(" HTTP://example.org:8080/path?x=1 "));
        assert!(!is_valid_http_url("ftp://example.com/a.zip"));
        assert!(!is_valid_http_url("https://example.com/has space"));
        assert!(!is_valid_http_url("https://"));
    }

    #[test]
    fn base64_data_url_decoding() {
        // 1x1 transparent PNG.
        let data_url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = decode_data_url_image(data_url).expect("should decode data URL PNG");
        assert_eq!(img.dimensions(), (1, 1));
        assert!(decode_data_url_image("https://example.com/a.png").is_none());
        // Byte 5 inside a character must not panic.
        assert!(decode_data_url_image("abc\u{20ac}def").is_none());
    }

    #[test]
    fn upload_pickers_start_in_configured_folder_else_desktop() {
        let here = std::env::temp_dir();
        let missing = here.join("sharex-upload-no-such-folder");
        assert_eq!(upload_start_folder(&here.to_string_lossy(), Some(missing.clone())), Some(here.clone()));
        assert_eq!(upload_start_folder(&missing.to_string_lossy(), Some(here.clone())), Some(here.clone()));
        assert_eq!(upload_start_folder("", Some(here.clone())), Some(here.clone()));
        assert_eq!(upload_start_folder(&missing.to_string_lossy(), Some(missing.clone())), None);
        assert_eq!(upload_start_folder("", None), None);
    }

    #[test]
    fn the_entry_points_use_the_jobs_the_legacy_constructors_set() {
        // The delete rules depend on which job an upload is, so changing one of these has to be a decision:
        // `FileUpload`'s files are the user's own and are kept (issue #135).
        assert_eq!(FILE_UPLOAD_JOB, TaskJob::FileUpload);
        assert_eq!(TEXT_UPLOAD_JOB, TaskJob::TextUpload);
        assert_eq!(SHORTEN_URL_JOB, TaskJob::ShortenURL);
    }

    fn dummy_batch(tag: &str, count: usize, dest: &str) -> QueuedMultiUpload {
        let files = (0..count).map(|i| PathBuf::from(format!("{tag}_{i}.png"))).collect();
        let task = TaskSettings { file_destination: dest.to_string(), ..Default::default() };
        QueuedMultiUpload { files, task }
    }

    #[test]
    fn multi_upload_queue_serializes_fifo_and_preserves_task() {
        let mut queue = MultiUploadQueue::default();
        let b1 = dummy_batch("folder_a", 12, "DestA");
        let b2 = dummy_batch("folder_b", 15, "DestB");
        let b3 = dummy_batch("cli", 11, "DestC");

        assert_eq!(queue.enqueue(b1).map(|b| b.files.len()), Some(12));
        assert!(queue.enqueue(b2).is_none());
        assert!(queue.enqueue(b3).is_none());

        // Batch 1 answered without turning off the warning: batch 2 prompts next with its own state.
        let (finished, direct, next) = queue.complete_active(|b| crate::upload_confirmation_window::needs_multi_upload_confirmation(b.files.len(), true));
        let finished = finished.expect("batch 1 finished");
        assert_eq!((finished.files.len(), finished.task.file_destination.as_str()), (12, "DestA"));
        assert!(direct.is_empty());
        let next = next.expect("batch 2 prompts next");
        assert_eq!((next.files.len(), next.task.file_destination.as_str()), (15, "DestB"));

        // Batch 2 completes -> batch 3 prompts next.
        let (finished, direct, next) = queue.complete_active(|b| crate::upload_confirmation_window::needs_multi_upload_confirmation(b.files.len(), true));
        assert_eq!(finished.expect("batch 2 finished").task.file_destination, "DestB");
        assert!(direct.is_empty());
        let next = next.expect("batch 3 prompts next");
        assert_eq!((next.files.len(), next.task.file_destination.as_str()), (11, "DestC"));

        // Batch 3 completes -> queue returns to idle.
        let (finished, direct, next) = queue.complete_active(|b| crate::upload_confirmation_window::needs_multi_upload_confirmation(b.files.len(), true));
        assert_eq!(finished.expect("batch 3 finished").task.file_destination, "DestC");
        assert!(direct.is_empty());
        assert!(next.is_none());
    }

    #[test]
    fn multi_upload_queue_cancel_or_dropped_sender_advances_to_next_batch() {
        let mut queue = MultiUploadQueue::default();
        assert!(queue.enqueue(dummy_batch("a", 12, "First")).is_some());
        assert!(queue.enqueue(dummy_batch("b", 14, "Second")).is_none());

        // Dropped sender / closed window yields Answer::default() (confirmed = false, dont_show_again = false).
        let canceled = crate::upload_confirmation_window::Answer::default();
        assert!(!canceled.confirmed);
        assert!(!canceled.dont_show_again);

        let (finished, direct, next) = queue.complete_active(|b| crate::upload_confirmation_window::needs_multi_upload_confirmation(b.files.len(), true));
        let finished = finished.expect("canceled batch 1 removed");
        assert_eq!(finished.task.file_destination, "First");
        // Caller skips dispatching `finished` because `canceled.confirmed == false`, while batch 2 still prompts.
        assert!(direct.is_empty());
        let next = next.expect("batch 2 still prompts independently");
        assert_eq!((next.files.len(), next.task.file_destination.as_str()), (14, "Second"));
    }

    #[test]
    fn multi_upload_queue_dont_show_again_skips_prompts_for_queued_batches() {
        let mut queue = MultiUploadQueue::default();
        assert!(queue.enqueue(dummy_batch("a", 12, "One")).is_some());
        assert!(queue.enqueue(dummy_batch("b", 15, "Two")).is_none());
        assert!(queue.enqueue(dummy_batch("c", 18, "Three")).is_none());

        // Batch 1 had "Don't show again" checked so `show_multi_upload_warning` flipped to `false`.
        let (finished, direct, next) = queue.complete_active(|b| crate::upload_confirmation_window::needs_multi_upload_confirmation(b.files.len(), false));
        assert_eq!(finished.expect("batch 1 finished").task.file_destination, "One");
        assert!(next.is_none());
        assert_eq!(direct.len(), 2);
        assert_eq!((direct[0].files.len(), direct[0].task.file_destination.as_str()), (15, "Two"));
        assert_eq!((direct[1].files.len(), direct[1].task.file_destination.as_str()), (18, "Three"));
    }

    #[test]
    fn sandbox_mode_skips_text_file_save_and_keeps_downloads_out_of_personal_folder() {
        let personal = sharex_test_support::temp_path("upload-jobs-sandbox");
        let config = sharex_core::settings::ApplicationConfig::default();
        let task = TaskSettings {
            advanced_settings: Some(sharex_core::settings::TaskSettingsAdvanced {
                text_task_save_as_file: true,
                ..Default::default()
            }),
            ..Default::default()
        };

        let sandbox_paths = sharex_core::AppPaths { personal_folder: personal.clone(), portable: false, sandbox: true };
        assert_eq!(text_save_target(&sandbox_paths, &config, &task, "note.txt"), None);
        let dl_sandbox = download_target_folder(&sandbox_paths, &config, &task);
        assert!(!dl_sandbox.starts_with(&personal), "sandbox download folder {} must not be inside {}", dl_sandbox.display(), personal.display());

        let normal_paths = sharex_core::AppPaths { sandbox: false, ..sandbox_paths };
        assert!(matches!(text_save_target(&normal_paths, &config, &task, "note.txt"), Some(ExistingFile::Use(p)) if p.starts_with(personal.join("Screenshots"))));
        let dl_normal = download_target_folder(&normal_paths, &config, &task);
        assert!(dl_normal.starts_with(personal.join("Screenshots")));
        assert!(!personal.exists(), "sandbox checks must not create personal_folder");
    }
}
