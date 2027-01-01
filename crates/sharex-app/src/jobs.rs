//! Running jobs (`TaskHelpers.ExecuteJob`): what hotkeys, workflows, menus and the tray start.

use crate::screen_recording::start_stop_recording;
use crate::state::AppState;
use crate::tasks;
use gpui::App;
use sharex_capture::{PixelRect, Screenshot};
use sharex_core::enums::{ScreenRecordOutput as Output, ScreenRecordStartMethod as Start};
use sharex_core::settings::{ApplicationConfig, TaskSettings};
use sharex_core::task_helpers::TaskMetadata;
use sharex_core::HotkeyType;
use sharex_editor::{SaveDone, SaveOutcome};
use sharex_l10n::{main as m, tr};
use std::time::Duration;

/// How long a closed notification is given to leave the screen before a capture reads it (one or two frames; GPUI
/// closes windows asynchronously outside Windows).
const NOTIFICATION_GONE: Duration = Duration::from_millis(50);

/// Closes the notification on screen and holds new ones until the capture has read the screen; returns whether one
/// was closed.
fn hold_notifications(cx: &mut App) -> bool {
    crate::notification::hold(cx);
    crate::notification::close_active(cx)
}

/// Runs `job` with `task` (resolved against the defaults), or with the default task settings.
pub fn execute_job(job: HotkeyType, task: Option<TaskSettings>, cx: &mut App) {
    execute_job_with_file(job, task, None, cx);
}

/// Runs `job` with `task` and an optional existing file path from the command line (`TaskHelpers.ExecuteJob`).
pub fn execute_job_with_file(job: HotkeyType, task: Option<TaskSettings>, file_path: Option<std::path::PathBuf>, cx: &mut App) {
    let task = match task {
        Some(t) => AppState::get(cx).resolve(&t),
        None => {
            let mut t = AppState::get(cx).default_task_settings();
            t.job = job;
            t
        }
    };
    log::info!("executing job: {}", job.name());
    match job {
        HotkeyType::PrintScreen => capture(CaptureKind::Fullscreen, task, false, cx),
        HotkeyType::ActiveWindow => capture(CaptureKind::ActiveWindow, task, false, cx),
        HotkeyType::CustomWindow => custom_window(task, cx),
        HotkeyType::ActiveWindowTopMost => {
            // `MakeActiveWindowTopMost`.
            if sharex_capture::toggle_foreground_topmost() {
                crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &task);
            }
        }
        HotkeyType::ActiveMonitor => capture(CaptureKind::ActiveMonitor, task, false, cx),
        HotkeyType::SpecificMonitor => capture(CaptureKind::SpecificMonitor, task, false, cx),
        HotkeyType::RectangleRegion => capture(CaptureKind::Region, task, false, cx),
        HotkeyType::RectangleTransparent => transparent_region(task, cx),
        HotkeyType::CustomRegion => capture(CaptureKind::CustomRegion, task, false, cx),
        HotkeyType::LastRegion => capture(CaptureKind::LastRegion, task, false, cx),
        HotkeyType::ScrollingCapture => crate::scrolling_capture_window::start_stop(task, cx),
        HotkeyType::AutoCapture => crate::auto_capture_window::show(task, cx),
        HotkeyType::StartAutoCapture => crate::auto_capture_window::start(task, cx),
        HotkeyType::StopAutoCapture => crate::auto_capture_window::stop(cx),
        HotkeyType::ScreenRecorder => start_stop_recording(Output::Video, Start::Region, task, cx),
        HotkeyType::ScreenRecorderActiveWindow => start_stop_recording(Output::Video, Start::ActiveWindow, task, cx),
        HotkeyType::ScreenRecorderCustomRegion => start_stop_recording(Output::Video, Start::CustomRegion, task, cx),
        HotkeyType::StartScreenRecorder => start_stop_recording(Output::Video, Start::LastRegion, task, cx),
        HotkeyType::ScreenRecorderGIF => start_stop_recording(Output::GIF, Start::Region, task, cx),
        HotkeyType::ScreenRecorderGIFActiveWindow => start_stop_recording(Output::GIF, Start::ActiveWindow, task, cx),
        HotkeyType::ScreenRecorderGIFCustomRegion => start_stop_recording(Output::GIF, Start::CustomRegion, task, cx),
        HotkeyType::StartScreenRecorderGIF => start_stop_recording(Output::GIF, Start::LastRegion, task, cx),
        HotkeyType::StopScreenRecording => crate::screen_recording::stop_recording(cx),
        HotkeyType::PauseScreenRecording => crate::screen_recording::pause_resume_recording(cx),
        HotkeyType::AbortScreenRecording => crate::screen_recording::abort_recording(cx),
        HotkeyType::ImageEditor => match file_path {
            Some(ref path) => annotate_image_from_file_with_options(path, Some(task.clone()), task.image_editor_options(), cx),
            None => open_image_editor(cx),
        },
        // `OpenPhotoEditor(filePath, safeTaskSettings)`.
        HotkeyType::PhotoEditor => crate::photo_editor::open(file_path.clone().into_iter().collect(), None, Some(task.clone()), cx),
        // The Pixel editor is not part of the Rust app: a hotkey or workflow kept from older settings
        // does nothing.
        HotkeyType::PixelEditor => {}
        HotkeyType::ClassicRuler => classic_ruler(&task, cx),
        HotkeyType::OpenHistory => crate::history::open_history(cx),
        HotkeyType::Ruler => crate::ruler::open(cx),
        HotkeyType::ImageBeautifier => open_image_beautifier(file_path.clone(), task.clone(), cx),
        // `MouseHighlighterManager.Toggle` with the task's tools settings.
        HotkeyType::MouseHighlighter => crate::mouse_highlighter::toggle(&task.tools().mouse_highlighter_options, cx),
        HotkeyType::ImageComparer => crate::image_comparer_window::show(cx),
        // `OpenBackgroundRemover` with the task's tools settings.
        HotkeyType::BackgroundRemover => crate::background_remover_window::show(&task, cx),
        HotkeyType::BorderlessWindow => crate::borderless_window_window::show(&task, cx),
        HotkeyType::ActiveWindowBorderless => crate::borderless_window_window::toggle_active_window(&task, cx),
        // `OpenQRCode`, or the scan of a file passed in (`OpenQRCodeScanFromImageFile`).
        HotkeyType::QRCode => match file_path.clone() {
            Some(path) => crate::qr_code_window::show(crate::qr_code_window::Start::ImageFile(path), cx),
            None => crate::qr_code_window::open(cx),
        },
        // `AnalyzeImage(filePath)` or `AnalyzeImage()`, with the task's tools settings.
        HotkeyType::AnalyzeImage => crate::analyze_image_window::show(file_path.clone(), &task, cx),
        // `OCRImage(filePath)`, or `OCRImage()`: a region first.
        HotkeyType::OCR => match file_path.clone() {
            Some(path) => crate::ocr_window::ocr_file(path, task.clone(), cx),
            None => crate::ocr_window::ocr_region(task.clone(), cx),
        },
        HotkeyType::QRCodeDecodeFromScreen => crate::qr_code_window::show(crate::qr_code_window::Start::ScanScreen, cx),
        HotkeyType::QRCodeScanRegion => crate::qr_code_window::show(crate::qr_code_window::Start::ScanRegion, cx),
        HotkeyType::ColorPicker => crate::color_picker_window::show(&task, cx),
        HotkeyType::ScreenColorPicker => crate::screen_color_picker::open(&task, cx),
        HotkeyType::ImageResizer => crate::image_resizer_window::show(Vec::new(), cx),
        HotkeyType::ImageSplitter => crate::image_splitter_window::show(cx),
        HotkeyType::ImageCombiner => crate::image_combiner_window::show(Vec::new(), task, cx),
        HotkeyType::ImageConverter => crate::image_converter_window::show(Vec::new(), cx),
        HotkeyType::IconConverter => crate::icon_converter_window::show(cx),
        HotkeyType::ImageThumbnailer => crate::image_thumbnailer_window::show(cx),
        HotkeyType::VideoThumbnailer => crate::video_thumbnailer_window::show(task, cx),
        // `OpenVideoConverter(filePath)`.
        HotkeyType::VideoConverter => crate::video_converter_window::show(file_path.clone(), task, cx),
        // `OpenAnimatedGifTrimmer(filePath, safeTaskSettings)`.
        HotkeyType::AnimatedGifTrimmer => crate::animated_gif_trimmer_window::show(file_path.clone(), task, cx),
        // `OpenVideoTrimmer(safeTaskSettings, filePath)`.
        HotkeyType::VideoTrimmer => crate::video_trimmer::open(file_path.clone(), Some(task), cx),
        HotkeyType::VideoEditor => crate::video_editor::open(file_path.clone().into_iter().collect(), Some(task), cx),
        HotkeyType::AudioEditor => crate::audio_editor::open(file_path.clone().into_iter().collect(), Some(task), cx),
        HotkeyType::ImageWatermark => crate::image_watermark_window::show(cx),
        // `OpenImageEffects(filePath)`, or the file dialog first.
        HotkeyType::ImageEffects => crate::image_effects_window::show_tool(file_path.clone(), Some(task.clone()), cx),
        // `OpenImageViewer(filePath)` for a file that exists, else the file picker.
        HotkeyType::ImageViewer => match file_path {
            Some(path) if path.is_file() => crate::image_viewer::show_file(&path, cx),
            Some(_) => {}
            None => crate::image_viewer::show_picker(cx),
        },
        HotkeyType::PinToScreen => match file_path {
            Some(ref path) => crate::pin_to_screen::pin_file(path, &task, cx),
            None => crate::pin_to_screen::show_startup(task, cx),
        },
        HotkeyType::PinToScreenFromScreen => crate::pin_to_screen::pin_from_screen(task, cx),
        HotkeyType::PinToScreenFromClipboard => crate::pin_to_screen::pin_from_clipboard(task, cx),
        HotkeyType::PinToScreenFromFile => match file_path {
            Some(ref path) => crate::pin_to_screen::pin_file(path, &task, cx),
            None => crate::pin_to_screen::pin_from_file(task, cx),
        },
        HotkeyType::PinToScreenCloseAll => crate::pin_to_screen::close_all(cx),
        HotkeyType::NetworkMonitor => crate::network_monitor_window::show(cx),
        HotkeyType::MonitorTest => crate::monitor_test_window::show(cx),
        HotkeyType::ClipboardViewer => crate::clipboard_viewer_window::show(cx),
        HotkeyType::HashCheck => crate::hash_checker_window::show(file_path, &task, cx),
        HotkeyType::Metadata => crate::metadata_window::show(file_path, cx),
        HotkeyType::StripMetadata => match file_path {
            Some(path) => strip_metadata(path, task.clone(), cx),
            None => strip_metadata_dialog(task.clone(), cx),
        },
        HotkeyType::FileUpload => match file_path {
            Some(path) => crate::upload_jobs::upload_file(path, task, cx),
            None => crate::upload_jobs::upload_file_dialog(task, cx),
        },
        HotkeyType::FolderUpload => crate::upload_jobs::upload_folder_dialog(task, cx),
        HotkeyType::IndexFolder => crate::directory_indexer_window::index_folder_dialog(cx),
        HotkeyType::ClipboardUpload => crate::upload_jobs::clipboard_upload(task, cx),
        HotkeyType::ClipboardUploadWithContentViewer => crate::upload_dialogs::show_clipboard_upload(task, cx),
        HotkeyType::UploadText => crate::upload_dialogs::show_text_upload(task, cx),
        HotkeyType::UploadURL => crate::upload_dialogs::show_url_upload(task, cx),
        HotkeyType::DragDropUpload => crate::drag_drop_upload::show(Some(task), cx),
        HotkeyType::ShortenURL => crate::upload_dialogs::show_shorten_url(task, cx),
        HotkeyType::StopUploads => crate::upload::stop_all(cx),
        HotkeyType::OpenImageHistory => crate::history::open_image_history(cx),
        HotkeyType::OpenMainWindow => crate::main_window::activate(cx),
        HotkeyType::InspectWindow => crate::inspect_window::show(cx),
        HotkeyType::OpenScreenshotsFolder => {
            // `TaskHelpers.OpenScreenshotsFolder`: the sub folder when it exists, else the parent folder.
            let state = AppState::get(cx);
            let sub = sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, &TaskSettings::default(), &sharex_core::task_helpers::TaskMetadata::default());
            let folder = screenshots_folder_to_open(sub, state.screenshots_folder());
            if !state.paths.sandbox {
                let _ = std::fs::create_dir_all(&folder);
            }
            if folder.is_dir() {
                tasks::open_path(&folder);
            }
        }
        HotkeyType::DisableHotkeys => {
            let disabled = !AppState::get(cx).config.disable_hotkeys;
            crate::hotkeys::set_disabled(disabled, cx);
            let text = if disabled { m::TaskHelpers_ToggleHotkeys_Hotkeys_disabled_ } else { m::TaskHelpers_ToggleHotkeys_Hotkeys_enabled_ };
            crate::notification::show_task_tip(&task.general(), tr(text), "ShareX", None, cx);
        }
        HotkeyType::ExitShareX => crate::force_close(cx),
        HotkeyType::ToggleActionsToolbar => crate::actions_toolbar::toggle(cx),
        HotkeyType::ToggleTrayMenu => {
            let p = sharex_capture::cursor_position().or_else(sharex_ui::native::pointer_position).unwrap_or((0, 0));
            crate::tray_menu::show(p, cx);
        }
        HotkeyType::None => {}
    }
}

/// Held by a job that [`execute_job_awaited`] runs, for as long as `TaskHelpers.ExecuteJob` would await it. Dropping
/// it says the job is done, however it ended: finished, failed, cancelled, or its window closed.
pub struct JobDone(#[allow(dead_code)] async_channel::Sender<()>);

/// Waits for a [`JobDone`] to be dropped.
pub struct JobWait(async_channel::Receiver<()>);

impl JobDone {
    pub fn new() -> (JobDone, JobWait) {
        let (tx, rx) = async_channel::bounded(1);
        (JobDone(tx), JobWait(rx))
    }
}

impl JobWait {
    /// Whether the job is done already.
    pub fn is_done(&self) -> bool {
        self.0.is_closed()
    }

    pub async fn wait(self) {
        let _ = self.0.recv().await;
    }
}

/// `await TaskHelpers.ExecuteJob(job)` with the default task settings: runs `job` and drops `done` when C# would stop
/// awaiting it. Only the jobs C# awaits hold it: the Text upload, URL upload and Shorten URL dialogs until they close,
/// and Pin to screen (from screen) until the region is picked or the capture cancelled. Every other job starts its
/// capture, tool or window without being awaited, so `done` is dropped before this returns. (C# also awaits Scrolling
/// capture, whose `StartStopAsync` returns once the window is posted, and OCR until its window closes; here the OCR
/// window opens without being awaited.)
pub fn execute_job_awaited(job: HotkeyType, done: JobDone, cx: &mut App) {
    let mut task = AppState::get(cx).default_task_settings();
    task.job = job;
    match job {
        HotkeyType::UploadText | HotkeyType::UploadURL | HotkeyType::ShortenURL => {
            log::info!("executing job: {}", job.name());
            crate::upload_dialogs::show_for_job(job, task, done, cx);
        }
        HotkeyType::PinToScreenFromScreen => {
            log::info!("executing job: {}", job.name());
            crate::pin_to_screen::pin_from_screen_until(task, Some(done), cx);
        }
        _ => execute_job(job, None, cx),
    }
}

/// Identifies a monitor selected from the menu across differing enumeration orders (xcap/RandR vs Wayland registry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorTarget {
    pub id: u32,
    pub name: String,
    pub bounds: PixelRect,
}

fn identities_compatible(monitor: &sharex_capture::MonitorInfo, target: &MonitorTarget) -> bool {
    let id_ok = target.id == 0 || monitor.id == 0 || monitor.id == target.id;
    let name_ok = target.name.is_empty() || monitor.name.is_empty() || monitor.name == target.name;
    id_ok && name_ok
}

fn resolve_monitor<'a>(monitors: &'a [sharex_capture::MonitorInfo], target: &MonitorTarget) -> Option<&'a sharex_capture::MonitorInfo> {
    let unique = |matches: Vec<&'a sharex_capture::MonitorInfo>| (matches.len() == 1).then(|| matches[0]);
    if target.id != 0
        && let Some(found) = unique(monitors.iter().filter(|m| m.id == target.id && identities_compatible(m, target)).collect())
    {
        return Some(found);
    }
    if !target.name.is_empty()
        && let Some(found) = unique(monitors.iter().filter(|m| m.name == target.name && identities_compatible(m, target)).collect())
    {
        return Some(found);
    }
    if target.bounds.width > 0
        && target.bounds.height > 0
        && let Some(found) = unique(monitors.iter().filter(|m| m.bounds == target.bounds && identities_compatible(m, target)).collect())
    {
        return Some(found);
    }
    None
}

/// The monitor `HotkeyType::SpecificMonitor` captures: the one chosen for the hotkey, else the primary one (the
/// first where the system names none). `None` when the chosen one isn't connected: no other is captured instead.
fn specific_monitor<'a>(monitors: &'a [sharex_capture::MonitorInfo], chosen: Option<&sharex_core::settings::CaptureMonitor>) -> Option<&'a sharex_capture::MonitorInfo> {
    let Some(chosen) = chosen else {
        return monitors.iter().find(|m| m.primary).or(monitors.first());
    };
    let r = chosen.bounds;
    let target = MonitorTarget {
        id: 0,
        name: chosen.device_name.clone(),
        bounds: PixelRect { x: r.x, y: r.y, width: r.width.max(0) as u32, height: r.height.max(0) as u32 },
    };
    resolve_monitor(monitors, &target)
}

/// The capture modes (`CaptureType`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Fullscreen,
    ActiveWindow,
    ActiveMonitor,
    Monitor(MonitorTarget),
    /// The monitor chosen in the task's capture settings.
    SpecificMonitor,
    /// A window by its native handle (`CaptureWindow`): restored and activated first.
    Window(u64),
    Region,
    CustomRegion,
    LastRegion,
}

/// Takes the screenshot delay of a capture with `task`. `ScreenshotDelayJustOnce` resets the default delay with it, only
/// when this task's delay is that one (`UseDefaultCaptureSettings`); a hotkey with its own capture settings keeps both.
/// A delay too long for a `Duration` (an edited settings file) waits not at all, as the recording delays do, rather
/// than panicking.
fn take_screenshot_delay(task: &TaskSettings, config: &mut ApplicationConfig) -> Option<Duration> {
    let delay = task.capture().screenshot_delay;
    if delay <= 0.0 {
        return None;
    }
    if task.use_default_capture_settings && config.screenshot_delay_just_once {
        config.default_task_settings.capture_settings.get_or_insert_with(Default::default).screenshot_delay = 0.0;
    }
    Duration::try_from_secs_f64(delay).ok().filter(|d| !d.is_zero())
}

/// The desktop icons hidden for a capture; they show again once this is dropped.
struct HiddenDesktopIcons;

impl HiddenDesktopIcons {
    /// `CaptureAutoHideDesktopIcons`: hides the icons when they are visible, unless a full screen application is in
    /// front. `None` when they were left as they are.
    fn hide() -> Option<Self> {
        // The icons first: where there are none, the active window isn't looked for at every capture.
        (sharex_capture::desktop_icons_visible() && !crate::platform::is_active_window_fullscreen() && sharex_capture::set_desktop_icons_visible(false))
            .then_some(Self)
    }
}

impl Drop for HiddenDesktopIcons {
    fn drop(&mut self) {
        sharex_capture::set_desktop_icons_visible(true);
    }
}

/// `CaptureBase.Capture`: waits for the screenshot delay, captures and runs the after capture tasks. With `auto_hide`
/// (`autoHideForm`, a capture started from the main window's Capture menu) the main window is hidden first; hotkeys
/// and the tray menu leave it as it is.
pub fn capture(kind: CaptureKind, task: TaskSettings, auto_hide: bool, cx: &mut App) {
    let delay = take_screenshot_delay(&task, &mut AppState::get_mut(cx).config);
    let auto_hide_notification = task.general().toast_window_auto_hide;
    let auto_hide_icons = task.capture().capture_auto_hide_desktop_icons;
    if !auto_hide
        && delay.is_none()
        && !auto_hide_icons
        && !matches!(kind, CaptureKind::Window(_))
        && crate::tray_menu::time_to_leave(cx).is_none()
    {
        if auto_hide_notification {
            if crate::notification::close_active(cx) {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(NOTIFICATION_GONE).await;
                    if cx.update(hold_notifications) {
                        cx.background_executor().timer(NOTIFICATION_GONE).await;
                    }
                    cx.update(|cx| run_capture(kind, task, false, crate::notification::release, cx));
                })
                .detach();
                return;
            }
            crate::notification::hold(cx);
        }
        let captured = move |cx: &mut App| {
            if auto_hide_notification {
                crate::notification::release(cx);
            }
        };
        run_capture(kind, task, false, captured, cx);
        return;
    }
    cx.spawn(async move |cx| {
        // Hidden from the task, not here: a menu item runs inside the main window's click, where the window cannot
        // be updated, so hiding it here did nothing.
        let hide = auto_hide && crate::main_window::hide_for_capture_after_frame(cx).await;
        if let Some(delay) = delay {
            cx.background_executor().timer(delay).await;
        }
        // `CaptureInternalAsync`: after the delay the notification closes, so one shown meanwhile is not captured,
        // then, with the main window or the desktop icons hidden, 250 ms let them disappear from the screen.
        if auto_hide_notification && cx.update(crate::notification::close_active) && !hide {
            cx.background_executor().timer(NOTIFICATION_GONE).await;
        }
        let hidden_icons = auto_hide_icons.then(HiddenDesktopIcons::hide).flatten();
        if hide || hidden_icons.is_some() {
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
        // `CaptureWindow.Execute`: a minimized window is restored and given 250 ms, an inactive one activated and
        // given 100 ms. On macOS its app is brought forward, and the window is drawn from its own pixels
        // (`window_content`) whatever is in front of it.
        if let CaptureKind::Window(handle) = kind {
            let (minimized, active) = sharex_capture::restore_and_activate_window(handle);
            if minimized {
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
            if !active {
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
        }
        // One that opened during the wait (an upload finishing) is closed too, and new ones wait until the screen
        // has been read.
        if auto_hide_notification && cx.update(hold_notifications) {
            cx.background_executor().timer(NOTIFICATION_GONE).await;
        }
        // Picked in the tray menu: the menu leaves the screen first. The waits above count towards it.
        if let Some(left) = cx.update(crate::tray_menu::time_to_leave) {
            cx.background_executor().timer(left).await;
        }
        cx.update(|cx| {
            let overlay = opens_overlay(&kind, cx);
            let captured = move |cx: &mut App| {
                if auto_hide_notification {
                    crate::notification::release(cx);
                }
                if hide {
                    // A capture without an overlay brought the window back already, unless it failed. Region Capture's
                    // overlay opens right after this and takes the keyboard, so the window is only shown again.
                    crate::main_window::restore_after_capture(!overlay, cx);
                }
                // The screen has been read by now (a region capture works on the screenshot it took as it opened).
                drop(hidden_icons);
            };
            run_capture(kind, task, hide, captured, cx);
        });
    })
    .detach();
}

/// `TaskHelpers.GetScreenshot(taskSettings)`: the whole desktop, with the HDR colour correction when the task's
/// capture settings ask for it (`HDRScreenshotColorCorrection`). With `Show cursor` a Wayland compositor with
/// `wlr-screencopy` draws the cursor into the pixels (#1594); on Windows and X11 [`draw_cursor`] and Region Capture's
/// cursor annotation draw it from `cursor_image`.
pub(crate) fn capture_screen(task: &TaskSettings) -> anyhow::Result<Screenshot> {
    let mut screenshot = sharex_capture::capture_all_with_cursor(task.capture().show_cursor)?;
    if task.capture().hdr_screenshot_color_correction {
        screenshot.correct_hdr();
    }
    Ok(screenshot)
}

/// [`capture_screen`] for Region Capture's overlay, which draws it, with the cursor in the pixels only when `show_cursor`
/// (where the compositor draws it).
pub(crate) fn capture_screen_for_region(task: &TaskSettings, show_cursor: bool) -> anyhow::Result<Screenshot> {
    let mut screenshot = sharex_capture::capture_all_for_region(show_cursor)?;
    if task.capture().hdr_screenshot_color_correction {
        screenshot.correct_hdr();
    }
    Ok(screenshot)
}

/// Logs that a capture failed and shows why in a notification: the hotkey or menu entry would seem to do nothing.
pub(crate) fn capture_failed(e: &anyhow::Error, task: &TaskSettings, cx: &mut App) {
    log::error!("capture failed: {e:#}");
    crate::notification::show_task_error(&task.general(), &format!("{e:#}"), cx);
}

/// `TaskHelpers.GetScreenshot().CaptureActiveMonitor()`: the monitor under the pointer, with the cursor when the
/// task's capture settings ask for it. `done` gets it, and isn't called when the capture fails.
pub(crate) fn capture_active_monitor(task: TaskSettings, done: impl FnOnce(image::RgbaImage, &mut App) + 'static, cx: &mut App) {
    let settings = task.clone();
    crate::screen_grab::grab(cx, move || capture_screen(&settings), move |screenshot, cx| match screenshot {
        Ok(screenshot) => done(active_monitor_image(screenshot, &task), cx),
        Err(e) => log::error!("capture failed: {e:#}"),
    });
}

fn active_monitor_image(mut screenshot: Screenshot, task: &TaskSettings) -> image::RgbaImage {
    let cursor = screenshot.pointer();
    if task.capture().show_cursor {
        draw_cursor(&mut screenshot);
    }
    let (x, y) = cursor.unwrap_or(screenshot.origin);
    screenshot.monitor_at(x, y).and_then(|m| screenshot.crop(m.bounds)).unwrap_or(screenshot.image)
}

/// `CaptureActiveWindowTransparent` and `CaptureWindowTransparent`: the window with transparent corners (and its shadow)
/// when the task's Capture transparent is on and it isn't capturing the client area only; `None` otherwise, or when it
/// could not be done, for the plain capture.
fn transparent_window(handle: u64, task: &TaskSettings) -> Option<image::RgbaImage> {
    let c = task.capture();
    if !c.capture_transparent || c.capture_client_area {
        return None;
    }
    let options = sharex_capture::TransparentOptions {
        shadow: c.capture_shadow,
        shadow_offset: c.capture_shadow_offset,
        cursor: c.show_cursor,
        auto_hide_taskbar: c.capture_auto_hide_taskbar,
        hdr: c.hdr_screenshot_color_correction,
    };
    sharex_capture::capture_window_transparent(handle, &options).unwrap_or_else(|e| {
        log::warn!("transparent window capture failed: {e:#}");
        None
    })
}

/// `Screenshot.CaptureWindow`: the window's rectangle out of the screenshot, or, when Auto hide taskbar is on and the
/// taskbar overlaps it, captured again with the taskbar hidden (with the cursor and the HDR correction as the task
/// says).
fn window_image(rect: PixelRect, task: &TaskSettings, screenshot: &Screenshot) -> Option<image::RgbaImage> {
    let c = task.capture();
    // `RemoveOutsideScreenArea`: only the part on the screen, as the crop below.
    let screen = PixelRect { x: screenshot.origin.0, y: screenshot.origin.1, width: screenshot.image.width(), height: screenshot.image.height() };
    if c.capture_auto_hide_taskbar
        && let Some(rect) = rect.intersect(&screen)
    {
        let taskbar = sharex_capture::TaskbarHidden::over(rect);
        if taskbar.hidden() {
            let captured = sharex_capture::capture_rect(rect);
            drop(taskbar);
            match captured {
                Ok(mut image) => {
                    if c.hdr_screenshot_color_correction {
                        sharex_capture::correct_hdr(&mut image, (rect.x, rect.y));
                    }
                    if c.show_cursor
                        && let Some((cursor, (x, y))) = sharex_capture::cursor_image(None)
                    {
                        sharex_capture::draw_cursor(&mut image, &cursor, (x - rect.x) as i64, (y - rect.y) as i64);
                    }
                    return Some(image);
                }
                // Out of the screenshot then, with the taskbar over it.
                Err(e) => log::warn!("capturing the window without the taskbar failed: {e:#}"),
            }
        }
    }
    screenshot.crop(rect)
}

/// `CaptureWindow`'s result where the system keeps the window's own pixels (macOS, #1789): the window as it shows in
/// front, whatever covers it, with the cursor as the task says. Only the part on the screen, as [`window_image`].
/// `None` elsewhere, where the window was brought to the front and is cut out of the screenshot.
fn window_content(handle: u64, rect: PixelRect, task: &TaskSettings, screenshot: &Screenshot) -> Option<image::RgbaImage> {
    let rect = rect.intersect(&screenshot.bounds())?;
    let mut image = sharex_capture::window_content(handle, rect)?;
    if task.capture().show_cursor
        && let Some((cursor, (x, y))) = sharex_capture::cursor_image(Some(screenshot))
    {
        sharex_capture::draw_cursor(&mut image, &cursor, (x - rect.x) as i64, (y - rect.y) as i64);
    }
    Some(image)
}

/// Whether a capture of `kind` opens Region Capture's overlay: a region, or the last region when there is none yet.
fn opens_overlay(kind: &CaptureKind, cx: &App) -> bool {
    *kind == CaptureKind::Region || (*kind == CaptureKind::LastRegion && AppState::get(cx).last_region.is_none())
}

/// With `restore_main_window` (the main window was hidden for this capture), a capture without an overlay brings the
/// window back to the front once the screen and the foreground window have been read. `captured` runs at the end,
/// whether the capture worked or not.
fn run_capture(kind: CaptureKind, mut task: TaskSettings, restore_main_window: bool, captured: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    // `CaptureBase.Capture`: "Only apply effects to region capture" leaves the effects out of every other capture.
    if task.image().image_effect_only_region_capture && !matches!(kind, CaptureKind::Region | CaptureKind::LastRegion) {
        task.after_capture_job.set(sharex_core::AfterCaptureTasks::AddImageEffects, false);
    }
    let interactive = opens_overlay(&kind, cx);
    let settings = task.clone();
    let grab = move || if interactive { capture_screen_for_region(&settings, settings.capture().show_cursor) } else { capture_screen(&settings) };
    crate::screen_grab::grab(cx, grab, move |screenshot, cx| {
        use_screenshot(screenshot, kind, task, interactive, restore_main_window, cx);
        captured(cx);
    });
}

/// The rest of [`run_capture`], with the screen read: cuts out what `kind` asks for, or opens the overlay.
fn use_screenshot(screenshot: anyhow::Result<Screenshot>, kind: CaptureKind, task: TaskSettings, interactive: bool, restore_main_window: bool, cx: &mut App) {
    let mut screenshot = match screenshot {
        Ok(s) => s,
        Err(e) => {
            sharex_capture::profile::finish("capture failed");
            return capture_failed(&e, &task, cx);
        }
    };
    // `Screenshot.CaptureCursor`: the cursor is drawn into every capture but Region Capture, which shows it as an
    // annotation instead.
    if task.capture().show_cursor && !interactive {
        draw_cursor(&mut screenshot);
    }
    if !interactive {
        // No overlay follows: the measured part ends here.
        sharex_capture::profile::finish("capture done (no overlay)");
    }
    let finish = move |image: Option<image::RgbaImage>, meta: TaskMetadata, task: TaskSettings, cx: &mut App| {
        // `CaptureBase`'s `finally`: a main window hidden for the capture comes back to the front before the after
        // capture tasks run, so a window they open comes in front of it. Region Capture's overlay keeps the keyboard
        // instead (`capture`).
        if restore_main_window {
            crate::main_window::restore_after_capture(true, cx);
        }
        if let Some(image) = image {
            // `CaptureBase.AfterCapture`: the capture sound, then the image's task.
            crate::sound::play(sharex_core::NotificationSound::Capture, &task);
            tasks::run_capture_task(image, meta, task, cx);
        }
    };
    match kind {
        CaptureKind::Fullscreen => {
            // `CreateMetadata(CaptureHelpers.GetScreenWorkingArea())`: every monitor's work area.
            let monitors: Vec<PixelRect> = screenshot.monitors.iter().map(|m| m.bounds).collect();
            let meta = screen_work_area(&monitors).map(foreground_metadata).unwrap_or_default();
            // Moved, not copied: the whole desktop, and the screenshot isn't used after this.
            finish(Some(screenshot.image), meta, task, cx);
        }
        CaptureKind::ActiveMonitor => {
            // The pointer when the screenshot was taken: Hyprland tells it only then.
            let (x, y) = screenshot.pointer().unwrap_or(screenshot.origin);
            let rect = screenshot.monitor_at(x, y).map(|m| m.bounds);
            let image = rect.and_then(|r| screenshot.crop(r));
            // `CreateMetadata(CaptureHelpers.GetActiveScreenWorkingArea())`.
            let meta = rect.map(|r| foreground_metadata(monitor_work_area(r))).unwrap_or_default();
            finish(image, meta, task, cx);
        }
        CaptureKind::Window(handle) => {
            let Some((window, client)) = sharex_capture::window_by_handle(handle) else { return };
            let rect = if task.capture().capture_client_area { client } else { window.bounds };
            let image = transparent_window(handle, &task)
                .or_else(|| window_content(handle, rect, &task, &screenshot))
                .or_else(|| window_image(rect, &task, &screenshot));
            let meta = TaskMetadata { window_title: Some(window.title), process_name: Some(window.app_name), ..Default::default() };
            finish(image, meta, task, cx);
        }
        CaptureKind::Monitor(target) => {
            let rect = resolve_monitor(&screenshot.monitors, &target).map(|m| m.bounds);
            let image = rect.and_then(|r| screenshot.crop(r));
            // `CaptureMonitor`: `CreateMetadata(MonitorRectangle)`, the whole monitor.
            let meta = rect.map(foreground_metadata).unwrap_or_default();
            finish(image, meta, task, cx);
        }
        CaptureKind::SpecificMonitor => {
            let chosen = task.capture_monitor.as_ref();
            let Some(rect) = specific_monitor(&screenshot.monitors, chosen).map(|m| m.bounds) else {
                let text = crate::task_settings::monitor_not_connected(chosen.map_or("", |c| &c.device_name));
                capture_failed(&anyhow::anyhow!(text), &task, cx);
                return finish(None, TaskMetadata::default(), task, cx);
            };
            finish(screenshot.crop(rect), foreground_metadata(rect), task, cx);
        }
        CaptureKind::ActiveWindow => {
            let Some((window, client)) = sharex_capture::active_window() else { return };
            let rect = if task.capture().capture_client_area { client } else { window.bounds };
            let image = transparent_window(window.handle, &task).or_else(|| window_image(rect, &task, &screenshot));
            let meta = TaskMetadata { window_title: Some(window.title), process_name: Some(window.app_name), ..Default::default() };
            finish(image, meta, task, cx);
        }
        CaptureKind::CustomRegion => {
            let r = task.capture().capture_custom_region;
            let rect = PixelRect { x: r.x, y: r.y, width: r.width.max(0) as u32, height: r.height.max(0) as u32 };
            let image = (rect.width > 0 && rect.height > 0).then(|| screenshot.crop(rect)).flatten();
            finish(image, foreground_metadata(rect), task, cx);
        }
        CaptureKind::LastRegion => match AppState::get(cx).last_region {
            Some(rect) => {
                // `CaptureLastRegion`: several regions keep only their own pixels.
                let regions = AppState::get(cx).last_regions.clone();
                let image = screenshot.crop(rect).map(|image| {
                    if regions.len() > 1 {
                        sharex_region::mask_regions(&image, rect, &regions)
                    } else {
                        image
                    }
                });
                finish(image, TaskMetadata::default(), task, cx);
            }
            None => region_capture(screenshot, task, cx),
        },
        CaptureKind::Region => region_capture(screenshot, task, cx),
    }
}

/// `CaptureBase.CreateMetadata(insideRect)`: the foreground window's title and process name when that window holds
/// `inside` whole and isn't Explorer's (the desktop or the taskbar), so a capture of a maximized window, or of a region
/// inside a window, is named after it (`NameFormatPatternActiveWindow`); none otherwise.
fn foreground_metadata(inside: PixelRect) -> TaskMetadata {
    metadata_if_inside(sharex_capture::active_window().map(|(w, _)| w), inside)
}

fn metadata_if_inside(window: Option<sharex_capture::WindowInfo>, inside: PixelRect) -> TaskMetadata {
    match window {
        Some(w) if w.bounds.contains_rect(&inside) && !w.app_name.eq_ignore_ascii_case("explorer") => {
            TaskMetadata { window_title: Some(w.title), process_name: Some(w.app_name), ..Default::default() }
        }
        _ => TaskMetadata::default(),
    }
}

/// `Screen.WorkingArea` of the monitor with these bounds; the bounds where the system reports no work area (macOS,
/// Wayland).
fn monitor_work_area(bounds: PixelRect) -> PixelRect {
    work_area_in(bounds, &crate::sys::monitor_work_areas())
}

/// `CaptureHelpers.GetScreenWorkingArea`: every monitor's work area combined. `None` without monitors.
fn screen_work_area(monitors: &[PixelRect]) -> Option<PixelRect> {
    let areas = crate::sys::monitor_work_areas();
    monitors.iter().map(|m| work_area_in(*m, &areas)).reduce(|a, b| a.union(&b))
}

fn work_area_in(bounds: PixelRect, areas: &[(crate::sys::DesktopRect, crate::sys::DesktopRect)]) -> PixelRect {
    let key = (bounds.x, bounds.y, bounds.width as i32, bounds.height as i32);
    match areas.iter().find(|(b, _)| *b == key) {
        Some(&(_, (x, y, w, h))) if w > 0 && h > 0 => PixelRect { x, y, width: w as u32, height: h as u32 },
        _ => bounds,
    }
}

/// `CaptureCustomWindow`: the window titled `CaptureSettings.CaptureCustomWindow`, or a message when there is none.
fn custom_window(task: TaskSettings, cx: &mut App) {
    let title = task.capture().capture_custom_window;
    if title.is_empty() {
        return;
    }
    match sharex_capture::find_window(&title) {
        Some(handle) => capture(CaptureKind::Window(handle), task, false, cx),
        None => {
            let msg = crate::message_box::MessageBox::new(tr(m::UnableToFindAWindowWithSpecifiedWindowTitle), "ShareX", crate::message_box::Buttons::Ok)
                .icon(crate::message_box::Icon::Information);
            crate::message_box::show_over_active(msg, |_, _, _| {}, cx);
        }
    }
}

/// Region Capture's options from a task's `RegionCaptureOptions`.
pub fn region_options(rc: &sharex_core::settings::task::RegionCaptureOptions) -> sharex_region::RegionOptions {
    use sharex_core::settings::task::{RegionCaptureAction as A, RegionCaptureMagnifierScrollAction as M};
    use sharex_region::{MagnifierScrollAction, RegionAction};
    let action = |a: A| match a {
        A::None => RegionAction::None,
        A::CancelCapture => RegionAction::CancelCapture,
        A::RemoveShapeCancelCapture => RegionAction::RemoveShapeCancelCapture,
        A::RemoveShape => RegionAction::RemoveShape,
        A::SwapToolType => RegionAction::SwapToolType,
        A::CaptureFullscreen => RegionAction::CaptureFullscreen,
        A::CaptureActiveMonitor => RegionAction::CaptureActiveMonitor,
        A::CaptureLastRegion => RegionAction::CaptureLastRegion,
        A::CaptureSelection => RegionAction::CaptureSelection,
    };
    sharex_region::RegionOptions {
        quick_capture: rc.quick_capture,
        multi_region_mode: rc.multi_region_mode,
        allow_multiple_regions: false,
        enable_annotations: true,
        detect_windows: rc.detect_windows,
        detect_controls: rc.detect_controls,
        background_dim_strength: rc.background_dim_strength.clamp(0, 100) as u8,
        dim_all_except_selection: rc.dim_all_except_selection,
        action_right_click: action(rc.region_capture_action_right_click),
        action_middle_click: action(rc.region_capture_action_middle_click),
        action_x1_click: action(rc.region_capture_action_x1_click),
        action_x2_click: action(rc.region_capture_action_x2_click),
        magnifier_scroll_action: match rc.magnifier_scroll_action {
            M::Resize => MagnifierScrollAction::Resize,
            M::Zoom => MagnifierScrollAction::Zoom,
        },
        show_info: rc.show_info,
        use_custom_info_text: rc.use_custom_info_text,
        custom_info_text: rc.custom_info_text.clone(),
        show_magnifier: rc.show_magnifier,
        use_square_magnifier: rc.use_square_magnifier,
        magnifier_size: rc.magnifier_size.clamp(50, 500) as u32,
        magnifier_pixel_count: rc.magnifier_pixel_count.clamp(3, 35) as u32,
        show_center_crosshair: rc.show_center_crosshair,
        show_screen_crosshair: rc.show_screen_crosshair,
        show_fps: rc.show_fps,
        toolbar_items: serde_json::from_value(rc.toolbar_items.clone()).unwrap_or_default(),
        compact_toolbar: rc.compact_toolbar,
        use_custom_toolbar_button_size: rc.use_custom_toolbar_button_size,
        toolbar_button_size: rc.toolbar_button_size.clamp(16, 96) as u32,
        // `Point.Empty` means not saved.
        toolbar_position: (rc.toolbar_position.x != 0 || rc.toolbar_position.y != 0).then_some((rc.toolbar_position.x, rc.toolbar_position.y)),
        active_monitor_mode: rc.active_monitor_mode,
        cursor: None,
        last_regions: Vec::new(),
        editor_options: None,
    }
}

/// `TaskHelpers.OpenClassicRuler`: the classic ruler over a frozen screenshot, with the task's Region Capture options.
fn classic_ruler(task: &TaskSettings, cx: &mut App) {
    let task = task.clone();
    crate::tray_menu::after_menu_gone(cx, move |cx| classic_ruler_now(&task, cx));
}

fn classic_ruler_now(task: &TaskSettings, cx: &mut App) {
    let task = task.clone();
    crate::screen_grab::grab(cx, sharex_capture::capture_all, move |screenshot, cx| match screenshot {
        Ok(s) => sharex_region::classic_ruler(s, region_options(&task.capture().region_capture_options), cx),
        Err(e) => capture_failed(&e, &task, cx),
    });
}

/// `ActiveMonitorMode`: only the monitor under the pointer, and the pointer stays on it.
pub(crate) fn restrict_to_active_monitor(screenshot: Screenshot, options: &sharex_region::RegionOptions) -> Screenshot {
    if !options.active_monitor_mode {
        return screenshot;
    }
    let pointer = screenshot.pointer().unwrap_or(screenshot.origin);
    let monitor = screenshot.monitors.iter().position(|m| m.bounds.contains(pointer.0, pointer.1)).unwrap_or(0);
    screenshot.restrict_to(monitor).unwrap_or(screenshot)
}

/// Region Capture with the task's options (`CaptureRegion.ExecuteRegionCaptureAvaloniaAsync`); the selected regions
/// become the last region.
fn region_capture(screenshot: Screenshot, task: TaskSettings, cx: &mut App) {
    let mut options = region_options(&task.capture().region_capture_options);
    options.allow_multiple_regions = true;
    options.enable_annotations = !task.advanced().region_capture_disable_annotation;
    options.last_regions = AppState::get(cx).last_regions.clone();
    let screenshot = restrict_to_active_monitor(screenshot, &options);
    if task.capture().show_cursor {
        options.cursor = sharex_capture::cursor_image(Some(&screenshot));
    }
    let editor_options = task.image_editor_options();
    let opened = editor_options.clone();
    sharex_region::start(screenshot, options, editor_options, cx, move |result, options, cx| {
        save_region_options(&task, options, cx);
        if let Some(eo) = &options.editor_options {
            editor_options_saver(Some(task.clone()), opened)(eo, cx);
        }
        if let sharex_region::RegionResult::Captured { image, rect, regions, window, window_handle } = result {
            let state = AppState::get_mut(cx);
            state.last_region = Some(rect);
            state.last_regions = regions;
            // `TaskMetadata.UpdateInfo(windowInfo)`: the window's title and its process's name (Region Capture's window
            // list leaves the name out).
            let meta = match window {
                Some(w) => {
                    let process = if w.app_name.is_empty() { sharex_capture::process_name(w.pid) } else { w.app_name };
                    TaskMetadata { window_title: Some(w.title), process_name: Some(process), ..Default::default() }
                }
                None => TaskMetadata::default(),
            };
            crate::sound::play(sharex_core::NotificationSound::Capture, &task);
            // `CaptureWindowTransparentAsync`: a window captured whole gets its rounded corners and shadow, once the
            // overlay is gone, around the region's own pixels.
            let c = task.capture();
            match window_handle.filter(|h| c.capture_transparent && sharex_capture::is_top_level_window(*h)) {
                Some(handle) => {
                    let options = sharex_capture::TransparentOptions {
                        shadow: c.capture_shadow,
                        shadow_offset: c.capture_shadow_offset,
                        cursor: false,
                        auto_hide_taskbar: c.capture_auto_hide_taskbar,
                        hdr: c.hdr_screenshot_color_correction,
                    };
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        cx.update(|cx| {
                            let image = sharex_capture::capture_window_transparent_over(handle, &image, rect, &options)
                                .unwrap_or_else(|e| {
                                    log::warn!("transparent window capture failed: {e:#}");
                                    None
                                })
                                .unwrap_or(image);
                            tasks::run_capture_task(image, meta, task, cx);
                        });
                    })
                    .detach();
                }
                None => tasks::run_capture_task(image, meta, task, cx),
            }
        }
    });
}

/// `TaskHelpers.OpenImageEditor`: opens the editor without an image, on its start screen (`ShowStartScreen = !taskMode`),
/// which creates, opens, pastes or downloads one.
pub fn open_image_editor(cx: &mut App) {
    let options = AppState::get(cx).config.default_task_settings.image_editor_options();
    let job = sharex_uploaders::Job { proxy: crate::upload::job_proxy(&AppState::get(cx).config), ..Default::default() };
    let fetch: sharex_editor::start_screen::FetchUrl = std::sync::Arc::new(move |url: &str| sharex_uploaders::http::download_bytes(&job, url, 100 * 1024 * 1024));
    let task = AppState::get(cx).config.default_task_settings.clone();
    let config = sharex_editor::EditorConfig {
        on_options: Some(editor_options_saver(None, options.clone())),
        show_start_screen: true,
        fetch_url: Some(fetch),
        services: editor_services(&task),
        run_tasks: Some(editor_run_tasks(task)),
        ..Default::default()
    };
    crate::photo_editor::on_target_screen(cx, move |screen, cx| {
        let opening = sharex_editor::open_editor_window(sharex_editor::blank_image(cx), None, options, config, screen, cx);
        log_editor_open_error(opening, cx);
    });
}

/// `TaskHelpers.AnnotateImageAsync` with the default task settings: opens an image that has no file in the editor.
pub fn annotate_image(image: image::RgbaImage, cx: &mut App) {
    let task = AppState::get(cx).config.default_task_settings.clone();
    let options = task.image_editor_options();
    let config = sharex_editor::EditorConfig {
        on_options: Some(editor_options_saver(None, options.clone())),
        services: editor_services(&task),
        run_tasks: Some(editor_run_tasks(task)),
        ..Default::default()
    };
    let opening = sharex_editor::open_editor_window(image, None, options, config, crate::photo_editor::target_screen(cx), cx);
    log_editor_open_error(opening, cx);
}

/// Logs the error of an editor window that could not open; the window opens asynchronously (`sharex_ui::when_open`).
fn log_editor_open_error(opening: gpui::Task<anyhow::Result<gpui::AnyWindowHandle>>, cx: &mut App) {
    sharex_ui::when_open(opening, cx, |opened, _| {
        if let Err(e) = opened {
            log::error!("{e:#}");
        }
    });
}

/// `TaskHelpers.AnnotateImageFromFile`: opens an image file in the editor.
pub fn annotate_image_from_file(path: &std::path::Path, cx: &mut App) {
    let options = AppState::get(cx).config.default_task_settings.image_editor_options();
    annotate_image_from_file_with_options(path, None, options, cx);
}

fn annotate_image_from_file_with_options(path: &std::path::Path, task: Option<TaskSettings>, options: sharex_annotate::EditorOptions, cx: &mut App) {
    open_editor_on_file(path, task, options, false, cx);
}

/// The editor on an image file, run with `task` (the default task settings without one); `background` opens it with
/// the Background panel showing (`openBackgroundPanel`). The file is read off the UI thread: a large image takes a while.
fn open_editor_on_file(path: &std::path::Path, task: Option<TaskSettings>, options: sharex_annotate::EditorOptions, background: bool, cx: &mut App) {
    let path = path.to_path_buf();
    let file = path.clone();
    let loading = sharex_ui::large_stack::spawn_fallible("image-editor-load", move || sharex_imaging::load_image(&file));
    cx.spawn(async move |cx| {
        let loaded = loading.await;
        cx.update(|cx| match loaded {
            Ok(image) => {
                let run_with = task.clone().unwrap_or_else(|| AppState::get(cx).config.default_task_settings.clone());
                let config = sharex_editor::EditorConfig {
                    on_options: Some(editor_options_saver(task, options.clone())),
                    services: editor_services(&run_with),
                    run_tasks: Some(editor_run_tasks(run_with)),
                    open_background_panel: background,
                    ..Default::default()
                };
                crate::photo_editor::on_target_screen(cx, move |screen, cx| {
                    let opening = sharex_editor::open_editor_window(image, Some(path), options, config, screen, cx);
                    log_editor_open_error(opening, cx);
                });
            }
            Err(e) => {
                log::error!("{e:#}");
                let text = tr(sharex_l10n::image_editor::EditorView_FailedToLoadImageFileFormat).replace("{0}", &format!("{e:#}"));
                crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx);
            }
        });
    })
    .detach();
}

/// `TaskHelpers.OpenImageBeautifier`: the image file (or one picked in a file dialog) in the editor with the
/// Background panel open; "Run after capture tasks" runs the image task with `task`, as `RunImageTask` does with the
/// result. Nothing opens for a file that doesn't exist.
pub fn open_image_beautifier(path: Option<std::path::PathBuf>, task: TaskSettings, cx: &mut App) {
    let open = move |path: std::path::PathBuf, cx: &mut App| {
        if path.is_file() {
            let options = task.image_editor_options();
            open_editor_on_file(&path, Some(task), options, true, cx);
        }
    };
    match path {
        Some(path) => open(path, cx),
        None => {
            let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_file_types()), cx);
            cx.spawn(async move |cx| {
                if let Some(path) = receiver.await {
                    cx.update(|cx| open(path, cx));
                }
            })
            .detach();
        }
    }
}

/// Keeps what the user changed during a region capture (the magnifier size and zoom, the toolbar position and button
/// size) in the settings the task's capture options came from, as ShareX changes `RegionCaptureOptions` in place.
pub fn save_region_options(task: &TaskSettings, o: &sharex_region::RegionOptions, cx: &mut App) {
    let apply = |rc: &mut sharex_core::settings::task::RegionCaptureOptions| {
        rc.magnifier_size = o.magnifier_size as i32;
        rc.magnifier_pixel_count = o.magnifier_pixel_count as i32;
        rc.use_custom_toolbar_button_size = o.use_custom_toolbar_button_size;
        rc.toolbar_button_size = o.toolbar_button_size as i32;
        let (x, y) = o.toolbar_position.unwrap_or((0, 0));
        rc.toolbar_position = sharex_core::drawing::DPoint { x, y };
    };
    let state = AppState::get_mut(cx);
    let settings = if task.is_using_default_settings() || task.use_default_capture_settings {
        &mut state.config.default_task_settings
    } else {
        // A hotkey with its own capture settings: the one this task came from; none, and nothing is kept.
        let Some(i) = state.own_capture_hotkey(task) else { return };
        &mut state.hotkeys.hotkeys[i].task_settings
    };
    apply(&mut settings.capture_settings.get_or_insert_with(Default::default).region_capture_options);
}

/// Draws the visible cursor into the screenshot (`CursorData.DrawCursor`).
fn draw_cursor(screenshot: &mut Screenshot) {
    let Some((cursor, (x, y))) = sharex_capture::cursor_image(Some(screenshot)) else { return };
    sharex_capture::draw_cursor(&mut screenshot.image, &cursor, (x - screenshot.origin.0) as i64, (y - screenshot.origin.1) as i64);
}

/// `CaptureRegionTransparent`: a rectangle drawn over the live desktop, captured once the selection is gone.
fn transparent_region(task: TaskSettings, cx: &mut App) {
    transparent_region_from_menu(task, false, cx);
}

/// `new CaptureRegionTransparent().Capture(autoHide)` from the main window's Capture menu: with `hide` the main window
/// is hidden first and shown again once the region is captured or cancelled. As for every capture (`CaptureBase`), the
/// selection starts after the screenshot delay, with the desktop icons hidden if the task says so, and 250 ms let them
/// and the main window disappear from the screen.
pub fn transparent_region_from_menu(task: TaskSettings, hide: bool, cx: &mut App) {
    let delay = take_screenshot_delay(&task, &mut AppState::get_mut(cx).config);
    let auto_hide_icons = task.capture().capture_auto_hide_desktop_icons;
    if !hide && delay.is_none() && !auto_hide_icons {
        return transparent_region_in(task, false, None, cx);
    }
    cx.spawn(async move |cx| {
        let hidden = hide && crate::main_window::hide_for_capture_after_frame(cx).await;
        if let Some(delay) = delay {
            cx.background_executor().timer(delay).await;
        }
        let hidden_icons = auto_hide_icons.then(HiddenDesktopIcons::hide).flatten();
        if hidden || hidden_icons.is_some() {
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
        cx.update(|cx| transparent_region_in(task, hidden, hidden_icons, cx));
    })
    .detach();
}

/// The selection and the capture. With `restore_main_window` the main window is shown again at the end, and
/// `hidden_icons` with the capture or its cancelling.
fn transparent_region_in(task: TaskSettings, restore_main_window: bool, hidden_icons: Option<HiddenDesktopIcons>, cx: &mut App) {
    let auto_hide_notification = task.general().toast_window_auto_hide;
    if auto_hide_notification {
        crate::notification::close_active(cx);
    }
    let hdr = task.capture().hdr_screenshot_color_correction;
    let show_cursor = task.capture().show_cursor;
    let rc = task.capture().region_capture_options;
    let (monitors, no_monitors) = match sharex_capture::monitors() {
        Ok(monitors) => (monitors, anyhow::anyhow!("no monitors")),
        Err(e) => (Vec::new(), e),
    };
    let all = monitors.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b));
    let screen = if rc.active_monitor_mode {
        let pointer = sharex_capture::cursor_position().unwrap_or((0, 0));
        monitors.iter().find(|m| m.bounds.contains(pointer.0, pointer.1)).map(|m| m.bounds).or(all)
    } else {
        all
    };
    let Some(screen) = screen else {
        capture_failed(&no_monitors, &task, cx);
        if restore_main_window {
            crate::main_window::restore_after_capture(true, cx);
        }
        return;
    };
    let failed = task.clone();
    let result = sharex_region::select_transparent_region(screen, rc.active_monitor_mode, cx, move |rect, cx| {
        let Some(rect) = rect else {
            if restore_main_window {
                crate::main_window::restore_after_capture(true, cx);
            }
            return;
        };
        // A notification shown while selecting is closed too, before the frame below.
        if auto_hide_notification {
            crate::notification::close_active(cx);
        }
        cx.spawn(async move |cx| {
            // Gives the compositor a frame to remove the selection windows before the screen is captured.
            cx.background_executor().timer(Duration::from_millis(50)).await;
            if auto_hide_notification && cx.update(hold_notifications) {
                cx.background_executor().timer(NOTIFICATION_GONE).await;
            }
            // And the tray menu the capture was picked in.
            if let Some(left) = cx.update(crate::tray_menu::time_to_leave) {
                cx.background_executor().timer(left).await;
            }
            let grab = move || {
                sharex_capture::capture_all_with_cursor(show_cursor).map(|mut s| {
                    if hdr {
                        s.correct_hdr();
                    }
                    s
                })
            };
            let captured = move |screenshot: anyhow::Result<Screenshot>, cx: &mut App| {
                drop(hidden_icons);
                if auto_hide_notification {
                    crate::notification::release(cx);
                }
                if restore_main_window {
                    crate::main_window::restore_after_capture(true, cx);
                }
                let mut screenshot = match screenshot {
                    Ok(s) => s,
                    Err(e) => return capture_failed(&e, &task, cx),
                };
                if show_cursor {
                    draw_cursor(&mut screenshot);
                }
                let Some(image) = screenshot.crop(rect) else { return };
                // `CreateMetadata(rect)`: the foreground window, when the selection is inside it.
                let meta = foreground_metadata(rect);
                AppState::get_mut(cx).last_region = Some(rect);
                AppState::get_mut(cx).last_regions = vec![rect];
                crate::sound::play(sharex_core::NotificationSound::Capture, &task);
                tasks::run_capture_task(image, meta, task, cx);
            };
            cx.update(|cx| crate::screen_grab::grab(cx, grab, captured));
        })
        .detach();
    });
    if let Err(e) = result {
        capture_failed(&e, &failed, cx);
        if restore_main_window {
            crate::main_window::restore_after_capture(true, cx);
        }
    }
}

/// Keeps what changed in the options an editor was `opened` with in the settings it came from (C# shares
/// `ImageEditorOptions` with the task settings): the default task settings, or the hotkey's own tools settings.
pub fn editor_options_saver(task: Option<TaskSettings>, opened: sharex_annotate::EditorOptions) -> sharex_editor::OptionsCallback {
    std::rc::Rc::new(move |o: &sharex_annotate::EditorOptions, cx: &mut App| {
        let state = AppState::get_mut(cx);
        let settings = match task.as_ref() {
            Some(task) => state.tools_owner_mut(task),
            None => &mut state.config.default_task_settings,
        };
        let options = sharex_core::settings::with_changes(&opened, o, &settings.image_editor_options());
        settings.set_image_editor_options(&options);
    })
}

/// "Run after capture tasks" in an editor the app opened outside an after capture task (`AnnotateImageAsync`): the
/// edited image runs the task's after capture tasks (`UploadManager.RunImageTask`).
fn editor_run_tasks(task: TaskSettings) -> sharex_editor::ImageAction {
    std::rc::Rc::new(move |image, cx| tasks::run_capture_task(image, TaskMetadata::default(), task.clone(), cx))
}

/// The services the app gives the image editor (`AnnotateImageModern`'s `ImageEditorCallbacks`): upload through the
/// task, pin to screen, and new from screenshot (`RegionCaptureTasks.GetRegionImageAsync`, `CaptureFullscreen`).
/// Print opens the Print window (`TaskHelpers.PrintImage`); Linux has none.
pub fn editor_services(task: &TaskSettings) -> sharex_editor::HostServices {
    let upload_task = task.clone();
    let pin_task = task.clone();
    let region_task = task.clone();
    let fullscreen_task = task.clone();
    sharex_editor::HostServices {
        upload: Some(std::rc::Rc::new(move |image, cx| crate::upload_jobs::process_image_upload(image, upload_task.clone(), cx))),
        pin: Some(std::rc::Rc::new(move |image, cx| crate::pin_to_screen::pin_image(image, &pin_task, cx))),
        capture_region: Some(std::rc::Rc::new(move |done, cx| capture_region_image(&region_task, done, cx))),
        capture_fullscreen: Some(std::rc::Rc::new(move |done, cx| capture_fullscreen_image(&fullscreen_task, done, cx))),
        print: crate::sys::print::AVAILABLE.then(|| -> sharex_editor::ImageAction { std::rc::Rc::new(|image, cx| crate::print::print_image(std::sync::Arc::new(image), cx)) }),
        copy: Some(std::rc::Rc::new(|image, _| {
            // `CopyImageOnUiThread`: ShareX's copy, with the clipboard settings.
            sharex_core::clipboard::copy_image(&image).inspect_err(|e| log::error!("copying the image failed: {e:#}")).is_ok()
        })),
        save: Some({
            let task = task.clone();
            std::rc::Rc::new(move |image, path, done, cx| {
                // `SaveImageRequested`: the editor's file, or a new one named and placed as the task names a capture.
                let path = match path {
                    Some(path) => path,
                    None if AppState::get(cx).paths.sandbox => {
                        log::info!("Sandbox mode: skipped saving editor image to the screenshots folder");
                        cx.defer(move |cx| done(SaveOutcome::NotSaved, cx));
                        return;
                    }
                    None => editor_new_file_path(&task, cx),
                };
                cx.spawn(async move |cx| {
                    let outcome = editor_save_image(image, path, cx).await;
                    cx.update(|cx| done(outcome, cx));
                })
                .detach();
            })
        }),
        save_as: Some({
            let task = task.clone();
            std::rc::Rc::new(move |image, path, done, cx| {
                // `SaveImageAsRequested`: `SaveImageFileDialog` starting at the editor's file, or the new file Save
                // would make, in the last folder saved to while it exists.
                let path = path.unwrap_or_else(|| editor_new_file_path(&task, cx));
                editor_save_image_dialog(image, path, done, cx);
            })
        }),
    }
}

/// Where the editor's Save puts an image that has no file yet: the task's screenshots folder and a file name from its
/// name pattern in its image format (`GetScreenshotsFolder`, `GetFileName(taskSettings, ImageFormat.GetFileExtension())`).
fn editor_new_file_path(task: &TaskSettings, cx: &mut App) -> std::path::PathBuf {
    let metadata = TaskMetadata::default();
    let extension = crate::video_thumbnailer_window::format_extension(task.image().image_format);
    let state = AppState::get_mut(cx);
    let folder = sharex_core::task_helpers::get_screenshots_folder(&state.paths, &state.config, task, &metadata);
    let name = sharex_core::task_helpers::get_file_name(&mut state.config, task, Some(extension), &metadata);
    folder.join(name)
}

/// `SkiaImageHelpers.SaveImage`: the folder is made first (`CreateDirectoryFromFilePath`), then the image is written in
/// the format its extension names.
fn save_image_creating_folder(image: &image::RgbaImage, path: &std::path::Path) -> anyhow::Result<()> {
    if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    sharex_tools::image_converter::save_image(image, path)
}

/// Saves the editor's image off the UI thread (a 4K JPEG takes about 290 ms to encode; measured, dev profile), and shows
/// an error box when that fails (`e.ShowError()`).
async fn editor_save_image(image: image::RgbaImage, path: std::path::PathBuf, cx: &mut gpui::AsyncApp) -> SaveOutcome {
    let work = sharex_ui::large_stack::spawn_fallible("image-editor-save", move || save_image_creating_folder(&image, &path).map(|()| path));
    match work.await {
        Ok(path) => SaveOutcome::Saved(path),
        Err(e) => {
            log::error!("saving the image failed: {e:#}");
            let text = tr(sharex_l10n::image_editor::EditorView_FailedToSaveImageFileFormat).replace("{0}", &format!("{e:#}"));
            cx.update(|cx| crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx));
            SaveOutcome::Failed
        }
    }
}

/// `SkiaImageHelpers.SaveImageFileDialog(img, filePath)`: every image format, starting in the last folder an image was
/// saved to (`LastSaveDirectory`) or the file's own, with its name; the image is saved in the format the chosen name
/// says.
fn editor_save_image_dialog(image: image::RgbaImage, path: std::path::PathBuf, done: SaveDone, cx: &mut App) {
    let sandbox = AppState::get(cx).paths.sandbox;
    let folder = sharex_core::paths::last_save_directory().or_else(|| path.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
    if !sandbox {
        let _ = std::fs::create_dir_all(&folder);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let receiver = sharex_ui::save_dialog::prompt_for_new_path(&folder, name.as_deref(), &sharex_ui::save_dialog::image_types(), cx);
    cx.spawn(async move |cx| {
        let chosen = receiver.await.ok().and_then(Result::ok).flatten();
        let outcome = match chosen {
            Some(path) => editor_save_image(image, path, cx).await,
            None => SaveOutcome::NotSaved,
        };
        if let SaveOutcome::Saved(path) = &outcome
            && let Some(folder) = path.parent()
        {
            sharex_core::paths::set_last_save_directory(folder);
        }
        cx.update(|cx| done(outcome, cx));
    })
    .detach();
}

/// A full screen screenshot for the editors (`GetScreenshot(taskSettings).CaptureFullscreen()`), with the cursor when
/// the task shows it.
pub(crate) fn capture_fullscreen_image(task: &TaskSettings, done: Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>, cx: &mut App) {
    let task = task.clone();
    let settings = task.clone();
    crate::screen_grab::grab(cx, move || capture_screen(&settings), move |screenshot, cx| {
        let image = screenshot.map_err(|e| capture_failed(&e, &task, cx)).ok().map(|mut s| {
            if task.capture().show_cursor {
                draw_cursor(&mut s);
            }
            s.image
        });
        done(image, cx);
    });
}

/// A region screenshot for the editor (`GetRegionImageAsync`): Region Capture with the task's options, handing back the
/// captured image, or `None` when it was cancelled.
pub(crate) fn capture_region_image(task: &TaskSettings, done: Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>, cx: &mut App) {
    select_region(task, Box::new(move |selection, cx| done(selection.map(|(image, _)| image), cx)), cx);
}

/// `RegionCaptureTasks.GetRegionImageWithRectangleAsync`: lets the user select a region and hands back its image with
/// its top left corner in desktop pixels, or `None` when the capture was cancelled.
pub fn select_region(task: &TaskSettings, done: Box<dyn FnOnce(Option<(image::RgbaImage, (i32, i32))>, &mut App)>, cx: &mut App) {
    let task = task.clone();
    crate::tray_menu::after_menu_gone(cx, move |cx| select_region_now(&task, done, cx));
}

fn select_region_now(task: &TaskSettings, done: Box<dyn FnOnce(Option<(image::RgbaImage, (i32, i32))>, &mut App)>, cx: &mut App) {
    // `RegionCaptureTasks.CaptureAsync`: no annotation tools, and no cursor in a picture that is read or pinned.
    let task = task.clone();
    let settings = task.clone();
    crate::screen_grab::grab(cx, move || capture_screen_for_region(&settings, false), move |screenshot, cx| match screenshot {
        Ok(screenshot) => select_region_on(screenshot, &task, done, cx),
        Err(e) => {
            capture_failed(&e, &task, cx);
            done(None, cx);
        }
    });
}

fn select_region_on(screenshot: Screenshot, task: &TaskSettings, done: Box<dyn FnOnce(Option<(image::RgbaImage, (i32, i32))>, &mut App)>, cx: &mut App) {
    let mut options = region_options(&task.capture().region_capture_options);
    options.enable_annotations = false;
    let screenshot = restrict_to_active_monitor(screenshot, &options);
    let own = task.clone();
    sharex_region::start(screenshot, options, task.image_editor_options(), cx, move |result, options, cx| {
        save_region_options(&own, options, cx);
        let selection = match result {
            sharex_region::RegionResult::Captured { image, rect, .. } => Some((image, (rect.x, rect.y))),
            _ => None,
        };
        done(selection, cx);
    });
}

/// `TaskHelpers.OpenScreenshotsFolder`: the screenshots folder with its sub folder when that exists, else the parent.
fn screenshots_folder_to_open(sub: std::path::PathBuf, parent: std::path::PathBuf) -> std::path::PathBuf {
    if sub.is_dir() {
        sub
    } else {
        parent
    }
}

/// `TaskHelpers.StripMetadata()`: asks for a file (`FileHelpers.BrowseFile`), then strips it; nothing happens when
/// the dialog is cancelled.
fn strip_metadata_dialog(task: TaskSettings, cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::every_file_types()), cx);
    cx.spawn(async move |cx| {
        if let Some(file) = receiver.await {
            cx.update(|cx| strip_metadata(file, task, cx));
        }
    })
    .detach();
}

/// `TaskHelpers.StripMetadata(filePath)`: strips the file's metadata off the UI thread and shows the error box
/// (`Exception.ShowError`) when that fails, or plays the ActionCompleted sound when it worked.
fn strip_metadata(path: std::path::PathBuf, task: TaskSettings, cx: &mut App) {
    cx.spawn(async move |cx| {
        let failure = sharex_ui::large_stack::spawn("strip-metadata", move || strip_failure(&path))
            .await
            .unwrap_or_else(|e| Some(crate::message_box::MessageBox::error(e.to_string())));
        match failure {
            Some(failure) => cx.update(|cx| crate::message_box::show_over_active(failure, |_, _, _| {}, cx)),
            None => crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &task),
        }
    })
    .detach();
}

/// The files a metadata strip is running on, by canonical path, and the signal a waiting strip wakes on.
static STRIPPING: std::sync::LazyLock<(std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>, std::sync::Condvar)> =
    std::sync::LazyLock::new(Default::default);

/// Holds one file for a metadata strip; dropping it lets the next strip of that file start.
pub(crate) struct StripLock(std::path::PathBuf);

impl StripLock {
    /// Waits until no other strip holds `path` (compared by canonical path, or as given when it cannot be resolved), then
    /// holds it. The strip runs off the UI thread, so a second press while the first still runs would strip the file
    /// twice at once; the in-place formats fail the second open. C# strips on the UI thread, so the second press runs
    /// after the first, and waiting here keeps that order. Blocks: call it off the UI thread.
    pub(crate) fn acquire(path: &std::path::Path) -> Self {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let (set, signal) = &*STRIPPING;
        let mut held = set.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while held.contains(&key) {
            held = signal.wait(held).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        held.insert(key.clone());
        StripLock(key)
    }
}

impl Drop for StripLock {
    fn drop(&mut self) {
        let (set, signal) = &*STRIPPING;
        set.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.0);
        signal.notify_all();
    }
}

/// Strips `path`, after any strip of the same file still running ([`StripLock`]); the error box to show when that
/// fails, None when it worked.
fn strip_failure(path: &std::path::Path) -> Option<crate::message_box::MessageBox> {
    let _lock = StripLock::acquire(path);
    match sharex_tools::metadata::strip(path) {
        Ok(()) => None,
        Err(e) => {
            log::warn!("failed to strip metadata of {}: {e}", path.display());
            Some(crate::message_box::MessageBox::error(e.to_string()))
        }
    }
}

#[cfg(test)]
mod strip_metadata_tests {
    use super::{StripLock, strip_failure};

    use crate::test_support::temp_dir;

    fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in chunk_type.iter().chain(data) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    fn save_png_with_text(path: &std::path::Path, keyword: &str, text: &str) {
        const IEND: [u8; 12] = [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];
        let mut png = Vec::new();
        image::RgbaImage::new(4, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert!(png.ends_with(&IEND));
        let iend_at = png.len() - IEND.len();
        let mut data = keyword.as_bytes().to_vec();
        data.push(0);
        data.extend_from_slice(text.as_bytes());
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(&data);
        chunk.extend_from_slice(&png_crc32(b"tEXt", &data).to_be_bytes());
        png.splice(iend_at..iend_at, chunk);
        std::fs::write(path, png).unwrap();
    }

    fn png_text(path: &std::path::Path, keyword: &str) -> Option<String> {
        sharex_tools::metadata::read(path)
            .unwrap()
            .into_iter()
            .find(|e| e.group == "PNG Text" && e.tag == keyword)
            .map(|e| e.value)
    }

    fn has_png_chunk(path: &std::path::Path, kind: &[u8; 4]) -> bool {
        let bytes = std::fs::read(path).unwrap();
        let mut pos = 8;
        while pos + 12 <= bytes.len() {
            let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            if &bytes[pos + 4..pos + 8] == kind {
                return true;
            }
            pos += 12 + len;
        }
        false
    }

    #[test]
    fn stripping_a_png_removes_its_text_and_shows_no_error_box() {
        let dir = temp_dir("png");
        let file = dir.join("a.png");
        save_png_with_text(&file, "Comment", "remove me");
        assert!(image::open(&file).is_ok());
        assert!(has_png_chunk(&file, b"tEXt"));
        assert_eq!(png_text(&file, "Comment").as_deref(), Some("remove me"));

        assert!(strip_failure(&file).is_none());

        assert!(!has_png_chunk(&file, b"tEXt"));
        assert_eq!(png_text(&file, "Comment"), None);
        assert!(image::open(&file).is_ok());
    }

    /// A WebP (stripped in place) with a VP8X header and an EXIF chunk of `exif_len` bytes.
    fn save_webp_with_exif(path: &std::path::Path, exif_len: usize) {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(kind);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(0);
            }
        }
        let mut body = b"WEBP".to_vec();
        chunk(&mut body, b"VP8X", &[0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        chunk(&mut body, b"EXIF", &vec![0xAB; exif_len]);
        let mut riff = b"RIFF".to_vec();
        riff.extend_from_slice(&(body.len() as u32).to_le_bytes());
        riff.extend_from_slice(&body);
        std::fs::write(path, riff).unwrap();
    }

    fn has_riff_chunk(path: &std::path::Path, kind: &[u8; 4]) -> bool {
        let bytes = std::fs::read(path).unwrap();
        let mut pos = 12;
        while pos + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if &bytes[pos..pos + 4] == kind {
                return true;
            }
            pos += 8 + len + (len & 1);
        }
        false
    }

    #[test]
    fn a_second_strip_of_the_same_file_waits_for_the_first() {
        let dir = temp_dir("lock");
        let file = dir.join("a.webp");
        std::fs::write(&file, b"x").unwrap();
        let first = StripLock::acquire(&file);
        let (tx, rx) = std::sync::mpsc::channel();
        // The same file by another spelling still waits: the lock is by canonical path.
        let other_spelling = dir.join(".").join("a.webp");
        let waiter = std::thread::spawn(move || {
            let _second = StripLock::acquire(&other_spelling);
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(), "the second strip started while the first held the file");
        // Another file does not wait.
        drop(StripLock::acquire(&dir.join("b.webp")));
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the second strip starts once the first is done");
        waiter.join().unwrap();
    }

    #[test]
    fn two_strips_of_one_in_place_file_at_once_both_succeed() {
        let dir = temp_dir("concurrent");
        let file = dir.join("a.webp");
        save_webp_with_exif(&file, 4 * 1024 * 1024);
        assert!(has_riff_chunk(&file, b"EXIF"));

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let strips: Vec<_> = (0..2)
            .map(|_| {
                let (file, barrier) = (file.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    strip_failure(&file).map(|mb| mb.text)
                })
            })
            .collect();
        for strip in strips {
            assert_eq!(strip.join().unwrap(), None, "neither strip shows an error box");
        }
        assert!(!has_riff_chunk(&file, b"EXIF"));
        assert!(has_riff_chunk(&file, b"JUNK"));
    }

    #[test]
    fn a_failed_strip_is_the_error_box_titled_sharex_error() {
        let dir = temp_dir("fail");
        let missing = strip_failure(&dir.join("gone.png")).expect("a missing file is an error");
        assert_eq!(missing.text, "The selected file could not be found.");
        assert_eq!(missing.caption, "ShareX - Error");
        assert_eq!(missing.icon, sharex_ui::message_box::Icon::Error);

        let text = dir.join("a.txt");
        std::fs::write(&text, "hello").unwrap();
        let unsupported = strip_failure(&text).expect("a text file cannot be stripped");
        assert!(unsupported.text.contains("not supported"), "{}", unsupported.text);
    }
}

#[cfg(test)]
mod delay_tests {
    use super::*;

    fn config(delay: f64, just_once: bool) -> ApplicationConfig {
        let mut config = ApplicationConfig { screenshot_delay_just_once: just_once, ..Default::default() };
        config.default_task_settings.capture_settings.get_or_insert_with(Default::default).screenshot_delay = delay;
        config
    }

    #[test]
    fn the_delay_is_taken_and_reset_only_when_it_is_the_default_one_used_once() {
        let mut kept = config(1.5, false);
        let task = kept.default_task_settings.clone();
        assert_eq!(take_screenshot_delay(&task, &mut kept), Some(Duration::from_millis(1500)));
        assert_eq!(kept.default_task_settings.capture().screenshot_delay, 1.5);

        let mut once = config(1.5, true);
        let own = TaskSettings { use_default_capture_settings: false, ..task.clone() };
        assert!(take_screenshot_delay(&own, &mut once).is_some());
        assert_eq!(once.default_task_settings.capture().screenshot_delay, 1.5);
        assert!(take_screenshot_delay(&task, &mut once).is_some());
        assert_eq!(once.default_task_settings.capture().screenshot_delay, 0.0);
    }

    #[test]
    fn no_delay_and_one_too_long_wait_not_at_all() {
        for delay in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e300] {
            let mut config = config(delay, false);
            let task = config.default_task_settings.clone();
            assert_eq!(take_screenshot_delay(&task, &mut config), None, "{delay}");
        }
    }
}

#[cfg(test)]
mod open_folder_tests {
    use super::screenshots_folder_to_open;

    #[test]
    fn the_sub_folder_opens_when_it_exists_else_the_parent() {
        let dir = sharex_test_support::temp_path("open-shots");
        let sub = dir.join("2026-11");
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&sub);
        assert_eq!(screenshots_folder_to_open(sub.clone(), dir.clone()), dir);
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(screenshots_folder_to_open(sub.clone(), dir.clone()), sub);
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::{metadata_if_inside, work_area_in};
    use sharex_capture::{PixelRect, WindowInfo};

    fn rect(x: i32, y: i32, width: u32, height: u32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    fn window(app: &str, bounds: PixelRect) -> WindowInfo {
        WindowInfo { title: "CF Capture Target".into(), app_name: app.into(), pid: 1, bounds, handle: 1, kind: sharex_capture::WindowKind::Window }
    }

    #[test]
    fn the_foreground_window_names_a_capture_inside_it() {
        let w = window("powershell", rect(307, 200, 626, 413));
        let meta = metadata_if_inside(Some(w.clone()), rect(350, 260, 400, 250));
        assert_eq!(meta.process_name.as_deref(), Some("powershell"));
        assert_eq!(meta.window_title.as_deref(), Some("CF Capture Target"));
        // Edges count as inside, as `Rectangle.Contains(Rectangle)`.
        assert!(metadata_if_inside(Some(w.clone()), w.bounds).process_name.is_some());
        // Partly outside the window: no name.
        assert_eq!(metadata_if_inside(Some(w), rect(1200, 700, 300, 200)).process_name, None);
    }

    #[test]
    fn explorer_and_no_window_give_no_name() {
        let desktop = window("Explorer", rect(0, 0, 1920, 1080));
        assert_eq!(metadata_if_inside(Some(desktop), rect(0, 0, 1920, 1040)).process_name, None);
        assert_eq!(metadata_if_inside(None, rect(0, 0, 10, 10)).window_title, None);
    }

    #[test]
    fn a_maximized_window_holds_the_work_area_but_not_the_monitor() {
        let monitor = rect(0, 0, 1920, 1080);
        let work = work_area_in(monitor, &[((0, 0, 1920, 1080), (0, 0, 1920, 1040))]);
        assert_eq!(work, rect(0, 0, 1920, 1040));
        let maximized = window("Notepad", rect(0, 0, 1920, 1040));
        assert_eq!(metadata_if_inside(Some(maximized.clone()), work).process_name.as_deref(), Some("Notepad"));
        assert_eq!(metadata_if_inside(Some(maximized), monitor).process_name, None);
        // No work area reported (macOS, Wayland): the monitor's bounds.
        assert_eq!(work_area_in(monitor, &[]), monitor);
    }
}

#[cfg(test)]
mod region_options_tests {
    use super::region_options;
    use sharex_core::settings::task::RegionCaptureOptions;

    #[test]
    fn detect_controls_reaches_region_capture() {
        let mut rc = RegionCaptureOptions::default();
        assert!(region_options(&rc).detect_controls);
        rc.detect_controls = false;
        let options = region_options(&rc);
        assert!(!options.detect_controls);
        assert!(options.detect_windows);
    }
}

#[cfg(test)]
mod monitor_resolve_tests {
    use super::{MonitorTarget, resolve_monitor, specific_monitor};
    use sharex_capture::{MonitorInfo, PixelRect};

    fn mon(id: u32, name: &str, x: i32, y: i32, w: u32, h: u32) -> MonitorInfo {
        MonitorInfo {
            name: name.into(),
            primary: false,
            bounds: PixelRect { x, y, width: w, height: h },
            scale_factor: 1.0,
            logical: (x as f32, y as f32, w as f32, h as f32),
            id,
        }
    }

    #[test]
    fn matches_monitor_across_reordered_lists_and_rejects_missing() {
        // Menu enumerated in xcap/RandR order: [DP-1, eDP-1]; direct capture returned [eDP-1, DP-1].
        let captured = vec![mon(0, "eDP-1", 0, 0, 1920, 1080), mon(0, "DP-1", 1920, 0, 3840, 2160)];
        let target_dp1 = MonitorTarget {
            id: 42,
            name: "DP-1".into(),
            bounds: PixelRect { x: 1920, y: 0, width: 3840, height: 2160 },
        };
        let resolved = resolve_monitor(&captured, &target_dp1).expect("matches DP-1 by name");
        assert_eq!(resolved.name, "DP-1");
        assert_eq!(resolved.bounds.x, 1920);

        // Identical resolution monitors with empty names still disambiguate by bounds.
        let unnamed = vec![mon(0, "", 1920, 0, 1920, 1080), mon(0, "", 0, 0, 1920, 1080)];
        let target_right = MonitorTarget {
            id: 0,
            name: String::new(),
            bounds: PixelRect { x: 1920, y: 0, width: 1920, height: 1080 },
        };
        assert_eq!(resolve_monitor(&unnamed, &target_right).unwrap().bounds.x, 1920);

        // Disconnected monitor on multi-monitor desktop must not silently capture another monitor.
        let missing = MonitorTarget {
            id: 99,
            name: "HDMI-A-1".into(),
            bounds: PixelRect { x: 5760, y: 0, width: 1920, height: 1080 },
        };
        assert!(resolve_monitor(&captured, &missing).is_none());
    }

    #[test]
    fn a_specific_monitor_is_the_one_chosen_or_none() {
        let chosen = |name: &str, x: i32| sharex_core::settings::CaptureMonitor {
            device_name: name.into(),
            bounds: sharex_core::drawing::DRect { x, y: 0, width: 1920, height: 1080 },
        };
        let mut monitors = vec![mon(1, r"\\.\DISPLAY1", 0, 0, 1920, 1080), mon(2, r"\\.\DISPLAY2", 1920, 0, 1920, 1080)];
        // None chosen: the primary one, or the first where none is.
        assert_eq!(specific_monitor(&monitors, None).unwrap().id, 1);
        monitors[1].primary = true;
        assert_eq!(specific_monitor(&monitors, None).unwrap().id, 2);
        // The chosen one, also after it moved.
        assert_eq!(specific_monitor(&monitors, Some(&chosen(r"\\.\DISPLAY1", 0))).unwrap().id, 1);
        assert_eq!(specific_monitor(&monitors, Some(&chosen(r"\\.\DISPLAY2", -1920))).unwrap().id, 2);
        // Not connected: no other one, though one is where it was.
        assert!(specific_monitor(&monitors, Some(&chosen(r"\\.\DISPLAY3", 0))).is_none());
        // Two of the same model on macOS: told apart by where they are, never guessed.
        let twins = [mon(1, "Display #7", 0, 0, 1920, 1080), mon(2, "Display #7", 1920, 0, 1920, 1080)];
        assert_eq!(specific_monitor(&twins, Some(&chosen("Display #7", 1920))).unwrap().id, 2);
        assert!(specific_monitor(&twins, Some(&chosen("Display #7", 500))).is_none());
    }

    #[test]
    fn two_screens_becoming_one_does_not_capture_remaining_wrong_screen() {
        // User selected screen 0 (DP-1, 1920x1080 at 0,0) from a two-monitor layout.
        let selected = MonitorTarget {
            id: 1,
            name: "DP-1".into(),
            bounds: PixelRect { x: 0, y: 0, width: 1920, height: 1080 },
        };

        // Case 1: DP-1 disconnects; remaining HDMI-A-1 stays alone with different bounds.
        let remaining_different_bounds = vec![mon(2, "HDMI-A-1", 0, 0, 2560, 1440)];
        assert!(resolve_monitor(&remaining_different_bounds, &selected).is_none());

        // Case 2: DP-1 disconnects; remaining HDMI-A-1 shifts into the exact reused bounds (0,0,1920,1080)
        // with a conflicting non-empty name (including when Wayland capture reports id: 0).
        let remaining_reused_bounds_name = vec![mon(0, "HDMI-A-1", 0, 0, 1920, 1080)];
        assert!(resolve_monitor(&remaining_reused_bounds_name, &selected).is_none());

        // Case 3: DP-1 disconnects; remaining screen reuses exact bounds with an empty name and conflicting id.
        let remaining_reused_bounds_id = vec![mon(2, "", 0, 0, 1920, 1080)];
        assert!(resolve_monitor(&remaining_reused_bounds_id, &selected).is_none());
    }
}
