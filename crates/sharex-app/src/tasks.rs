//! Capture tasks (`WorkerTask`): after a capture, the after capture tasks run in ShareX's order and the
//! result is listed in the main window.

use sharex_core::files::{file_name, file_stem};
use crate::state::AppState;
use gpui::App;
use sharex_core::settings::TaskSettings;
use sharex_core::task_helpers::{self, ExistingFile, TaskMetadata};
use sharex_core::{AfterCaptureTasks, ImageFormat, TaskJob, TaskStatus};
use sharex_l10n::{main as m, tr};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A task listed in the main window.
#[derive(Clone)]
pub struct TaskItem {
    pub id: u64,
    pub file_name: String,
    pub file_path: Option<PathBuf>,
    pub url: Option<String>,
    pub status: TaskStatus,
    pub error: Option<String>,
    /// The captured image, for the thumbnail until the task has an image file. A finished task has `kept_image` instead
    /// (`release_image`).
    pub image: Option<Arc<image::RgbaImage>>,
    /// What a finished task keeps of its image: a copy scaled down to the thumbnail, compressed ([`compressed`]).
    pub kept_image: Option<Arc<[u8]>>,
    pub thumbnail_file: Option<PathBuf>,
    pub started: chrono::DateTime<chrono::Local>,
    pub data_kind: sharex_uploaders::DataKind,
    /// The uploader's name, for the history.
    pub host: String,
    pub thumbnail_url: Option<String>,
    pub deletion_url: Option<String>,
    pub shortened_url: Option<String>,
    /// The last upload progress reported (it stays after the upload, as `TaskInfo.Progress` does), and the flag that
    /// stops the upload while it runs.
    pub progress: Option<sharex_uploaders::Progress>,
    pub upload_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The task downloads its file before it uploads (`Payload::Download`, set when the task starts), so its status is
    /// "Downloading" while the file comes. A local file that waits on a warning is "Starting", not downloading.
    pub downloading: bool,
    /// The full upload response (`TaskInfo.Result`), for inspecting in the Response window.
    pub upload_result: Option<sharex_uploaders::UploadResult>,
}

impl TaskItem {
    /// A new task row started now, with no upload yet.
    pub fn new(id: u64, file_name: String, file_path: Option<PathBuf>, kind: sharex_uploaders::DataKind, status: TaskStatus, image: Option<Arc<image::RgbaImage>>) -> Self {
        Self {
            id,
            file_name,
            file_path,
            url: None,
            status,
            error: None,
            image,
            kept_image: None,
            thumbnail_file: None,
            started: chrono::Local::now(),
            data_kind: kind,
            host: String::new(),
            thumbnail_url: None,
            deletion_url: None,
            shortened_url: None,
            progress: None,
            upload_cancel: None,
            downloading: false,
            upload_result: None,
        }
    }

    /// Whether the task holds an image, in full or as the copy a finished task keeps.
    pub fn has_image(&self) -> bool {
        self.image.is_some() || self.kept_image.is_some()
    }
}

/// `TaskHelpers.PrepareImage`: the image in the task's format with its encoder options (PNG bit depth, compression
/// level and filter, JPEG quality and subsampling, GIF palette, BMP bit depth, WebP), and, with "Use JPEG when larger
/// than" (`ImageAutoUseJPEG`), as a JPEG on white once it is larger than that many kB: at the JPEG quality, or with
/// "Auto JPEG quality" the highest of 100, 98, ... 70 that fits.
///
/// A long scrolling capture can be taller than a format allows (16,383 pixels in WebP, 65,500 in JPEG): it stays a PNG then
/// rather than being lost.
fn prepare_image(image: &image::RgbaImage, settings: &sharex_core::settings::TaskSettingsImage) -> anyhow::Result<sharex_imaging::Encoded> {
    let format = image_format(settings.image_format);
    let options = encoder_options(settings);
    let (bytes, format) = match sharex_tools::image_converter::encode_to_vec(image, &options) {
        Err(e) if format != image::ImageFormat::Png => {
            log::warn!("the image becomes a PNG instead: {e:#}");
            let options = sharex_tools::image_converter::ConvertOptions { format: sharex_tools::image_converter::ImageConverterOutputFormat::Png, ..options };
            (sharex_tools::image_converter::encode_to_vec(image, &options)?, image::ImageFormat::Png)
        }
        result => (result?, format),
    };
    let limit = u64::try_from(settings.image_auto_use_jpeg_size).unwrap_or(0) * 1000;
    if !(settings.image_auto_use_jpeg && settings.image_format != ImageFormat::JPEG && bytes.len() as u64 > limit) {
        return Ok(sharex_imaging::Encoded { bytes, format });
    }
    let jpeg = |quality: u8| {
        let options = sharex_tools::image_converter::ConvertOptions { format: sharex_tools::image_converter::ImageConverterOutputFormat::Jpeg, quality, ..options };
        sharex_tools::image_converter::encode_to_vec(image, &options)
    };
    let smaller = || -> anyhow::Result<Vec<u8>> {
        if !settings.image_auto_jpeg_quality {
            // `ImageJPEGQuality`, also when the format is WebP (whose quality is in `options.quality`).
            return jpeg(settings.image_jpeg_quality.clamp(0, 100) as u8);
        }
        // `SaveJPEGAutoQuality(image, limit, 2, 70, 100)`: the last try is kept even when it is still too large.
        let mut bytes = Vec::new();
        for quality in (70..=100u8).rev().step_by(2) {
            bytes = jpeg(quality)?;
            if bytes.len() as u64 <= limit {
                break;
            }
        }
        Ok(bytes)
    };
    Ok(match smaller() {
        Ok(bytes) => sharex_imaging::Encoded { bytes, format: image::ImageFormat::Jpeg },
        Err(e) => {
            log::warn!("the image stays as it is instead of a JPEG: {e:#}");
            sharex_imaging::Encoded { bytes, format }
        }
    })
}

/// The encoder options of `SaveImageAsStream` from the task's image settings. JPEG and the 24-bit PNG and BMP are
/// filled onto white (`FillBackground(img, Color.White)`).
fn encoder_options(settings: &sharex_core::settings::TaskSettingsImage) -> sharex_tools::image_converter::ConvertOptions {
    use sharex_core::{BMPBitDepth, GIFQuality, PNGBitDepth, SKJpegEncoderDownsample, SKPngEncoderFilterFlags};
    use sharex_tools::image_converter::{BmpBitDepth, ConvertOptions, GifQuality, ImageConverterOutputFormat as Out, JpegSubsampling, PngBitDepth, PngFilter};
    let clamp = |v: i32| v.clamp(0, 100) as u8;
    ConvertOptions {
        format: match settings.image_format {
            ImageFormat::JPEG => Out::Jpeg,
            ImageFormat::GIF => Out::Gif,
            ImageFormat::BMP => Out::Bmp,
            ImageFormat::WEBP => Out::Webp,
            ImageFormat::PNG => Out::Png,
        },
        quality: if settings.image_format == ImageFormat::WEBP { clamp(settings.image_web_p_quality) } else { clamp(settings.image_jpeg_quality) },
        webp_lossless: settings.image_web_p_lossless,
        webp_compression_effort: clamp(settings.image_web_p_compression_effort),
        // `GetPNGEncoderOptions`: a single filter as it is; a combination, `NoFilters` or anything else as
        // `AllFilters` (the encoder's per-row adaptive pick).
        png_filter: match settings.image_png_filter.single_filter() {
            Some(SKPngEncoderFilterFlags::None) => PngFilter::None,
            Some(SKPngEncoderFilterFlags::Sub) => PngFilter::Sub,
            Some(SKPngEncoderFilterFlags::Up) => PngFilter::Up,
            Some(SKPngEncoderFilterFlags::Avg) => PngFilter::Avg,
            Some(SKPngEncoderFilterFlags::Paeth) => PngFilter::Paeth,
            _ => PngFilter::AllFilters,
        },
        png_compression_level: settings.image_png_compression_level.clamp(0, 9) as u8,
        png_bit_depth: match settings.image_png_bit_depth {
            PNGBitDepth::Default => PngBitDepth::Default,
            PNGBitDepth::Automatic => PngBitDepth::Automatic,
            PNGBitDepth::Bit32 => PngBitDepth::Bit32,
            PNGBitDepth::Bit24 => PngBitDepth::Bit24,
        },
        bmp_bit_depth: match settings.image_bmp_bit_depth {
            BMPBitDepth::Automatic => BmpBitDepth::Automatic,
            BMPBitDepth::Bit32 => BmpBitDepth::Bit32,
            BMPBitDepth::Bit24 => BmpBitDepth::Bit24,
        },
        jpeg_subsampling: match settings.image_jpeg_subsampling {
            SKJpegEncoderDownsample::Downsample420 => JpegSubsampling::Downsample420,
            SKJpegEncoderDownsample::Downsample422 => JpegSubsampling::Downsample422,
            SKJpegEncoderDownsample::Downsample444 => JpegSubsampling::Downsample444,
        },
        gif_quality: match settings.image_gif_quality {
            GIFQuality::Default => GifQuality::Default,
            GIFQuality::Bit8 => GifQuality::Bit8,
            GIFQuality::Bit4 => GifQuality::Bit4,
            GIFQuality::Grayscale => GifQuality::Grayscale,
            GIFQuality::Adaptive => GifQuality::Adaptive,
        },
        background_color: image::Rgba([255, 255, 255, 255]),
    }
}

/// The extension a capture gets from the task's image format, before "Use JPEG when larger than" can change it.
pub(crate) fn capture_extension(settings: &sharex_core::settings::TaskSettingsImage) -> &'static str {
    sharex_imaging::Encoded { bytes: Vec::new(), format: image_format(settings.image_format) }.extension()
}

fn image_format(f: ImageFormat) -> image::ImageFormat {
    match f {
        ImageFormat::JPEG => image::ImageFormat::Jpeg,
        ImageFormat::WEBP => image::ImageFormat::WebP,
        ImageFormat::GIF => image::ImageFormat::Gif,
        ImageFormat::BMP => image::ImageFormat::Bmp,
        ImageFormat::PNG => image::ImageFormat::Png,
    }
}

pub use sharex_core::clipboard::{copy_file, copy_image, copy_text};
pub use sharex_core::shell::{open_path, show_in_explorer};

/// Writes a copy that failed to the log, for callers with no window of their own to say so in.
pub(crate) fn log_copy_failure(result: anyhow::Result<()>) {
    if let Err(e) = result {
        log::error!("copying to the clipboard failed: {e:#}");
    }
}

/// `FileHelpers.OpenFile`: opens the file with its program, or says it does not exist.
pub fn open_file(path: &Path, cx: &mut App) {
    sharex_ui::message_box::with_existing_file(path, open_path, cx);
}

/// `FileHelpers.OpenFolderWithFile`: opens the file's folder with it selected, or says the file does not exist.
pub fn open_folder_with_file(path: &Path, cx: &mut App) {
    sharex_ui::message_box::with_existing_file(path, show_in_explorer, cx);
}

/// Runs a captured image's task (`UploadManager.RunImageTask`): the Quick task menu first when its task is on, which
/// may replace this capture's tasks or drop the capture, then the After capture window when its task is on, which may
/// change this capture's tasks and file name or drop the capture.
pub fn run_capture_task(image: image::RgbaImage, metadata: TaskMetadata, task: TaskSettings, cx: &mut App) {
    if task.after_capture_job.contains(AfterCaptureTasks::ShowQuickTaskMenu) {
        crate::quick_task_menu::show(task, move |task, cx| run_after_quick_task_menu(image, metadata, task, cx), cx);
        return;
    }
    run_after_quick_task_menu(image, metadata, task, cx);
}

/// `RunImageTask(metadata, taskSettings, skipQuickTaskMenu: true, skipAfterCaptureWindow: true)`: the after capture
/// tasks at once (Auto capture).
pub fn run_capture_task_directly(image: image::RgbaImage, metadata: TaskMetadata, task: TaskSettings, cx: &mut App) {
    start_image_task(image, metadata, task, None, None, cx);
}

/// `DoThreadJob`: with `AutoClearClipboard`, an upload task empties the clipboard before its jobs run, so what they copy
/// (the image, a file path) stays on it.
pub(crate) fn auto_clear_clipboard(task: &TaskSettings) {
    if task.advanced().auto_clear_clipboard
        && let Err(e) = sharex_core::clipboard::clear()
    {
        log::warn!("clearing the clipboard failed: {e:#}");
    }
}

/// The worker task of an image: past the Quick task menu and the After capture window, the clipboard is cleared when it
/// uploads (`IsUploadJob`), then its after capture tasks run.
fn start_image_task(
    image: image::RgbaImage,
    metadata: TaskMetadata,
    task: TaskSettings,
    file_name: Option<String>,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    if task.after_capture_job.contains(AfterCaptureTasks::UploadImageToHost) {
        auto_clear_clipboard(&task);
    }
    run_image_task(image, metadata, task, file_name, explicit_target, cx);
}

/// `RunImageTask(metadata, taskSettings, skipQuickTaskMenu: true)`.
fn run_after_quick_task_menu(image: image::RgbaImage, metadata: TaskMetadata, task: TaskSettings, cx: &mut App) {
    if task.after_capture_job.contains(AfterCaptureTasks::ShowAfterCaptureWindow) {
        let image = Arc::new(image);
        let shown = image.clone();
        crate::after_capture_window::show(shown, metadata.clone(), task, move |task, name, target, cx| {
            let image = Arc::try_unwrap(image).unwrap_or_else(|image| (*image).clone());
            start_image_task(image, metadata, task, Some(name), target, cx);
        }, cx);
        return;
    }
    start_image_task(image, metadata, task, None, None, cx);
}

/// The editor in task mode (`AnnotateImageModern` with `taskMode`), with the Background panel open for Beautify image:
/// `done` gets the edited image, or `None` when it was cancelled.
fn open_task_editor(image: image::RgbaImage, task: &TaskSettings, background: bool, cx: &mut App, done: impl FnOnce(Option<image::RgbaImage>, &mut App) + 'static) {
    let options = task.image_editor_options();
    let config = sharex_editor::EditorConfig {
        show_file_menu: false,
        on_options: Some(crate::jobs::editor_options_saver(Some(task.clone()), options.clone())),
        services: crate::jobs::editor_services(task),
        open_background_panel: background,
        ..Default::default()
    };
    // Upload file (Ctrl+U) with Process images during file upload gets here inside the main window's update.
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        crate::photo_editor::open_in_front(cx, |cx| {
            let opening = sharex_editor::open_editor_task(image, options, config, screen, cx, done);
            cx.spawn(async move |_| {
                let opened = opening.await;
                if let Err(e) = &opened {
                    log::error!("opening the editor failed: {e:#}");
                }
                opened
            })
        });
    });
}

/// An image file uploaded with `ProcessImagesDuringFileUpload`: its after capture tasks, without the Quick task menu or
/// the After capture window (`CreateFileUploaderTask` makes it a `TaskJob.Job` directly), named `file_name` when given.
pub fn run_file_image_task(image: image::RgbaImage, task: TaskSettings, file_name: Option<String>, cx: &mut App) {
    start_image_task(image, TaskMetadata::default(), task, file_name, None, cx);
}

/// Runs the after capture tasks for a captured image (`WorkerTask.DoAfterCaptureJobs` and `DoFileJobs`).
/// `file_name` is the name typed in the After capture window, without its extension.
fn run_image_task(
    image: image::RgbaImage,
    metadata: TaskMetadata,
    task: TaskSettings,
    file_name: Option<String>,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let jobs = task.after_capture_job;
    if jobs.contains(AfterCaptureTasks::BeautifyImage) {
        // `TaskHelpers.BeautifyImage`, first in `DoAfterCaptureJobs`: the editor in task mode with the Background panel
        // open. No image (closed or cancelled) stops the task.
        let mut rest = task.clone();
        rest.after_capture_job.set(AfterCaptureTasks::BeautifyImage, false);
        open_task_editor(image, &task, true, cx, move |edited, cx| {
            if let Some(edited) = edited {
                run_image_task(edited, metadata, rest, file_name, explicit_target, cx);
            }
        });
        return;
    }
    if jobs.contains(AfterCaptureTasks::AddImageEffects) {
        // `DoAfterCaptureJobs`: the effects before Annotate image. No image (`ApplyImageEffects` returned null) stops
        // the task.
        let mut rest = task.clone();
        rest.after_capture_job.set(AfterCaptureTasks::AddImageEffects, false);
        crate::image_effects_window::apply_after_capture(image, &task, cx, move |image, cx| match image {
            Some(image) => run_image_task(image, metadata, rest, file_name, explicit_target, cx),
            None => log::error!("applying image effects resulted in an empty image"),
        });
        return;
    }
    if jobs.contains(AfterCaptureTasks::AnnotateImage) {
        // `TaskHelpers.AnnotateImage`: the editor opens in task mode and the task continues with the result.
        let mut rest = task.clone();
        rest.after_capture_job.set(AfterCaptureTasks::AnnotateImage, false);
        open_task_editor(image, &task, false, cx, move |edited, cx| {
            if let Some(edited) = edited {
                run_image_task(edited, metadata, rest, file_name, explicit_target, cx);
            }
        });
        return;
    }
    if jobs.contains(AfterCaptureTasks::OpenInPhotoEditor) {
        // `TaskHelpers.OpenPhotoEditorTask`, after Annotate image: the task goes on with the edited image, or with
        // the one it had when the editor gives none back.
        let mut rest = task.clone();
        rest.after_capture_job.set(AfterCaptureTasks::OpenInPhotoEditor, false);
        let original = image.clone();
        crate::photo_editor::open_task(
            image,
            &task,
            move |edited, cx| run_image_task(edited.unwrap_or(original), metadata, rest, file_name, explicit_target, cx),
            cx,
        );
        return;
    }

    let id = AppState::get_mut(cx).alloc_task_id();
    // One image shared by the task and the jobs below: a full screen capture is tens of MB, too much to copy.
    let image = Arc::new(image);
    // `TaskStatus.Preparing` through the after capture tasks; it is working once it uploads.
    let mut item = TaskItem::new(id, String::new(), None, sharex_uploaders::DataKind::Image, TaskStatus::Preparing, Some(image.clone()));
    let metadata = TaskMetadata { image_size: Some((image.width(), image.height())), ..metadata };

    // `CopyImage(Image, Info.FileName)`: right away, unless the alternative copy needs the file name for its HTML,
    // which is known once the image is encoded (C# names the image `.bmp` until then).
    let copy_with_name = jobs.contains(AfterCaptureTasks::CopyImageToClipboard) && sharex_core::clipboard::uses_alternative_copy_image();
    if jobs.contains(AfterCaptureTasks::CopyImageToClipboard)
        && !copy_with_name
        && let Err(e) = copy_image(&image)
    {
        log::error!("copying the image failed: {e:#}");
    }

    // `TaskHelpers.PinToScreen(Image.Copy(), TaskSettings)`: the task's Pin to screen options, placed by `Placement`.
    if jobs.contains(AfterCaptureTasks::PinToScreen) {
        crate::pin_to_screen::pin_image(image.clone(), &task, cx);
    }

    // `TaskHelpers.PrintImage(Image)`.
    if jobs.contains(AfterCaptureTasks::SendImageToPrinter) {
        crate::print::print_image(image.clone(), cx);
    }

    if !encodes_image(jobs) {
        return name_and_save(item, image, None, copy_with_name, file_name, metadata, task, explicit_target, cx);
    }
    // `PrepareImage` off the UI thread, while the task is listed: encoding a capture takes from about 17 ms (1080p
    // PNG) to 290 ms (4K JPEG) (measured, dev profile).
    list_task(&item, cx);
    let image_settings = task.image();
    let encoding = cx.background_executor().spawn({
        let image = image.clone();
        async move { prepare_image(&image, &image_settings) }
    });
    cx.spawn(async move |cx| {
        let encoded = encoding.await;
        cx.update(|cx| {
            if !crate::upload::still_wanted(item.id, cx) {
                return;
            }
            let encoded = match encoded {
                Ok(e) => Some(e),
                Err(e) => {
                    item.error = Some(format!("{e:#}"));
                    None
                }
            };
            name_and_save(item, image, encoded, copy_with_name, file_name, metadata, task, explicit_target, cx);
        });
    })
    .detach();
}

/// Names the task after its encoded image, copies the image with that name when the alternative copy is on, and
/// saves it to the screenshots folder (`SaveImageToFile`), asking first when the file exists.
#[allow(clippy::too_many_arguments)]
fn name_and_save(
    mut item: TaskItem,
    image: Arc<image::RgbaImage>,
    encoded: Option<sharex_imaging::Encoded>,
    copy_with_name: bool,
    file_name: Option<String>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let jobs = task.after_capture_job;
    let state = AppState::get_mut(cx);
    let extension = encoded.as_ref().map(|e| e.extension()).unwrap_or("png");
    item.file_name = match file_name.filter(|n| !n.is_empty()) {
        Some(name) => crate::after_capture_window::file_name_with_extension(&name, extension),
        None => task_helpers::get_file_name(&mut state.config, &task, Some(extension), &metadata),
    };
    if copy_with_name && let Err(e) = sharex_core::clipboard::copy_image_named(&image, Some(&item.file_name)) {
        log::error!("copying the image failed: {e:#}");
    }

    let target = capture_save_target(&state.paths, &state.config, &task, &metadata, &item.file_name, encoded.is_some());
    if state.paths.sandbox && encoded.is_some() && saves_to_screenshots_folder(jobs, false) {
        log::info!("Sandbox mode: skipped saving image to file: {}", item.file_name);
    }
    match target {
        // "Ask what to do": the File exists window answers while the task waits, listed, without holding up the app.
        Some(ExistingFile::Ask(path)) => {
            list_task(&item, cx);
            cx.spawn(async move |cx| {
                let chosen = cx.update(|cx| crate::file_exist_window::ask(path, cx)).recv().await.ok().flatten();
                cx.update(|cx| {
                    if crate::upload::still_wanted(item.id, cx) {
                        match (chosen, encoded) {
                            (Some(path), Some(encoded)) => save_then_continue(item, path, encoded, metadata, task, explicit_target, cx),
                            (_, encoded) => after_image_saved(item, encoded, metadata, task, explicit_target, cx),
                        }
                    }
                });
            })
            .detach();
        }
        Some(ExistingFile::Use(path)) => match encoded {
            Some(encoded) => save_then_continue(item, path, encoded, metadata, task, explicit_target, cx),
            None => after_image_saved(item, None, metadata, task, explicit_target, cx),
        },
        Some(ExistingFile::Cancel) | None => after_image_saved(item, encoded, metadata, task, explicit_target, cx),
    }
}

/// Whether the task encodes the image (`PrepareImage`): to save it, upload it, or hand its file to Analyze image.
fn encodes_image(jobs: AfterCaptureTasks) -> bool {
    [
        AfterCaptureTasks::UploadImageToHost,
        AfterCaptureTasks::SaveImageToFile,
        AfterCaptureTasks::SaveImageToFileWithDialog,
        AfterCaptureTasks::SaveThumbnailImageToFile,
        AfterCaptureTasks::AnalyzeImage,
    ]
    .into_iter()
    .any(|t| jobs.contains(t))
}

/// Whether the image is saved in the screenshots folder: `SaveImageToFile`, and `AnalyzeImage`, which opens that file.
/// Skipped in `-sandbox` mode, which writes no settings or data files.
fn saves_to_screenshots_folder(jobs: AfterCaptureTasks, sandbox: bool) -> bool {
    !sandbox && (jobs.contains(AfterCaptureTasks::SaveImageToFile) || jobs.contains(AfterCaptureTasks::AnalyzeImage))
}

/// Whether a thumbnail image is saved to disk (`SaveThumbnailImageToFile`), skipped in `-sandbox` mode.
fn saves_thumbnail_to_file(jobs: AfterCaptureTasks, sandbox: bool) -> bool {
    !sandbox && jobs.contains(AfterCaptureTasks::SaveThumbnailImageToFile)
}

/// The screenshots-folder target for a captured image, or `None` when nothing should be written to disk (including in
/// `-sandbox` mode).
fn capture_save_target(
    paths: &sharex_core::AppPaths,
    config: &sharex_core::settings::ApplicationConfig,
    task: &TaskSettings,
    metadata: &TaskMetadata,
    file_name: &str,
    has_encoded: bool,
) -> Option<ExistingFile> {
    if !has_encoded || !saves_to_screenshots_folder(task.after_capture_job, paths.sandbox) {
        return None;
    }
    let folder = task_helpers::get_screenshots_folder(paths, config, task, metadata);
    Some(task_helpers::handle_exists_file(folder.join(file_name), task.image().file_exist_action))
}

/// Lists the task in the main window while it waits for a window (File exists, Save with dialog), or updates its row.
fn list_task(item: &TaskItem, cx: &mut App) {
    let tasks = &mut AppState::get_mut(cx).tasks;
    match tasks.iter_mut().find(|t| t.id == item.id) {
        Some(t) => *t = item.clone(),
        None => tasks.push(item.clone()),
    }
    crate::main_window::refresh(cx);
}

/// Writes the encoded image to `path` off the UI thread, then goes on with [`after_image_saved`], unless the task was
/// removed from the main window meanwhile.
fn save_then_continue(
    mut item: TaskItem,
    path: PathBuf,
    encoded: sharex_imaging::Encoded,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    list_task(&item, cx);
    let writing = cx.background_executor().spawn(async move {
        let result = write_file(&path, &encoded.bytes);
        (path, encoded, result)
    });
    cx.spawn(async move |cx| {
        let (path, encoded, result) = writing.await;
        cx.update(|cx| {
            if crate::upload::still_wanted(item.id, cx) {
                saved(&mut item, path, result);
                after_image_saved(item, Some(encoded), metadata, task, explicit_target, cx);
            }
        });
    })
    .detach();
}

/// Writes the image where `HandleExistsFile` said, and makes it the task's file (`TaskInfo.FilePath`, which also
/// names the task after it).
#[cfg(test)]
fn save_image(item: &mut TaskItem, path: PathBuf, bytes: &[u8]) {
    let result = write_file(&path, bytes);
    saved(item, path, result);
}

/// Makes the written file the task's file, or the failed write the task's error.
fn saved(item: &mut TaskItem, path: PathBuf, result: anyhow::Result<()>) {
    match result {
        Ok(()) => {
            log::info!("Image saved to file: {}", path.display());
            item.file_name = file_name(&path);
            item.file_path = Some(path);
        }
        Err(e) => item.error = Some(format!("{e:#}")),
    }
}

/// The after capture tasks after `SaveImageToFile`: the Save with dialog, then the rest ([`finish_capture_task`]).
fn after_image_saved(
    mut item: TaskItem,
    encoded: Option<sharex_imaging::Encoded>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let jobs = task.after_capture_job;
    // The file the task saved on its own, before any Save with dialog: the only one an upload may delete (#135).
    let saved_path = item.file_path.clone();

    // `SaveImageToFileWithDialog` settles before the thumbnail, the file jobs and the upload, as in
    // `DoAfterCaptureJobs`, so the task's file path is final when the task completes. A cancelled dialog keeps the
    // path as it was and the task carries on, uploading the same data.
    if jobs.contains(AfterCaptureTasks::SaveImageToFileWithDialog) && encoded.is_some() {
        // `HelpersOptions.LastSaveDirectory` while it exists, else the task's folder.
        let sandbox = AppState::get(cx).paths.sandbox;
        let dir = sharex_core::paths::last_save_directory()
            .or_else(|| item.file_path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)))
            .unwrap_or_else(|| AppState::get(cx).screenshots_folder());
        if !sandbox {
            let _ = std::fs::create_dir_all(&dir);
        }
        let name = item.file_name.clone();
        let (image, image_settings) = (item.image.clone(), task.image());
        // The task is listed as working while the dialog is open.
        list_task(&item, cx);
        cx.spawn(async move |cx| {
            // The image's data, re-encoded when another format is picked: moved to the background executor for each
            // write and back.
            let encoded = std::rc::Rc::new(std::cell::RefCell::new(encoded));
            let background = cx.background_executor().clone();
            let ask = || {
                // Every image format, then All files, starting on the image's own (`SaveImageFilter` and
                // `GetSaveImageFilterIndex`).
                let mut types = sharex_ui::save_dialog::image_types();
                types.push(sharex_ui::save_dialog::FileType::all(tr(m::WorkerTask_AllFilesFilter)));
                let receiver = cx.update(|cx| sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &types, cx));
                async move { receiver.await.ok().and_then(Result::ok).flatten() }
            };
            // The legacy's error message box; a notification, so it shows with the main window hidden too.
            let report = |path: &Path, e: &anyhow::Error| {
                log::error!("saving failed: {e:#}");
                let message = format!("{}
\"{}\"", tr(m::ImageData_Write_Error_Message), path.display());
                cx.update(|cx| crate::notification::show_error(&message, cx));
            };
            // Another format picked in the dialog: the image is encoded in it, and the later steps (the upload) use
            // the same data as the saved file. Encoding and writing run off the UI thread.
            let write = |path: &Path| {
                let (path, cell, image, image_settings) = (path.to_path_buf(), encoded.clone(), image.clone(), image_settings.clone());
                let current = cell.borrow_mut().take();
                let work = background.spawn(async move {
                    let mut current = current;
                    let result = (|| -> anyhow::Result<()> {
                        if let (Some(image), Some(format)) = (&image, saved_image_format(&path))
                            && current.as_ref().is_some_and(|e| e.format != image_format(format))
                        {
                            current = Some(encode_as(image, &image_settings, format)?);
                        }
                        write_file(&path, current.as_ref().map(|e| e.bytes.as_slice()).unwrap_or_default())
                    })();
                    (current, result)
                });
                async move {
                    let (current, result) = work.await;
                    *cell.borrow_mut() = current;
                    result
                }
            };
            let chosen = save_with_dialog(ask, report, write).await;
            let encoded = encoded.borrow_mut().take();
            if let Some(folder) = chosen.as_deref().and_then(Path::parent) {
                sharex_core::paths::set_last_save_directory(folder);
            }
            let delete_path = dialog_settled(&mut item, chosen, saved_path);
            cx.update(|cx| {
                // Stopped, or cleared from the main window (`TaskManager.Remove`), while the dialog was open: the task
                // neither comes back nor uploads.
                if crate::upload::still_wanted(item.id, cx) {
                    finish_capture_task(item, encoded, delete_path, metadata, task, explicit_target, cx);
                }
            });
        })
        .detach();
    } else {
        finish_capture_task(item, encoded, saved_path, metadata, task, explicit_target, cx);
    }
}

/// `SaveImageToFileWithDialog`: asks for a path until the image is written there, or the dialog is cancelled
/// (`None`). A failed write is reported and the dialog asked again, as the legacy's `do ... while (!imageSaved)`.
/// Cancelling after a failed write keeps the task's earlier path, where the legacy keeps the path that failed.
async fn save_with_dialog<F: Future<Output = Option<PathBuf>>, W: Future<Output = anyhow::Result<()>>>(
    mut ask: impl FnMut() -> F,
    mut report: impl FnMut(&Path, &anyhow::Error),
    mut write: impl FnMut(&Path) -> W,
) -> Option<PathBuf> {
    loop {
        let path = ask().await?;
        match write(&path).await {
            Ok(()) => {
                log::info!("Image saved to file with dialog: {}", path.display());
                return Some(path);
            }
            Err(e) => report(&path, &e),
        }
    }
}

/// Takes the path the Save with dialog wrote into the task, and returns the file the `DeleteFile` task may remove
/// after the upload. A file saved in the dialog is one the user chose, so nothing may be deleted then (#135), even
/// when the dialog saved over the task's own file; a cancelled dialog keeps the task's path and its file.
fn dialog_settled(item: &mut TaskItem, chosen: Option<PathBuf>, saved_path: Option<PathBuf>) -> Option<PathBuf> {
    let Some(path) = chosen else { return saved_path };
    // `TaskInfo.FilePath` also sets `FileName`.
    item.file_name = file_name(&path);
    item.file_path = Some(path);
    None
}

/// The rest of the after capture tasks, once the file path is final: the thumbnail, the file jobs (`DoFileJobs`),
/// then the upload, or the history and the notification when nothing is uploaded. `delete_path` is the file the
/// `DeleteFile` task may remove after the upload: the one the task saved itself, never one saved in the dialog.
fn finish_capture_task(
    item: TaskItem,
    encoded: Option<sharex_imaging::Encoded>,
    delete_path: Option<PathBuf>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let jobs = task.after_capture_job;
    let sandbox = AppState::get(cx).paths.sandbox;
    let image = item.image.clone().filter(|_| encoded.is_some() && saves_thumbnail_to_file(jobs, sandbox));
    let Some(image) = image else {
        return after_thumbnail(item, encoded, delete_path, metadata, task, explicit_target, cx);
    };
    let (folder, name) = match &item.file_path {
        Some(p) => (p.parent().map(Path::to_path_buf).unwrap_or_default(), file_name(p)),
        None => {
            let state = AppState::get_mut(cx);
            (task_helpers::get_screenshots_folder(&state.paths, &state.config, &task, &metadata), item.file_name.clone())
        }
    };
    // `CreateThumbnail` puts its file through `HandleExistsFile` too.
    let Some(path) = thumbnail_path(&image, &folder, &name, &task) else {
        return after_thumbnail(item, encoded, delete_path, metadata, task, explicit_target, cx);
    };
    match task_helpers::handle_exists_file(path, task.image().file_exist_action) {
        ExistingFile::Ask(path) => {
            list_task(&item, cx);
            cx.spawn(async move |cx| {
                let chosen = cx.update(|cx| crate::file_exist_window::ask(path, cx)).recv().await.ok().flatten();
                cx.update(|cx| {
                    if crate::upload::still_wanted(item.id, cx) {
                        match chosen {
                            Some(path) => thumbnail_then_continue(item, image, path, encoded, delete_path, metadata, task, explicit_target, cx),
                            None => after_thumbnail(item, encoded, delete_path, metadata, task, explicit_target, cx),
                        }
                    }
                });
            })
            .detach();
        }
        ExistingFile::Use(path) => thumbnail_then_continue(item, image, path, encoded, delete_path, metadata, task, explicit_target, cx),
        ExistingFile::Cancel => after_thumbnail(item, encoded, delete_path, metadata, task, explicit_target, cx),
    }
}

/// Scales, encodes and writes the thumbnail off the UI thread ([`write_thumbnail`]), then goes on with
/// [`after_thumbnail`], unless the task was removed from the main window meanwhile.
#[allow(clippy::too_many_arguments)]
fn thumbnail_then_continue(
    mut item: TaskItem,
    image: Arc<image::RgbaImage>,
    path: PathBuf,
    encoded: Option<sharex_imaging::Encoded>,
    delete_path: Option<PathBuf>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    list_task(&item, cx);
    let writing = cx.background_executor().spawn({
        let task = task.clone();
        async move { write_thumbnail(&image, path, &task) }
    });
    cx.spawn(async move |cx| {
        let thumbnail = writing.await;
        cx.update(|cx| {
            if crate::upload::still_wanted(item.id, cx) {
                item.thumbnail_file = thumbnail;
                after_thumbnail(item, encoded, delete_path, metadata, task, explicit_target, cx);
            }
        });
    })
    .detach();
}

/// `DoFileJobs`' Perform actions: the task's active actions run on its file off the UI thread while it is listed as
/// working; a changed file becomes the task's file (and what it uploads), and a result file that doesn't exist stops
/// the task. Then the rest of the file jobs ([`after_actions`]).
fn after_thumbnail(
    item: TaskItem,
    encoded: Option<sharex_imaging::Encoded>,
    delete_path: Option<PathBuf>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let Some(receiver) = item.file_path.as_deref().and_then(|input| start_actions(input, &task)) else {
        return after_actions(item, encoded, delete_path, metadata, task, explicit_target, cx);
    };
    list_task(&item, cx);
    cx.spawn(async move |cx| {
        let Ok(outcome) = receiver.recv().await else { return };
        cx.update(|cx| {
            if !crate::upload::still_wanted(item.id, cx) {
                return;
            }
            let mut item = item;
            match outcome {
                Ok(None) => after_actions(item, encoded, delete_path, metadata, task, explicit_target, cx),
                Ok(Some(path)) => match std::fs::read(&path) {
                    // `LoadFileStream`: the task uploads the file the actions left, named with its extension.
                    Ok(bytes) => {
                        let format = image::ImageFormat::from_path(&path).ok().or(encoded.as_ref().map(|e| e.format)).unwrap_or(image::ImageFormat::Png);
                        let delete_path = delete_path.map(|_| path.clone());
                        take_file(&mut item, path);
                        after_actions(item, encoded.map(|_| sharex_imaging::Encoded { bytes, format }), delete_path, metadata, task, explicit_target, cx);
                    }
                    Err(e) => stop_task(item, &format!("{e:#}"), cx),
                },
                Err(missing) => stop_task(item, &format!("Action result file does not exist: \"{}\"", missing.display()), cx),
            }
        });
    })
    .detach();
}

/// Runs the task's active actions on its file, when Perform actions is on and there is a file: the receiver gets their
/// outcome ([`sharex_core::external_program::run_all`]). `None` when there is nothing to run. They run on a thread of
/// their own: an action may be a program that stays open until the user closes it, which must not hold one of the
/// executor's few threads.
fn start_actions(input: &Path, task: &TaskSettings) -> Option<async_channel::Receiver<Result<Option<PathBuf>, PathBuf>>> {
    if !task.after_capture_job.contains(AfterCaptureTasks::PerformActions) {
        return None;
    }
    let actions: Vec<_> = task.external_programs.iter().flatten().filter(|a| a.is_active).cloned().collect();
    if actions.is_empty() || !input.is_file() {
        return None;
    }
    let (sender, receiver) = async_channel::bounded(1);
    let input = input.to_path_buf();
    std::thread::spawn(move || {
        let _ = sender.send_blocking(sharex_core::external_program::run_all(&actions, &input));
    });
    Some(receiver)
}

/// Makes the file the actions left the task's file. The task keeps its name with the new file's extension, or none when
/// it has none (`ChangeFileNameExtension`).
fn take_file(item: &mut TaskItem, path: PathBuf) {
    item.file_name = Path::new(&item.file_name).with_extension(path.extension().unwrap_or_default()).to_string_lossy().into_owned();
    item.file_path = Some(path);
}

/// The file jobs after the actions (`DoFileJobs`): copy the file, its path or its folder, show it in the folder, and
/// for an image (`EDataType.Image`) Analyze image and Scan QR code.
fn file_side_jobs(path: &Path, task: &TaskSettings, is_image: bool, cx: &mut App) {
    let jobs = task.after_capture_job;
    if jobs.contains(AfterCaptureTasks::CopyFileToClipboard) {
        log_copy_failure(copy_file(path));
    } else if jobs.contains(AfterCaptureTasks::CopyFilePathToClipboard) {
        log_copy_failure(copy_text(&path.to_string_lossy()));
    } else if jobs.contains(AfterCaptureTasks::CopyFolderPathToClipboard) {
        log_copy_failure(copy_text(&path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()));
    }
    if jobs.contains(AfterCaptureTasks::ShowInExplorer) {
        show_in_explorer(path);
    }
    // `TaskHelpers.AnalyzeImage(FilePath, TaskSettings)`.
    if is_image && jobs.contains(AfterCaptureTasks::AnalyzeImage) {
        crate::analyze_image_window::show(Some(path.to_path_buf()), task, cx);
    }
    // `TaskHelpers.OpenQRCodeScanFromImageFile(FilePath)`.
    if is_image && jobs.contains(AfterCaptureTasks::ScanQRCode) {
        crate::qr_code_window::show(crate::qr_code_window::Start::ImageFile(path.to_path_buf()), cx);
    }
}

/// `DoFileJobs` for a file upload with `UseAfterCaptureTasksDuringFileUpload`: the task's active actions on the file
/// (on a thread of their own), then the other file jobs. `done` gets the file the upload carries on with, or `None`
/// when an action's result is missing and the task stops.
pub(crate) fn file_upload_jobs(path: PathBuf, task: TaskSettings, is_image: bool, cx: &mut App, done: impl FnOnce(Option<PathBuf>, &mut App) + 'static) {
    let Some(receiver) = start_actions(&path, &task) else {
        file_side_jobs(&path, &task, is_image, cx);
        return done(Some(path), cx);
    };
    cx.spawn(async move |cx| {
        let Ok(outcome) = receiver.recv().await else { return };
        cx.update(|cx| match outcome {
            Ok(changed) => {
                let path = changed.unwrap_or(path);
                file_side_jobs(&path, &task, is_image, cx);
                done(Some(path), cx);
            }
            Err(missing) => {
                log::warn!("upload stopped: action result file does not exist: \"{}\"", missing.display());
                done(None, cx);
            }
        });
    })
    .detach();
}

/// `WorkerTask.CreateFileJobTask` for a file ShareX made itself (a screen recording). The task is listed as working
/// while the file jobs run ([`file_upload_jobs`]: the active actions, then copy, show in the folder, and Analyze image
/// and Scan QR code for an image). Then it uploads the file, or adds it to the history and notifies, with the
/// TaskCompleted sound, when nothing is uploaded. A missing action result file stops the task, as in `DoFileJobs`.
pub(crate) fn run_file_job(
    path: PathBuf,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let kind = crate::upload_jobs::find_data_type(&path, &task);
    let id = AppState::get_mut(cx).alloc_task_id();
    let file_name = file_name(&path);
    let item = TaskItem::new(id, file_name, Some(path.clone()), kind, TaskStatus::Working, None);
    list_task(&item, cx);
    let is_image = kind == sharex_uploaders::DataKind::Image;
    file_upload_jobs(path, task.clone(), is_image, cx, move |path, cx| {
        if !crate::upload::still_wanted(item.id, cx) {
            return;
        }
        let mut item = item;
        let Some(path) = path else {
            return stop_task(item, "an action's result file does not exist", cx);
        };
        if item.file_path.as_deref() != Some(path.as_path()) {
            take_file(&mut item, path.clone());
        }
        // Disable upload is `upload::start`'s check (`IsUploadAllowed`), which also shows the message.
        if !task.after_capture_job.contains(AfterCaptureTasks::UploadImageToHost) {
            return finish_file_job(item, &metadata, &task, cx);
        }
        // Still working, with the file the actions left, until the upload takes it over.
        list_task(&item, cx);
        // A recording can be gigabytes: it is read as it is sent, not loaded here. Its size is read off the UI thread.
        let source = path.clone();
        let reading = cx.background_executor().spawn(async move { sharex_uploaders::UploadData::from_file(source) });
        cx.spawn(async move |cx| {
            let read = reading.await;
            cx.update(|cx| {
                if !crate::upload::still_wanted(item.id, cx) {
                    return;
                }
                match read {
                    Ok(data) => {
                        let payload = crate::upload::Payload::Data(kind, data);
                        crate::upload::start_with_target(item.id, payload, TaskJob::Job, task, Some(path), metadata, explicit_target, cx);
                    }
                    Err(e) => {
                        log::error!("reading {} to upload it failed: {e}", path.display());
                        finish_file_job(item, &metadata, &task, cx);
                    }
                }
            });
        })
        .detach();
    });
}

/// The end of a file job that uploads nothing: the history, the notification and the TaskCompleted sound.
fn finish_file_job(mut item: TaskItem, metadata: &TaskMetadata, task: &TaskSettings, cx: &mut App) {
    item.status = TaskStatus::Completed;
    list_task(&item, cx);
    add_to_history(&item, history_kind(item.data_kind), "", metadata, cx);
    notify_capture_done(&item, task, cx);
    crate::main_window::refresh(cx);
    task_completed(cx);
}

/// The history item type of a task's data (`HistoryItem.Type`, the `EDataType` name).
pub(crate) fn history_kind(kind: sharex_uploaders::DataKind) -> &'static str {
    match kind {
        sharex_uploaders::DataKind::Image => "Image",
        sharex_uploaders::DataKind::Text => "Text",
        sharex_uploaders::DataKind::File => "File",
    }
}

/// `StopRequested`: the task ends stopped, without uploading or reaching the history.
pub(crate) fn stop_task(mut item: TaskItem, reason: &str, cx: &mut App) {
    log::warn!("task stopped: {reason}");
    item.status = TaskStatus::Stopped;
    list_task(&item, cx);
    release_image(item.id, cx);
    task_completed(cx);
}

/// Whether any task is queued or running (`TaskManager.IsBusy`).
pub fn any_busy(cx: &App) -> bool {
    AppState::get(cx).tasks.iter().any(|t| is_busy(t.status))
}

/// Whether a task with `status` still counts as busy (`WorkerTask.IsBusy`): queued, preparing, working or stopping.
pub(crate) fn is_busy(status: TaskStatus) -> bool {
    status == TaskStatus::InQueue || is_working(status)
}

/// Whether a task with `status` is under way and counts against `UploadLimit` (`WorkerTask.IsWorking`): preparing,
/// working or stopping, not queued.
pub(crate) fn is_working(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Preparing | TaskStatus::Working | TaskStatus::Stopping)
}

/// `StartupOptions.AutoClose`, from the command line ShareX started with.
static AUTO_CLOSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets `-AutoClose` for this run ([`task_completed`]).
pub fn set_auto_close(on: bool) {
    AUTO_CLOSE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// `TaskManager.Task_TaskCompleted`: once a task ends and no other task is queued or running (`!IsBusy`), ShareX exits
/// when it was started with `-AutoClose`; otherwise the next queued task starts, and with
/// `SaveSettingsAfterTaskCompleted` the settings are saved.
pub fn task_completed(cx: &mut App) {
    // After the caller is done with the task, which it may still look up in the list.
    cx.defer(trim_task_list);
    if !any_busy(cx) && AUTO_CLOSE.load(std::sync::atomic::Ordering::Relaxed) {
        // A capture still waiting for its picture is a task to come.
        if crate::screen_grab::after_pending(cx, task_completed) {
            return;
        }
        // After the caller is done with the task (its history entry, its notification).
        cx.defer(crate::exit);
        return;
    }
    // `StartTasks`: a freed slot starts the next queued task.
    crate::upload::start_queued(cx);
    if any_busy(cx) {
        return;
    }
    if AppState::get(cx).config.save_settings_after_task_completed {
        AppState::get_mut(cx).save();
    }
    // A task done from the tray (a hotkey capture uploaded) leaves ShareX idle without a window closing.
    crate::idle_trim::schedule(cx);
}

/// `TaskManager.TrimTaskList`: with "Limit how many finished tasks stay in the main window" on, takes the oldest
/// finished tasks over the limit off the list. Their recent tasks (the tray menu) and history stay. Not while the
/// Application settings window is open: its number box sets the limit at every key, so a half typed number would remove
/// tasks that the whole one keeps. The window trims the list when it closes.
pub(crate) fn trim_task_list(cx: &mut App) {
    let state = AppState::get(cx);
    if !state.config.task_list_limit_enabled || crate::app_settings::is_open(cx) {
        return;
    }
    let over = over_limit(&state.tasks, usize::try_from(state.config.task_list_limit).unwrap_or(0));
    if over.is_empty() {
        return;
    }
    AppState::get_mut(cx).tasks.retain(|t| !over.contains(&t.id));
    crate::main_window::refresh(cx);
}

/// The oldest finished tasks beyond the last `limit`. Failed tasks are not among them, so an error stays until the user
/// removes it, nor are queued and running ones.
fn over_limit(tasks: &[TaskItem], limit: usize) -> std::collections::HashSet<u64> {
    let finished = |t: &&TaskItem| matches!(t.status, TaskStatus::Completed | TaskStatus::Stopped | TaskStatus::History);
    tasks.iter().rev().filter(finished).skip(limit).map(|t| t.id).collect()
}

/// `WorkerTask.Dispose` (`KeepImage` off) and `ThumbnailItemViewModel.RefreshFromOwnedImage`: a finished task lets go
/// of its full captured image and keeps a copy scaled down to the thumbnail instead, as the legacy scales the image
/// to the thumbnail and disposes it. A full screen capture is tens of MB, and the task stays listed until it is
/// removed. The copy is compressed, as even a scaled one is up to 4 MB of pixels at 200%. It is what the thumbnail comes from when the task has no image file (clipboard only, upload only, a
/// deleted, cancelled or failed save), and when its file is deleted before the thumbnail was ever drawn (the window
/// hidden in the tray, the card scrolled out of view, or the window closed and reopened). A task whose image file is
/// on disk keeps a copy at the configured thumbnail size; one without keeps the largest the settings allow, so the
/// thumbnail can still be rebuilt when its size changes. A toast or After upload window still showing the image holds
/// its own reference.
pub(crate) fn release_image(id: u64, cx: &mut App) {
    let scale = crate::main_window::thumbnail_scale(cx);
    let size = AppState::get(cx).config.thumbnail_size;
    let Some((image, bound)) = release_plan(&AppState::get(cx).tasks, id, size, scale) else {
        return;
    };
    let original = Arc::downgrade(&image);
    // A full screen capture takes a while to scale: off the UI thread, and the full image is dropped when it is done.
    let work = sharex_ui::large_stack::spawn_fallible("task-release-image", move || kept_copy(&image, bound));
    cx.spawn(async move |cx| match work.await {
        Ok(kept) => cx.update(|cx| {
            install_kept(&mut AppState::get_mut(cx).tasks, id, &original, kept);
        }),
        Err(e) => log::warn!("task image: {e:#}"),
    })
    .detach();
}

/// The image of task `id` to scale down, and the pixel box to scale it within: the configured thumbnail size when the
/// task's image file is on disk (the file test is the one `MainWindow::task_thumbnail` uses to read the thumbnail from
/// the file, so the two must stay the same), or the largest thumbnail size otherwise. `None` when the task is gone or
/// has no full image.
fn release_plan(tasks: &[TaskItem], id: u64, size: sharex_core::drawing::DSize, scale: f32) -> Option<(Arc<image::RgbaImage>, (u32, u32))> {
    use crate::main_window::thumbnails::{largest_thumbnail_pixels, thumbnail_pixels};
    let task = tasks.iter().find(|t| t.id == id)?;
    let image = task.image.as_ref()?;
    let has_file = task.file_path.as_deref().is_some_and(|p| sharex_core::files::is_image_file(p) && p.is_file());
    let bound = if has_file { thumbnail_pixels(size, scale) } else { largest_thumbnail_pixels(size, scale) };
    Some((image.clone(), bound))
}

/// The copy of `image` a finished task keeps: scaled down to fit `bound`, and [`compressed`].
fn kept_copy(image: &image::RgbaImage, bound: (u32, u32)) -> anyhow::Result<Arc<[u8]>> {
    let small = crate::main_window::thumbnails::shrunk_for_thumbnail(image, bound);
    compressed(small.as_ref().unwrap_or(image))
}

/// `image` as a JPEG, or as a PNG when it has transparency, which a JPEG can't hold. Read back with
/// [`sharex_imaging::load_image_from_memory`].
fn compressed(image: &image::RgbaImage) -> anyhow::Result<Arc<[u8]>> {
    let opaque = image.pixels().all(|p| p[3] == 255);
    let format = if opaque { image::ImageFormat::Jpeg } else { image::ImageFormat::Png };
    Ok(sharex_imaging::encode(image, format, KEPT_IMAGE_QUALITY)?.into())
}

/// The JPEG quality of [`compressed`]: high, as the thumbnail is the picture's only copy when the task has no file.
const KEPT_IMAGE_QUALITY: u8 = 90;

/// Makes `kept` the image of task `id`, dropping the task's reference to the full `original`. Not when the task is
/// gone or has another image since.
fn install_kept(tasks: &mut [TaskItem], id: u64, original: &std::sync::Weak<image::RgbaImage>, kept: Arc<[u8]>) -> bool {
    match tasks.iter_mut().find(|t| t.id == id) {
        Some(t) if t.image.as_ref().is_some_and(|i| std::ptr::eq(Arc::as_ptr(i), original.as_ptr())) => {
            t.image = None;
            t.kept_image = Some(kept);
            true
        }
        _ => false,
    }
}

/// [`file_side_jobs`] for a capture that has no file: only the ones that work on its image. Analyze image, whose file the
/// `-sandbox` mode does not write, and Scan QR code, which C# skips without a file, so on its own it did nothing.
fn image_side_jobs(image: Arc<image::RgbaImage>, task: &TaskSettings, cx: &mut App) {
    if task.after_capture_job.contains(AfterCaptureTasks::AnalyzeImage) {
        crate::analyze_image_window::show_image(image.clone(), task, cx);
    }
    if task.after_capture_job.contains(AfterCaptureTasks::ScanQRCode) {
        crate::qr_code_window::show(crate::qr_code_window::Start::Image(image), cx);
    }
}

/// The rest of the file jobs (`DoFileJobs`), then the upload, or the history and the notification when nothing is
/// uploaded.
fn after_actions(
    item: TaskItem,
    encoded: Option<sharex_imaging::Encoded>,
    delete_path: Option<PathBuf>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    if let Some(path) = item.file_path.clone() {
        file_side_jobs(&path, &task, true, cx);
    } else if let Some(image) = item.image.clone() {
        image_side_jobs(image, &task, cx);
    }
    // `DoOCR`: the OCR window on the task's image (or the silent OCR), which the task waits for before it uploads.
    if task.after_capture_job.contains(AfterCaptureTasks::DoOCR)
        && let Some(image) = item.image.clone()
    {
        list_task(&item, cx);
        let rest = task.clone();
        let on_closed: crate::ocr_window::OnClosed = Box::new(move |_, cx| {
            if crate::upload::still_wanted(item.id, cx) {
                after_ocr(item, encoded, delete_path, metadata, rest, explicit_target, cx);
            }
        });
        crate::ocr_window::ocr_image(image, None, task, Some(on_closed), cx);
        return;
    }
    after_ocr(item, encoded, delete_path, metadata, task, explicit_target, cx);
}

/// The upload, or the history and the notification when nothing is uploaded.
fn after_ocr(
    mut item: TaskItem,
    encoded: Option<sharex_imaging::Encoded>,
    delete_path: Option<PathBuf>,
    metadata: TaskMetadata,
    task: TaskSettings,
    explicit_target: Option<sharex_uploaders::RouteTarget>,
    cx: &mut App,
) {
    let jobs = task.after_capture_job;
    let uploads = jobs.contains(AfterCaptureTasks::UploadImageToHost);
    // Also when the file could not be saved, which is reported on its own (`ImageData.Write`); without its data
    // (it could not be encoded) there is nothing to send.
    let upload_data = uploads.then_some(encoded).flatten().map(|e| sharex_uploaders::UploadData::from(e.bytes));
    if upload_data.is_some()
        && let Some(error) = item.error.take()
    {
        log::error!("saving failed: {error}");
        let message = format!("{}\n{error}", tr(m::ImageData_Write_Error_Message));
        crate::notification::show_error(&message, cx);
    }
    item.status = if item.error.is_some() { TaskStatus::Failed } else { TaskStatus::Completed };
    list_task(&item, cx);
    match upload_data {
        Some(data) => crate::upload::start_with_target(
            item.id,
            crate::upload::Payload::Data(sharex_uploaders::DataKind::Image, data),
            // The capture job (`TaskJob.Job`).
            TaskJob::Job,
            task.clone(),
            delete_path,
            metadata,
            explicit_target,
            cx,
        ),
        None => {
            // The legacy deletes the saved file even when nothing is uploaded; it is kept here, and said so
            // (issue #135).
            if jobs.contains(AfterCaptureTasks::DeleteFile)
                && let Some(path) = &item.file_path
            {
                log::info!("File kept, nothing was uploaded: {}", path.display());
            }
            add_to_history(&item, "Image", "", &metadata, cx);
            notify_capture_done(&item, &task, cx);
            release_image(item.id, cx);
            task_completed(cx);
        }
    }
}

/// The notification of a capture task that uploaded nothing (`TaskManager.Task_TaskCompleted`): the saved file and
/// the image, or the error. An image that was neither saved nor uploaded, such as one only copied to the
/// clipboard, still gets a notification showing the image.
fn notify_capture_done(item: &TaskItem, task: &TaskSettings, cx: &mut App) {
    let general = task.general();
    if let Some(error) = &item.error {
        crate::sound::play(sharex_core::NotificationSound::Error, task);
        crate::notification::show_task_error(&general, error, cx);
        return;
    }
    let file = item.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // The TaskCompleted sound plays for a task with a result (`hasResult`): here, its file.
    if !file.is_empty() {
        crate::sound::play(sharex_core::NotificationSound::TaskCompleted, task);
    }
    let format = task.advanced().balloon_tip_content_format;
    let text = if file.is_empty() || format.is_empty() {
        file
    } else {
        crate::upload::parse_upload_info(&format, item, &sharex_uploaders::UploadResult::default(), 0)
    };
    let result = crate::notification::TaskResult { text, url: None, file_path: item.file_path.clone(), image: item.image.clone() };
    crate::notification::show_task_completed(&general, result, cx);
}

/// `SkiaImageHelpers.TryGetImageFormat`: the image format a file name's extension names, in any case; `None` for
/// any other extension, which keeps the task's own format.
fn saved_image_format(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => ImageFormat::PNG,
        "jpg" | "jpeg" | "jpe" | "jfif" => ImageFormat::JPEG,
        "webp" => ImageFormat::WEBP,
        "gif" => ImageFormat::GIF,
        "bmp" => ImageFormat::BMP,
        _ => return None,
    })
}

/// `TaskHelpers.SaveImageAsStream(img, format, taskSettings)`: the image in `format` with the task's encoder options,
/// never switched to JPEG for its size.
fn encode_as(image: &image::RgbaImage, settings: &sharex_core::settings::TaskSettingsImage, format: ImageFormat) -> anyhow::Result<sharex_imaging::Encoded> {
    let settings = sharex_core::settings::TaskSettingsImage { image_format: format, ..settings.clone() };
    let bytes = sharex_tools::image_converter::encode_to_vec(image, &encoder_options(&settings))?;
    Ok(sharex_imaging::Encoded { bytes, format: image_format(format) })
}

fn write_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| sharex_imaging::write_file(path, bytes));
    task_helpers::path_settled(path);
    Ok(result?)
}

/// `TaskHelpers.CreateThumbnail`'s file: `<name>-thumbnail.jpg` beside the image, or `None` when the task makes no
/// thumbnail (no size set, or an image no larger than it with `ThumbnailCheckSize`).
fn thumbnail_path(image: &image::RgbaImage, folder: &Path, file_name: &str, task: &TaskSettings) -> Option<PathBuf> {
    let s = task.image();
    let (tw, th) = (s.thumbnail_width.max(0) as u32, s.thumbnail_height.max(0) as u32);
    if tw == 0 && th == 0 {
        return None;
    }
    if s.thumbnail_check_size && !(image.width() > tw && image.height() > th) {
        return None;
    }
    let stem = file_stem(file_name);
    Some(folder.join(format!("{stem}{}.jpg", s.thumbnail_name)))
}

/// `TaskHelpers.CreateThumbnail`: a JPEG at most `ThumbnailWidth` x `ThumbnailHeight`, written to `path`.
fn write_thumbnail(image: &image::RgbaImage, path: PathBuf, task: &TaskSettings) -> Option<PathBuf> {
    let s = task.image();
    let (tw, th) = (s.thumbnail_width.max(0) as u32, s.thumbnail_height.max(0) as u32);
    let (w, h) = (image.width() as f32, image.height() as f32);
    let scale = match (tw, th) {
        (0, th) => th as f32 / h,
        (tw, 0) => tw as f32 / w,
        (tw, th) => (tw as f32 / w).min(th as f32 / h),
    };
    let (nw, nh) = (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1));
    let thumb = sharex_imaging::resize_filtered(image, nw, nh, image::imageops::FilterType::CatmullRom);
    match sharex_imaging::encode(&thumb, image::ImageFormat::Jpeg, 90).and_then(|bytes| write_file(&path, &bytes)) {
        Ok(()) => Some(path),
        Err(e) => {
            log::error!("saving the thumbnail {} failed: {e:#}", path.display());
            None
        }
    }
}

/// Records a finished task in `History.db` (`TaskManager` with `HistorySaveTasks`), on a background thread.
pub fn add_to_history(item: &TaskItem, kind: &str, host: &str, metadata: &TaskMetadata, cx: &mut App) {
    add_to_history_with_tags(item, kind, host, metadata, &[], cx);
}

/// Whether finished tasks should be persisted to `History.db`: disabled when `HistorySaveTasks` is off or in `-sandbox`
/// mode.
fn should_record_history(state: &AppState) -> bool {
    state.config.history_save_tasks && !state.paths.sandbox
}

/// Same as [`add_to_history`], additionally attaching extra key-value tags (such as R008 §3.8 route and
/// instance metadata) without changing the `History.db` schema.
pub fn add_to_history_with_tags(
    item: &TaskItem,
    kind: &str,
    host: &str,
    metadata: &TaskMetadata,
    extra_tags: &[(String, String)],
    cx: &mut App,
) {
    // `TaskManager.Task_TaskCompleted`: a task with a file or a link joins the recent tasks, history or not.
    crate::recent_tasks::add(item, cx);
    let state = AppState::get(cx);
    if !should_record_history(state) {
        return;
    }
    let url = item.url.clone().unwrap_or_default();
    let file_path = item.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // Only tasks with a result (URL or file) are recorded; with `HistoryCheckURL` only uploads.
    if (url.is_empty() && file_path.is_empty()) || (state.config.history_check_url && url.is_empty()) {
        return;
    }
    let mut history_item = sharex_history::HistoryItem {
        file_name: item.file_name.clone(),
        file_path,
        date_time: Some(sharex_history::now()),
        kind: kind.to_string(),
        host: host.to_string(),
        url,
        thumbnail_url: item.thumbnail_url.clone().unwrap_or_default(),
        deletion_url: item.deletion_url.clone().unwrap_or_default(),
        shortened_url: item.shortened_url.clone().unwrap_or_default(),
        ..Default::default()
    };
    if let Some(t) = metadata.window_title.clone().filter(|t| !t.is_empty()) {
        history_item.tags.insert("WindowTitle".into(), Some(t));
    }
    if let Some(p) = metadata.process_name.clone().filter(|p| !p.is_empty()) {
        history_item.tags.insert("ProcessName".into(), Some(p));
    }
    for (k, v) in extra_tags {
        if !k.is_empty() && !v.is_empty() {
            history_item.tags.insert(k.clone(), Some(v.clone()));
        }
    }
    // `StartHistoryOCR`: with Save OCR text to history, a captured image's text goes in the `OCR` tag, on one line so
    // it stays one line in the tag editor.
    let ocr_image = (state.config.history_save_ocr_text && item.data_kind == sharex_uploaders::DataKind::Image).then(|| item.image.clone()).flatten();
    let path = state.paths.history_file();
    // Downloaded script models are used when they are there; nothing is asked or downloaded here.
    let downloaded_models = state.paths.models_folder();
    let (failed, failure) = async_channel::bounded(1);
    let write = std::thread::spawn(move || {
        if let Some(image) = ocr_image.filter(|_| !CLOSING.load(std::sync::atomic::Ordering::Relaxed)) {
            match sharex_ocr::recognize(&image, &downloaded_models) {
                Ok(result) => {
                    let text = result.text(true, true, " ");
                    if !text.trim().is_empty() {
                        history_item.tags.insert("OCR".into(), Some(text));
                    }
                }
                // The item is still added without its text, e.g. when the OCR models are missing.
                Err(e) => log::error!("OCR for history failed: {e:#}"),
            }
        }
        let result = sharex_history::History::open(&path).and_then(|mut h| h.append(std::slice::from_mut(&mut history_item)));
        if let Err(e) = result {
            log::error!("adding to the history failed: {e:#}");
            let _ = failed.try_send(format!("{}\n\n{e:#}", path.display()));
        }
    });
    cx.spawn(async move |cx| {
        if let Ok(text) = failure.recv().await {
            // Rust only: `AppendHistoryItems` only logs it, so the C# app never gets to its `e.ShowError()`.
            cx.update(|cx| crate::notification::show_error(&text, cx));
        }
    })
    .detach();
    let mut writes = HISTORY_WRITES.lock().unwrap_or_else(|e| e.into_inner());
    writes.retain(|write| !write.is_finished());
    writes.push(write);
}

/// The threads adding tasks to the history, which ShareX waits for as it closes.
static HISTORY_WRITES: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());
/// ShareX is closing: an entry that is still to be made does not wait for its text to be read.
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Waits until the tasks that ended are in the history, but not for long.
pub fn finish_history_writes() {
    CLOSING.store(true, std::sync::atomic::Ordering::Relaxed);
    let writes = std::mem::take(&mut *HISTORY_WRITES.lock().unwrap_or_else(|e| e.into_inner()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while writes.iter().any(|write| !write.is_finished()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    use crate::test_support::temp_dir;

    fn noisy(w: u32, h: u32) -> image::RgbaImage {
        let mut seed = 7u32;
        image::RgbaImage::from_fn(w, h, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let b = seed.to_le_bytes();
            image::Rgba([b[0], b[1], b[2], 255])
        })
    }

    #[test]
    fn captures_are_encoded_with_the_tasks_image_settings() {
        use sharex_core::settings::TaskSettingsImage;
        let image = noisy(64, 64);
        // A 24-bit PNG has no alpha channel (colour type 2 in IHDR), the default keeps it (6).
        let png = |depth| prepare_image(&image, &TaskSettingsImage { image_png_bit_depth: depth, image_auto_use_jpeg: false, ..Default::default() }).unwrap();
        assert_eq!(png(sharex_core::PNGBitDepth::Bit24).bytes[25], 2);
        assert_eq!(png(sharex_core::PNGBitDepth::Default).bytes[25], 6);
        // A 32-bit BMP.
        let bmp = prepare_image(&image, &TaskSettingsImage { image_format: ImageFormat::BMP, image_bmp_bit_depth: sharex_core::BMPBitDepth::Bit32, ..Default::default() }).unwrap();
        assert_eq!(u16::from_le_bytes([bmp.bytes[28], bmp.bytes[29]]), 32);
        assert_eq!(bmp.format, image::ImageFormat::Bmp);
    }

    #[test]
    fn a_large_capture_becomes_a_jpeg_of_the_best_quality_that_fits() {
        use sharex_core::settings::TaskSettingsImage;
        let image = noisy(200, 200);
        // Over 1 kB as a PNG: a JPEG instead, at the JPEG quality.
        let fixed = prepare_image(&image, &TaskSettingsImage { image_auto_use_jpeg: true, image_auto_use_jpeg_size: 1, image_jpeg_quality: 90, ..Default::default() }).unwrap();
        assert_eq!(fixed.format, image::ImageFormat::Jpeg);
        // With auto quality and room for some quality below 100, the result fits under the limit.
        let jpeg_options = |q| sharex_tools::image_converter::ConvertOptions { format: sharex_tools::image_converter::ImageConverterOutputFormat::Jpeg, quality: q, ..encoder_options(&TaskSettingsImage::default()) };
        let at = |q| sharex_tools::image_converter::encode_to_vec(&image, &jpeg_options(q)).unwrap().len();
        let limit_kb = (at(80) as u64).div_ceil(1000) as i32;
        let auto = prepare_image(&image, &TaskSettingsImage { image_auto_use_jpeg: true, image_auto_use_jpeg_size: limit_kb, image_auto_jpeg_quality: true, ..Default::default() }).unwrap();
        assert_eq!(auto.format, image::ImageFormat::Jpeg);
        assert!(auto.bytes.len() as u64 <= limit_kb as u64 * 1000, "{} > {limit_kb} kB", auto.bytes.len());
        // Small enough as a PNG: left as it is.
        let small = prepare_image(&noisy(2, 2), &TaskSettingsImage { image_auto_use_jpeg: true, image_auto_use_jpeg_size: 1000, ..Default::default() }).unwrap();
        assert_eq!(small.format, image::ImageFormat::Png);
        // A WebP task falls back to a JPEG at the JPEG quality, not the WebP quality.
        let webp = prepare_image(&image, &TaskSettingsImage { image_format: ImageFormat::WEBP, image_web_p_quality: 10, image_jpeg_quality: 90, image_auto_use_jpeg: true, image_auto_use_jpeg_size: 1, ..Default::default() }).unwrap();
        assert_eq!(webp.format, image::ImageFormat::Jpeg);
        assert_eq!(webp.bytes, fixed.bytes);
    }

    #[test]
    fn a_capture_too_tall_for_its_format_is_kept_as_a_png() {
        use sharex_core::settings::TaskSettingsImage;
        let settings = |format| TaskSettingsImage { image_format: format, image_auto_use_jpeg_size: 1, ..Default::default() };
        // Over 1 kB, so a JPEG is wanted, which takes 65,500 rows.
        let very_tall = noisy(2, 70_000);
        for format in [ImageFormat::PNG, ImageFormat::JPEG, ImageFormat::WEBP] {
            assert_eq!(prepare_image(&very_tall, &settings(format)).unwrap().format, image::ImageFormat::Png, "{format:?}");
        }
        // WebP takes 16,383 rows, but a JPEG still does.
        assert_eq!(prepare_image(&noisy(2, 20_000), &settings(ImageFormat::WEBP)).unwrap().format, image::ImageFormat::Jpeg);
    }

    #[test]
    fn png_filter_flags_reach_the_encoder_as_csharp_passes_them() {
        use sharex_core::settings::TaskSettingsImage;
        use sharex_core::SKPngEncoderFilterFlags as F;
        use sharex_tools::image_converter::PngFilter;
        let filter = |flags| encoder_options(&TaskSettingsImage { image_png_filter: flags, ..Default::default() }).png_filter;
        assert_eq!(filter(F::None), PngFilter::None);
        assert_eq!(filter(F::Sub), PngFilter::Sub);
        assert_eq!(filter(F::Up), PngFilter::Up);
        assert_eq!(filter(F::Avg), PngFilter::Avg);
        assert_eq!(filter(F::Paeth), PngFilter::Paeth);
        // `GetPNGEncoderOptions` gives Skia `AllFilters` for anything that isn't one filter.
        for flags in [F::AllFilters, F::NoFilters, F::from_bits(F::Avg.bits() | F::Paeth.bits()), F::from_bits(9)] {
            assert_eq!(filter(flags), PngFilter::AllFilters, "{flags:?}");
        }
    }

    #[test]
    fn analyze_image_saves_the_capture_for_its_window() {
        let analyze = AfterCaptureTasks::AnalyzeImage;
        assert!(encodes_image(analyze) && saves_to_screenshots_folder(analyze, false));
        assert!(!saves_to_screenshots_folder(analyze, true));
        // The QR code scan reads the task's file, so on its own nothing is saved, as in `DoAfterCaptureJobs`.
        assert!(!encodes_image(AfterCaptureTasks::ScanQRCode));
        assert!(encodes_image(AfterCaptureTasks::UploadImageToHost) && !saves_to_screenshots_folder(AfterCaptureTasks::UploadImageToHost, false));
        assert!(saves_to_screenshots_folder(AfterCaptureTasks::SaveImageToFile, false));
        assert!(!saves_to_screenshots_folder(AfterCaptureTasks::SaveImageToFile, true));
    }

    #[test]
    fn sandbox_mode_skips_saving_captures_thumbnails_and_history_to_personal_folder() {
        let base = sharex_test_support::temp_path("tasks-sandbox");
        let personal = base.join("ShareX");
        let paths = sharex_core::AppPaths { personal_folder: personal.clone(), portable: false, sandbox: true };

        let mut state = AppState::load(paths.clone());
        state.paths.create_folders(&state.screenshots_folder());
        state.save();
        assert!(!personal.exists(), "sandbox startup/save must not create personal_folder");

        // Default task (`CopyImageToClipboard | SaveImageToFile`) plus thumbnail and analyze flags.
        let mut task = state.default_task_settings();
        assert!(task.after_capture_job.contains(AfterCaptureTasks::CopyImageToClipboard));
        assert!(task.after_capture_job.contains(AfterCaptureTasks::SaveImageToFile));

        let image = noisy(16, 16);
        let encoded = prepare_image(&image, &task.image()).unwrap();
        let metadata = TaskMetadata { image_size: Some(image.dimensions()), ..Default::default() };
        let file_name = task_helpers::get_file_name(&mut state.config, &task, Some(encoded.extension()), &metadata);

        // In sandbox mode, disk save targets and thumbnail saves are skipped, AnalyzeImage falls back to in-memory,
        // and history recording is disabled.
        assert_eq!(capture_save_target(&state.paths, &state.config, &task, &metadata, &file_name, true), None);
        task.after_capture_job |= AfterCaptureTasks::SaveThumbnailImageToFile | AfterCaptureTasks::AnalyzeImage | AfterCaptureTasks::UploadImageToHost;
        assert_eq!(capture_save_target(&state.paths, &state.config, &task, &metadata, &file_name, true), None);

        assert!(!saves_thumbnail_to_file(task.after_capture_job, true));
        assert!(saves_thumbnail_to_file(task.after_capture_job, false));
        assert!(!should_record_history(&state));

        // The in-memory task preview still works when `file_path` is `None`.
        let mut tasks = vec![big(1, None)];
        release(&mut tasks, 1, sharex_core::drawing::DSize { width: 200, height: 150 }, 1.0);
        assert!(tasks[0].file_path.is_none());
        assert_eq!(dimensions(&tasks[0]), Some((500, 141)));

        // Non-sandbox mode still resolves a target under `personal_folder/Screenshots/...` and records history.
        state.paths.sandbox = false;
        assert!(should_record_history(&state));
        let normal_target = capture_save_target(&state.paths, &state.config, &task, &metadata, &file_name, true);
        match normal_target {
            Some(ExistingFile::Use(path)) => assert!(path.starts_with(personal.join("Screenshots")), "{}", path.display()),
            other => panic!("expected screenshots target outside sandbox, got {other:?}"),
        }

        // Still nothing created inside `personal_folder`.
        assert!(!personal.exists(), "sandbox capture must leave personal_folder untouched");
    }

    fn poll<F: Future>(f: std::pin::Pin<&mut F>) -> Poll<F::Output> {
        f.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn captured(id: u64, file_path: Option<PathBuf>) -> TaskItem {
        TaskItem { id, status: TaskStatus::Completed, image: Some(Arc::new(image::RgbaImage::new(4, 4))), ..item(file_path) }
    }

    fn big(id: u64, file_path: Option<PathBuf>) -> TaskItem {
        TaskItem { image: Some(Arc::new(image::RgbaImage::new(5120, 1440))), ..captured(id, file_path) }
    }

    /// What `release_image` does to the listed task `id`, without the background executor.
    fn release(tasks: &mut [TaskItem], id: u64, size: sharex_core::drawing::DSize, scale: f32) {
        if let Some((full, bound)) = release_plan(tasks, id, size, scale) {
            let original = Arc::downgrade(&full);
            let kept = kept_copy(&full, bound).unwrap();
            drop(full);
            assert!(install_kept(tasks, id, &original, kept));
        }
    }

    /// The copy a finished task keeps, read back.
    fn kept(task: &TaskItem) -> Option<image::RgbaImage> {
        task.kept_image.as_ref().map(|bytes| sharex_imaging::load_image_from_memory(bytes).unwrap())
    }

    /// The size of the image a task holds: the full one, else the copy it keeps.
    fn dimensions(task: &TaskItem) -> Option<(u32, u32)> {
        task.image.as_ref().map(|i| i.dimensions()).or_else(|| kept(task).map(|i| i.dimensions()))
    }

    #[test]
    fn no_file_finishes_scale_the_captured_image_to_the_largest_thumbnail() {
        let dir = temp_dir("release-no-file");
        let default_size = sharex_core::drawing::DSize { width: 200, height: 150 };

        // Save + upload + Delete file: `delete_captured_file` removes the file before `release_image` runs.
        let mut deleted_after_upload = big(2, None);
        let deleted_path = dir.join("deleted.png");
        save_image(&mut deleted_after_upload, deleted_path.clone(), b"png");
        assert_eq!(deleted_after_upload.file_path.as_deref(), Some(deleted_path.as_path()));
        std::fs::remove_file(&deleted_path).unwrap();

        // Cancelled Save with dialog / cancelled File exists dialog leaves `file_path` as `None`.
        let mut cancelled_save = big(3, None);
        assert_eq!(dialog_settled(&mut cancelled_save, None, None), None);
        assert!(cancelled_save.file_path.is_none());

        // Failed save (`save_image` to a directory fails and sets `error`, leaving `file_path` as `None`).
        let mut failed_save = big(4, None);
        save_image(&mut failed_save, dir.clone(), b"png");
        assert!(failed_save.error.is_some());
        assert!(failed_save.file_path.is_none());

        // Failed encode sets `error` and `TaskStatus::Failed`, with no file.
        let failed_encode = TaskItem { status: TaskStatus::Failed, error: Some("encode failed".into()), ..big(5, None) };

        // Non-image file on disk: the thumbnail cannot come from it.
        let text = dir.join("capture.txt");
        std::fs::write(&text, b"text").unwrap();

        let mut tasks = vec![
            // Clipboard-only or upload-only (including clipboard image uploads): no file.
            big(1, None),
            deleted_after_upload,
            cancelled_save,
            failed_save,
            failed_encode,
            big(6, Some(text)),
        ];
        let full_weaks: Vec<_> = tasks.iter().map(|t| Arc::downgrade(t.image.as_ref().unwrap())).collect();
        for id in 1..=6 {
            release(&mut tasks, id, default_size, 2.0);
        }
        // 5120 x 1440 scaled within 1000 x 1000 (500 x 500 max layout at 200%) keeping aspect ratio, full dropped.
        for (task, weak) in tasks.iter().zip(full_weaks) {
            assert_eq!(dimensions(task), Some((1000, 281)), "task {}", task.id);
            assert!(weak.upgrade().is_none(), "task {} still holds the full image", task.id);
        }
    }

    #[test]
    fn a_saved_capture_keeps_a_thumbnail_copy_for_a_missing_file() {
        let dir = temp_dir("release-saved");
        let saved = dir.join("capture.png");
        let mut task = big(1, None);
        save_image(&mut task, saved.clone(), b"png");
        assert_eq!(task.file_path.as_deref(), Some(saved.as_path()));
        let full_weak = Arc::downgrade(task.image.as_ref().unwrap());
        let mut tasks = vec![task];

        // 5120 x 1440 scaled within 400 x 300 (200 x 150 at 200%, 112.5 rounds half to even = 112).
        release(&mut tasks, 1, sharex_core::drawing::DSize { width: 200, height: 150 }, 2.0);
        assert_eq!(dimensions(&tasks[0]), Some((400, 112)));
        assert!(full_weak.upgrade().is_none(), "the full 5120 x 1440 image is dropped");
        // Even if the file is later deleted externally before any thumbnail was drawn, the scaled copy remains.
        std::fs::remove_file(&saved).unwrap();
        assert_eq!(dimensions(&tasks[0]), Some((400, 112)));
    }

    #[test]
    fn a_task_whose_image_fits_a_thumbnail_keeps_its_size() {
        let default_size = sharex_core::drawing::DSize { width: 200, height: 150 };
        let mut tasks = vec![captured(1, None)];
        release(&mut tasks, 1, default_size, 2.0);
        assert!(tasks[0].image.is_none() && tasks[0].has_image());
        assert_eq!(dimensions(&tasks[0]), Some((4, 4)));
        // A second release (a stopped task released again) has nothing more to do, nor has one of a task not listed.
        assert!(release_plan(&tasks, 1, default_size, 2.0).is_none());
        assert!(release_plan(&tasks, 99, default_size, 2.0).is_none());
    }

    /// A sandbox's state with `tasks`, listed from 1, and the limit.
    fn limited(tasks: &[TaskStatus], limit: i32, cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("task-list-limit");
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let mut state = AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
            state.config.task_list_limit_enabled = true;
            state.config.task_list_limit = limit;
            state.tasks = (1..).zip(tasks).map(|(id, status)| TaskItem { id, status: *status, ..item(None) }).collect();
            cx.set_global(state);
        });
    }

    fn listed(cx: &mut gpui::TestAppContext) -> Vec<u64> {
        cx.update(|cx| AppState::get(cx).tasks.iter().map(|t| t.id).collect())
    }

    #[gpui::test]
    fn a_completed_task_takes_the_oldest_finished_ones_over_the_limit_off_the_list(cx: &mut gpui::TestAppContext) {
        use TaskStatus::{Completed, Failed, History, InQueue, Stopped, Working};
        let tasks = [History, Failed, Completed, Working, Stopped, InQueue, Completed];
        for (limit, left) in [(2, &[2, 4, 5, 6, 7][..]), (0, &[2, 4, 6]), (-1, &[2, 4, 6]), (4, &[1, 2, 3, 4, 5, 6, 7])] {
            limited(&tasks, limit, cx);
            cx.update(|cx| {
                task_completed(cx);
                assert_eq!(AppState::get(cx).tasks.len(), 7, "only once the caller is done");
            });
            assert_eq!(listed(cx), left, "limit {limit}");
        }
        limited(&tasks, 0, cx);
        cx.update(|cx| {
            AppState::get_mut(cx).config.task_list_limit_enabled = false;
            task_completed(cx);
        });
        assert_eq!(listed(cx).len(), 7, "the limit is off");
    }

    #[gpui::test]
    fn the_list_keeps_its_tasks_until_application_settings_closes(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        limited(&[TaskStatus::Completed; 5], 1, cx);
        cx.update(crate::app_settings::open);
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        // A task ends with only the first digit of the limit typed.
        cx.update(task_completed);
        assert_eq!(listed(cx).len(), 5);
        cx.update(|cx| AppState::get_mut(cx).config.task_list_limit = 3);
        cx.windows()[0].update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        assert_eq!(listed(cx), [3, 4, 5]);
    }

    #[test]
    fn a_kept_image_is_compressed_and_keeps_its_transparency() {
        // Flat areas with lines in them, as a screenshot has.
        let shot = |alpha: u8| image::RgbaImage::from_fn(900, 900, |x, y| {
            let c = if y % 20 < 2 && x % 7 < 4 { 40 } else { 240 };
            image::Rgba([c, c, 250, if x < 450 { alpha } else { 255 }])
        });
        for alpha in [255, 0, 128] {
            let full = shot(alpha);
            let mut tasks = vec![TaskItem { image: Some(Arc::new(full.clone())), ..captured(1, None) }];
            release(&mut tasks, 1, sharex_core::drawing::DSize { width: 200, height: 150 }, 2.0);
            let bytes = tasks[0].kept_image.as_ref().unwrap().len();
            assert!(bytes * 4 < full.as_raw().len(), "alpha {alpha}: {bytes} bytes");
            let kept = kept(&tasks[0]).unwrap();
            let same_alpha = kept.pixels().zip(full.pixels()).all(|(a, b)| a[3] == b[3]);
            assert!(same_alpha && kept.dimensions() == (900, 900), "alpha {alpha}");
        }
    }

    #[test]
    fn the_full_image_is_dropped_but_a_toast_showing_it_keeps_its_own_reference() {
        let mut tasks = vec![big(1, None)];
        let shown = tasks[0].image.clone().unwrap();
        let weak = Arc::downgrade(&shown);
        release(&mut tasks, 1, sharex_core::drawing::DSize { width: 200, height: 150 }, 2.0);
        // The toast is the only one left holding the full image.
        assert_eq!((shown.dimensions(), Arc::strong_count(&shown)), ((5120, 1440), 1));
        assert_eq!(dimensions(&tasks[0]), Some((1000, 281)));
        drop(shown);
        assert!(weak.upgrade().is_none(), "the task's own reference to the full image is gone");
    }

    #[test]
    fn a_scaled_image_is_not_installed_over_another_one() {
        let mut tasks = vec![big(1, None)];
        let (full, bound) = release_plan(&tasks, 1, sharex_core::drawing::DSize { width: 200, height: 150 }, 2.0).unwrap();
        let original = Arc::downgrade(&full);
        let kept = kept_copy(&full, bound).unwrap();
        drop(full);
        // The task got another image, or was removed, while the copy was scaled.
        tasks[0].image = Some(Arc::new(image::RgbaImage::new(5120, 1440)));
        assert!(!install_kept(&mut tasks, 1, &original, kept.clone()));
        assert_eq!(dimensions(&tasks[0]), Some((5120, 1440)));
        assert!(!install_kept(&mut tasks, 99, &original, kept));
    }

    #[test]
    fn the_thumbnail_can_be_rebuilt_from_the_kept_copy_when_its_size_changes() {
        use crate::main_window::thumbnails::{largest_thumbnail_pixels, preview_size, shrunk_for_thumbnail};
        let default_size = sharex_core::drawing::DSize { width: 200, height: 150 };
        let mut tasks = vec![big(1, None)];
        release(&mut tasks, 1, default_size, 2.0);
        let kept = kept(&tasks[0]).unwrap();
        assert_eq!(kept.dimensions(), (1000, 281));
        // The thumbnail size set to 500 x 400 at 200%, and to 100 x 80 at 100%: the copy still has the pixels for both
        // (`task_thumbnail` scales it to the box, never larger than the copy).
        for (w, h, expected) in [(1000, 800, (1000, 281)), (400, 300, (400, 112)), (100, 80, (100, 28))] {
            let (tw, th) = preview_size(kept.width(), kept.height(), w, h);
            let rebuilt = image::imageops::thumbnail(&kept, tw, th);
            assert_eq!(rebuilt.dimensions(), expected);
        }
        let max_bound = largest_thumbnail_pixels(default_size, 2.0);
        assert_eq!(max_bound, (1000, 1000));
        assert!(shrunk_for_thumbnail(&kept, max_bound).is_none());
    }

    #[test]
    fn the_task_continues_only_once_the_dialog_settles() {
        // The rest of the task (thumbnail, file jobs, upload) runs after `save_with_dialog` returns, so it must
        // stay pending while the dialog is open and return the path the user picked once it closes.
        let dir = temp_dir("order");
        let picked = dir.join("picked.png");
        let (tx, rx) = async_channel::bounded::<Option<PathBuf>>(1);
        let mut save = pin!(save_with_dialog(
            || {
                let rx = rx.clone();
                async move { rx.recv().await.ok().flatten() }
            },
            |_, e| panic!("unexpected write error: {e:#}"),
            |path: &Path| std::future::ready(write_file(path, b"image")),
        ));
        assert!(poll(save.as_mut()).is_pending());
        assert!(!picked.exists(), "nothing is written while the dialog is open");
        tx.try_send(Some(picked.clone())).unwrap();
        assert_eq!(poll(save.as_mut()), Poll::Ready(Some(picked.clone())));
        assert_eq!(std::fs::read(&picked).unwrap(), b"image");
    }

    #[test]
    fn a_save_as_another_format_is_encoded_in_it() {
        // `TryGetImageFormat`: the extension, in any case, picks the format; any other keeps the task's.
        assert_eq!(saved_image_format(Path::new("a/b.JPEG")), Some(ImageFormat::JPEG));
        assert_eq!(saved_image_format(Path::new("b.jfif")), Some(ImageFormat::JPEG));
        assert_eq!(saved_image_format(Path::new("b.webp")), Some(ImageFormat::WEBP));
        assert_eq!(saved_image_format(Path::new("b.tiff")), None);
        assert_eq!(saved_image_format(Path::new("b")), None);
        let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 20, 30, 255]));
        let settings = sharex_core::settings::TaskSettingsImage::default();
        for (format, magic) in [(ImageFormat::JPEG, &b"\xFF\xD8"[..]), (ImageFormat::BMP, &b"BM"[..]), (ImageFormat::GIF, &b"GIF8"[..]), (ImageFormat::PNG, &b"\x89PNG"[..])] {
            let encoded = encode_as(&image, &settings, format).unwrap();
            assert!(encoded.bytes.starts_with(magic), "{format:?}");
            assert_eq!(encoded.format, image_format(format));
        }
    }

    #[test]
    fn a_cancelled_dialog_saves_nothing() {
        let asked = Cell::new(0);
        let save = pin!(save_with_dialog(
            || {
                asked.set(asked.get() + 1);
                async { None }
            },
            |_, e| panic!("unexpected write error: {e:#}"),
            |path: &Path| std::future::ready(write_file(path, b"image")),
        ));
        assert_eq!(poll(save), Poll::Ready(None));
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn a_failed_write_asks_again() {
        // `do ... while (!imageSaved)`: the error is shown and the dialog opens again until a write succeeds.
        let dir = temp_dir("retry");
        // A path below an existing file cannot be written.
        let blocker = dir.join("file");
        std::fs::write(&blocker, b"").unwrap();
        let answers = RefCell::new(vec![Some(dir.join("ok.png")), Some(blocker.join("bad.png"))]);
        let reported = RefCell::new(Vec::new());
        let save = pin!(save_with_dialog(
            || {
                let answer = answers.borrow_mut().pop().flatten();
                async move { answer }
            },
            |path, _| reported.borrow_mut().push(path.to_path_buf()),
            |path: &Path| std::future::ready(write_file(path, b"image")),
        ));
        assert_eq!(poll(save), Poll::Ready(Some(dir.join("ok.png"))));
        assert_eq!(*reported.borrow(), vec![blocker.join("bad.png")]);
    }

    fn item(file_path: Option<PathBuf>) -> TaskItem {
        TaskItem::new(1, "auto.png".into(), file_path, sharex_uploaders::DataKind::Image, TaskStatus::Working, None)
    }

    #[test]
    fn a_file_saved_in_the_dialog_is_never_deleted() {
        let auto = PathBuf::from("shots").join("auto.png");
        // Saved over the task's own file: still the user's choice, so the upload deletes nothing.
        let mut task = item(Some(auto.clone()));
        assert_eq!(dialog_settled(&mut task, Some(auto.clone()), Some(auto.clone())), None);
        // Saved elsewhere: the task now points at that file, under its name.
        let picked = PathBuf::from("picked").join("mine.png");
        let mut task = item(Some(auto.clone()));
        assert_eq!(dialog_settled(&mut task, Some(picked.clone()), Some(auto.clone())), None);
        assert_eq!(task.file_path, Some(picked));
        assert_eq!(task.file_name, "mine.png");
    }

    #[test]
    fn a_cancelled_dialog_keeps_the_task_file() {
        let auto = PathBuf::from("shots").join("auto.png");
        let mut task = item(Some(auto.clone()));
        assert_eq!(dialog_settled(&mut task, None, Some(auto.clone())), Some(auto.clone()));
        assert_eq!(task.file_path, Some(auto));
        assert_eq!(task.file_name, "auto.png");
    }
}
