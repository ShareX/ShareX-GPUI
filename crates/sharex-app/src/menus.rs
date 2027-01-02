//! The main window navigation and the tray menu (`MainMenuBuilder`).

use crate::destination_menu_model::{
    destinations_menu_model, DestinationMenuItem, DestinationSection, DestinationSectionKind,
};
use crate::jobs::{self, CaptureKind, MonitorTarget};
use crate::state::AppState;
use gpui::App;
use sharex_core::settings::TaskSettings;
use sharex_core::{AfterCaptureTasks, AfterUploadTasks, HotkeyType};
use sharex_icons::{app as i, sidebar, tools};
use sharex_l10n::{main as m, tr};
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use sharex_ui::tool_grid::{ToolCategory, ToolEntry, ToolGridSource};
use std::rc::Rc;

/// A navigation button: a submenu, or a command.
pub enum NavAction {
    Menu(Rc<dyn Fn(&App) -> Vec<FlyoutEntry>>),
    /// The Tools grid.
    Grid(ToolGridSource),
    Command(Rc<dyn Fn(&mut App)>),
}

pub struct NavSection {
    pub label: &'static str,
    pub icon: &'static str,
    /// The picture the sidebar has instead in the Vivid icon pack.
    pub picture: &'static str,
    pub action: NavAction,
}

fn menu(label: &'static str, icon: &'static str, picture: &'static str, build: impl Fn(&App) -> Vec<FlyoutEntry> + 'static) -> NavSection {
    NavSection { label, icon, picture, action: NavAction::Menu(Rc::new(build)) }
}

fn command(label: &'static str, icon: &'static str, picture: &'static str, run: impl Fn(&mut App) + 'static) -> NavSection {
    NavSection { label, icon, picture, action: NavAction::Command(Rc::new(run)) }
}

fn job(job: HotkeyType) -> impl Fn(&mut App) + 'static {
    move |cx| jobs::execute_job(job, None, cx)
}

/// Tools > OCR: `OCRImage(autoHideMainWindow: !_trayMenu)`, so `hide` is true in the main window's menu only.
fn ocr(hide: bool) -> impl Fn(&mut App) + 'static {
    move |cx| {
        #[cfg(test)]
        if tests::record_ocr_start(hide) {
            return;
        }
        let mut task = AppState::get(cx).default_task_settings();
        task.job = HotkeyType::OCR;
        log::info!("executing job: {}", HotkeyType::OCR.name());
        crate::ocr_window::ocr_region_from_menu(task, hide, cx);
    }
}

/// Whether a separator goes immediately before `section` in the main window navigation: the four group starts
/// (`AfterCaptureTasks`, `ApplicationSettings`, `ScreenshotsFolder`, `Debug`), which sit at indices 4, 7, 12 and 16
/// when all sections are shown and stay on their groups when upload entries are left out.
pub(crate) fn nav_separator_before(section: &NavSection) -> bool {
    matches!(section.icon, i::AFTER_CAPTURE_TASKS | i::SETTINGS | i::SCREENSHOTS_FOLDER | i::BUG)
}

/// `BuildNavigation`. Separators go before After capture tasks, Application settings, Screenshots folder and Debug.
pub fn navigation(cx: &App) -> Vec<NavSection> {
    let uploads = !crate::upload::uploads_disabled(cx);
    let uploader_settings = crate::upload::uploader_settings_enabled();
    let mut v = vec![
        menu(tr(m::MainMenuBuilder_Capture), i::CAMERA, sidebar::CAPTURE, |cx| capture_menu(cx, true)),
    ];
    if uploads {
        v.push(menu(tr(m::MainMenuBuilder_Upload), i::UPLOAD, sidebar::UPLOAD, upload_menu));
    }
    v.push(menu(tr(m::MainMenuBuilder_Workflows), i::WORKFLOWS, sidebar::WORKFLOWS, |cx| workflows_menu(cx, false)));
    v.push(NavSection { label: tr(m::MainMenuBuilder_Tools), icon: i::WRENCH, picture: sidebar::TOOLS, action: NavAction::Grid(tools_source(true)) });
    v.push(menu(tr(m::MainMenuBuilder_AfterCaptureTasks), i::AFTER_CAPTURE_TASKS, sidebar::AFTER_CAPTURE_TASKS, after_capture_menu));
    if uploads {
        v.push(menu(tr(m::MainMenuBuilder_AfterUploadTasks), i::AFTER_UPLOAD_TASKS, sidebar::AFTER_UPLOAD_TASKS, after_upload_menu));
        v.push(menu(tr(m::MainMenuBuilder_Destinations), i::DESTINATIONS, sidebar::DESTINATIONS, destinations_menu));
    }
    v.push(command(tr(m::MainMenuBuilder_ApplicationSettings), i::SETTINGS, sidebar::APPLICATION_SETTINGS, crate::app_settings::open));
    v.push(command(tr(m::MainMenuBuilder_TaskSettings), i::SLIDERS, sidebar::TASK_SETTINGS, crate::task_settings::open_default));
    v.push(command(tr(m::MainMenuBuilder_HotkeySettings), i::KEYBOARD, sidebar::HOTKEY_SETTINGS, crate::hotkey_settings::open));
    if uploader_settings {
        v.push(command(tr(m::MainMenuBuilder_DestinationSettings), i::DESTINATION_SETTINGS, sidebar::DESTINATION_SETTINGS, |cx: &mut App| crate::destination_settings::open(cx)));
        v.push(command(tr(m::MainMenuBuilder_CustomUploaderSettings), i::CUSTOM_UPLOADER_SETTINGS, sidebar::CUSTOM_UPLOADER_SETTINGS, |cx: &mut App| crate::custom_uploader_settings::open(cx)));
    }
    v.push(command(tr(m::MainMenuBuilder_ScreenshotsFolder), i::SCREENSHOTS_FOLDER, sidebar::SCREENSHOTS_FOLDER, job(HotkeyType::OpenScreenshotsFolder)));
    v.push(command(tr(m::MainMenuBuilder_History), i::HISTORY, sidebar::HISTORY, job(HotkeyType::OpenHistory)));
    v.push(command(tr(m::MainMenuBuilder_ImageHistory), i::IMAGE_HISTORY, sidebar::IMAGE_HISTORY, job(HotkeyType::OpenImageHistory)));
    v.push(command(tr(m::MainMenuBuilder_Stats), i::BAR_CHART, sidebar::STATS, |cx: &mut App| crate::history::open_stats(cx)));
    v.push(menu(tr(m::MainMenuBuilder_Debug), i::BUG, sidebar::DEBUG, debug_menu));
    v.push(command(tr(m::MainMenuBuilder_Donate), i::HEART, sidebar::DONATE, |_| open_url("https://getsharex.com/donate")));
    v.push(command(tr(m::MainMenuBuilder_FollowShareX), i::FOLLOW, sidebar::FOLLOW_SHAREX, |_| open_url("https://x.com/ShareX")));
    v.push(command(tr(m::MainMenuBuilder_Discord), i::DISCORD, sidebar::DISCORD, |_| open_url("https://discord.gg/ShareX")));
    v.push(command(tr(m::MainMenuBuilder_About), i::INFO, sidebar::ABOUT, crate::about_window::show));
    v
}

pub use sharex_core::shell::open_url;

fn capture(kind: CaptureKind, hide: bool) -> impl Fn(&mut App) + 'static {
    move |cx| {
        let task = AppState::get(cx).default_task_settings();
        jobs::capture(kind.clone(), task, hide, cx);
    }
}

/// The Capture menu. `hide` is `autoHide = !_trayMenu`: captures from the main window hide it first.
fn capture_menu(cx: &App, hide: bool) -> Vec<FlyoutEntry> {
    let capture = AppState::get(cx).config.default_task_settings.capture();
    let delay = capture.screenshot_delay;
    vec![
        FlyoutEntry::item(tr(m::MainMenuBuilder_Fullscreen), i::FULLSCREEN, self::capture(CaptureKind::Fullscreen, hide)),
        FlyoutEntry::parent(tr(m::MainMenuBuilder_Window), i::WINDOW, move |cx| window_menu(cx, hide)),
        FlyoutEntry::parent(tr(m::MainMenuBuilder_Monitor), i::MONITOR, move |cx| monitor_menu(cx, hide)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_Region), i::REGION, self::capture(CaptureKind::Region, hide)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_RegionTransparent), i::REGION_TRANSPARENT, move |cx| {
            let task = AppState::get(cx).default_task_settings();
            jobs::transparent_region_from_menu(task, hide, cx);
        }),
        FlyoutEntry::item(tr(m::MainMenuBuilder_LastRegion), i::LAST_REGION, self::capture(CaptureKind::LastRegion, hide)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_ScreenRecording), i::SCREEN_RECORDING, job(HotkeyType::ScreenRecorder)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_ScreenRecordingGif), i::FILM, job(HotkeyType::ScreenRecorderGIF)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_ScrollingCapture), i::SCROLLING_CAPTURE, |cx| crate::scrolling_capture_window::start_stop(AppState::get(cx).default_task_settings(), cx)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_AutoCapture), i::AUTO_CAPTURE, |cx| crate::auto_capture_window::show(AppState::get(cx).default_task_settings(), cx)),
        FlyoutEntry::Separator,
        FlyoutEntry::item(tr(m::MainMenuBuilder_ShowCursor), i::POINTER, |cx| {
            let c = AppState::get_mut(cx).config.default_task_settings.capture_settings.get_or_insert_with(Default::default);
            c.show_cursor = !c.show_cursor;
        })
        .toggle(Toggle::CheckBox(capture.show_cursor)),
        FlyoutEntry::parent(tr(m::ScreenshotDelay0S).replace("{0}", &format_delay(delay)), i::TIMER, delay_menu),
    ]
}

fn format_delay(v: f64) -> String {
    sharex_core::locale::decimal_up_to(v, 1)
}

/// `BuildWindowMenu`: the visible windows with their icons; one is restored, activated and captured
/// (`new CaptureWindow(handle).Capture(!_trayMenu)`).
fn window_menu(cx: &App, hide: bool) -> Vec<FlyoutEntry> {
    // The main window's title, to know it in the list where its native handle does not name it (Linux, macOS).
    let main_title = (!cfg!(windows)).then(|| crate::progress_ui::shown_title(cx));
    let mut items: Vec<FlyoutEntry> = sharex_capture::visible_windows()
        .into_iter()
        .map(|w| {
            let title = crate::main_window::task_menu::truncate_with_ending(&w.title, 50, "...");
            let handle = w.handle;
            let is_main = w.pid == std::process::id() && main_title.as_ref() == Some(&w.title);
            let entry = FlyoutEntry::item(title, "", move |cx| {
                let task = AppState::get(cx).default_task_settings();
                // `AllowAutoHideForm`: the main window is not hidden when it is the window captured. Picked from its
                // own Capture menu, it is captured once it has drawn itself without the flyout (C# closes the menu in
                // the click). Its handle is read from a task: the click runs inside the main window's update, where
                // the window can't be read.
                cx.spawn(async move |cx| {
                    let own = hide && (is_main || cx.update(crate::main_window::native_handle).is_some_and(|h| h as u64 == handle));
                    if own {
                        crate::main_window::frame_without_flyout(cx).await;
                    }
                    cx.update(|cx| jobs::capture(CaptureKind::Window(handle), task, hide && !own, cx));
                })
                .detach();
            });
            match sharex_tools::inspect_window::icon(handle as isize) {
                Some(icon) => entry.image_icon(sharex_ui::to_render_image(icon)),
                None => entry,
            }
        })
        .collect();
    if items.is_empty() {
        items.push(FlyoutEntry::disabled(tr(m::MainMenuBuilder_NoWindowsFound), i::WINDOW));
    }
    items
}

fn monitor_menu(_: &App, hide: bool) -> Vec<FlyoutEntry> {
    let monitors = sharex_capture::monitors().unwrap_or_default();
    monitors
        .iter()
        .enumerate()
        .map(|(index, mon)| {
            let target = MonitorTarget {
                id: mon.id,
                name: mon.name.clone(),
                bounds: mon.bounds,
            };
            FlyoutEntry::item(format!("{}. {}x{}", index + 1, mon.bounds.width, mon.bounds.height), i::MONITOR, move |cx| {
                let task = AppState::get(cx).default_task_settings();
                jobs::capture(CaptureKind::Monitor(target.clone()), task, hide, cx);
            })
        })
        .collect()
}

fn delay_menu(cx: &App) -> Vec<FlyoutEntry> {
    let config = &AppState::get(cx).config;
    let current = config.default_task_settings.capture().screenshot_delay;
    let mut items: Vec<FlyoutEntry> = (0..6)
        .map(|d| {
            FlyoutEntry::item(tr(m::ScreenshotDelay0S).replace("{0}", &d.to_string()), if d == 0 { i::TIMER_OFF } else { i::TIMER }, move |cx| {
                AppState::get_mut(cx).config.default_task_settings.capture_settings.get_or_insert_with(Default::default).screenshot_delay = d as f64;
            })
            .toggle(Toggle::Radio((current - d as f64).abs() < 0.01))
        })
        .collect();
    items.push(FlyoutEntry::Separator);
    items.push(
        FlyoutEntry::item(tr(m::MainMenuBuilder_ScreenshotDelayJustOnce), i::TIMER, |cx| {
            let c = &mut AppState::get_mut(cx).config;
            c.screenshot_delay_just_once = !c.screenshot_delay_just_once;
        })
        .toggle(Toggle::CheckBox(config.screenshot_delay_just_once)),
    );
    items
}

fn upload_menu(_: &App) -> Vec<FlyoutEntry> {
    vec![
        FlyoutEntry::item(tr(m::MainMenuBuilder_UploadFile), i::FILE_UPLOAD, job(HotkeyType::FileUpload)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_UploadFolder), i::FOLDER_UPLOAD, job(HotkeyType::FolderUpload)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_UploadClipboard), i::UPLOAD_CLIPBOARD, |cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::upload_dialogs::clipboard_upload_main_window(task, cx);
        }),
        FlyoutEntry::item(tr(m::MainMenuBuilder_UploadText), i::FILE_TEXT, job(HotkeyType::UploadText)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_UploadUrl), i::LINK, job(HotkeyType::UploadURL)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_DragAndDropUpload), i::DRAG_DROP_UPLOAD, job(HotkeyType::DragDropUpload)),
        FlyoutEntry::item(tr(m::MainMenuBuilder_ShortenUrl), i::SHORT_LINK, job(HotkeyType::ShortenURL)),
    ]
}

/// `MainMenuBuilder.BuildWorkflowsMenu`: the hotkeys' jobs, with their hotkeys.
fn workflows_menu(cx: &App, tray: bool) -> Vec<FlyoutEntry> {
    let state = AppState::get(cx);
    workflow_entries(&state.hotkeys.hotkeys, state.config.workflows_only_show_edited, tray)
}

/// The workflows of `hotkeys`, then, in the main window's menu only (`if (!_trayMenu)`), a separator and "Add workflows
/// from Hotkey settings...": the tray's menu has the workflows alone.
fn workflow_entries(hotkeys: &[sharex_core::settings::HotkeySettings], only_edited: bool, tray: bool) -> Vec<FlyoutEntry> {
    let mut items = Vec::new();
    for (index, hotkey) in hotkeys.iter().enumerate() {
        let t = &hotkey.task_settings;
        if t.job == HotkeyType::None || (only_edited && t.is_using_default_settings()) {
            continue;
        }
        let mut title = t.display_name();
        if !t.is_using_default_settings() {
            title.push('*');
        }
        if hotkey.hotkey_info.is_valid() {
            title.push_str(&format!("    {}", hotkey.hotkey_info.display()));
        }
        items.push(FlyoutEntry::item(title, job_icon(t.job), move |cx| {
            let Some(h) = AppState::get(cx).hotkeys.hotkeys.get(index).cloned() else { return };
            jobs::execute_job(h.task_settings.job, Some(h.task_settings), cx);
        }));
    }
    if tray {
        return items;
    }
    if !items.is_empty() {
        items.push(FlyoutEntry::Separator);
    }
    items.push(FlyoutEntry::item(tr(m::MainMenuBuilder_AddWorkflowsFromHotkeySettings), i::KEYBOARD, crate::hotkey_settings::open));
    items
}

/// Whether ShareX offers `job` on this platform: the Borderless window and the Mouse highlighter only where they can
/// run (D164, #1532). ShareX lists them everywhere and they can only fail. A hotkey already set to one still runs it.
/// The Pixel editor is never offered: the Rust app has none, so a hotkey kept from older settings
/// stays listed and does nothing.
pub fn job_offered(job: HotkeyType) -> bool {
    offered_with(job, sharex_tools::borderless_window::available(), sharex_tools::mouse_highlighter::AVAILABLE)
}

/// Whether `job` is offered where it runs with the default task settings (the actions toolbar, a click on the tray icon):
/// "Capture specific monitor" isn't, as only a hotkey keeps a monitor.
pub fn job_offered_without_hotkey(job: HotkeyType) -> bool {
    job != HotkeyType::SpecificMonitor && job_offered(job)
}

fn offered_with(job: HotkeyType, borderless: bool, highlighter: bool) -> bool {
    match job {
        HotkeyType::BorderlessWindow | HotkeyType::ActiveWindowBorderless => borderless,
        HotkeyType::MouseHighlighter => highlighter,
        HotkeyType::PixelEditor => false,
        _ => true,
    }
}

/// `TaskHelpers.FindMenuIcon`.
pub fn job_icon(job: HotkeyType) -> &'static str {
    use HotkeyType::*;
    match job {
        None => i::CIRCLE_DASHED,
        FileUpload => i::FILE_UPLOAD,
        FolderUpload => i::FOLDER_UPLOAD,
        ClipboardUpload => i::UPLOAD_CLIPBOARD,
        ClipboardUploadWithContentViewer => i::CLIPBOARD_VIEWER,
        UploadText => i::FILE_TEXT,
        UploadURL => i::LINK,
        DragDropUpload => i::DRAG_DROP_UPLOAD,
        ShortenURL => i::SHORT_LINK,
        StopUploads => i::CIRCLE_STOP,
        PrintScreen => i::FULLSCREEN,
        ActiveWindow => i::WINDOW,
        CustomWindow => i::WINDOW,
        ActiveMonitor | SpecificMonitor => i::MONITOR,
        RectangleRegion => i::REGION,
        RectangleTransparent => i::REGION_TRANSPARENT,
        CustomRegion => i::CROP,
        LastRegion => i::LAST_REGION,
        ScrollingCapture => i::SCROLLING_CAPTURE,
        AutoCapture => i::AUTO_CAPTURE,
        StartAutoCapture => i::CIRCLE_PLAY,
        StopAutoCapture => i::TIMER_OFF,
        ScreenRecorder => i::SCREEN_RECORDING,
        ScreenRecorderActiveWindow => i::WINDOW,
        ScreenRecorderCustomRegion => i::CROP,
        StartScreenRecorder => i::CIRCLE_PLAY,
        ScreenRecorderGIF => i::FILM,
        ScreenRecorderGIFActiveWindow => i::FILM,
        ScreenRecorderGIFCustomRegion => i::CROP,
        StartScreenRecorderGIF => i::CIRCLE_PLAY,
        StopScreenRecording => i::CIRCLE_STOP,
        PauseScreenRecording => i::CIRCLE_PAUSE,
        AbortScreenRecording => i::CIRCLE_X,
        ColorPicker => i::PALETTE,
        ScreenColorPicker => i::SCREEN_COLOR_PICKER,
        Ruler => i::MEASURE,
        ClassicRuler => i::RULER,
        MouseHighlighter => i::MOUSE_HIGHLIGHTER,
        PinToScreen => i::PIN,
        PinToScreenFromScreen => i::PICTURE_IN_PICTURE,
        PinToScreenFromClipboard => i::CLIPBOARD,
        PinToScreenFromFile => i::FILE_IMAGE,
        PinToScreenCloseAll => i::UNPIN,
        ImageEditor => i::IMAGE_EDITOR,
        PhotoEditor => i::LAYERS,
        PixelEditor => i::PIXEL_EDITOR,
        ImageBeautifier => i::IMAGE_BEAUTIFIER,
        ImageEffects => i::MAGIC_WAND,
        ImageViewer => i::EYE,
        BackgroundRemover => i::BACKGROUND_REMOVER,
        ImageComparer => i::IMAGE_COMPARER,
        IconConverter => i::ICON_CONVERTER,
        ImageCombiner => i::COMBINE,
        ImageSplitter => i::SPLIT,
        ImageResizer => i::RESIZE,
        ImageConverter => i::IMAGE_CONVERTER,
        ImageWatermark => i::STAMP,
        ImageThumbnailer => i::IMAGE_THUMBNAILER,
        VideoConverter => i::VIDEO_CONVERTER,
        VideoTrimmer => i::SCISSORS,
        AnimatedGifTrimmer => i::SCISSORS_FRAME,
        VideoEditor => i::FILM,
        AudioEditor => i::AUDIO,
        VideoThumbnailer => i::CLAPPERBOARD,
        AnalyzeImage => i::ROBOT,
        OCR => i::TEXT_RECOGNITION,
        QRCode => i::QR_CODE,
        QRCodeDecodeFromScreen => i::SCAN_EYE,
        QRCodeScanRegion => i::QR_SCAN,
        HashCheck => i::HASH,
        Metadata => i::TAG,
        StripMetadata => i::FILE_DELETE,
        IndexFolder => i::FOLDER_TREE,
        ClipboardViewer => i::CLIPBOARD_VIEWER,
        BorderlessWindow => i::BORDERLESS_WINDOW,
        ActiveWindowBorderless => i::BORDERLESS_WINDOW,
        ActiveWindowTopMost => i::PIN,
        InspectWindow => i::INSPECT_WINDOW,
        NetworkMonitor => i::ACTIVITY,
        MonitorTest => i::MONITOR_TEST,
        DisableHotkeys => i::KEYBOARD_OFF,
        OpenMainWindow => i::WINDOW,
        OpenScreenshotsFolder => i::SCREENSHOTS_FOLDER,
        OpenHistory => i::HISTORY,
        OpenImageHistory => i::IMAGE_HISTORY,
        ToggleActionsToolbar => i::TOOLBAR,
        ToggleTrayMenu => i::MENU,
        ExitShareX => i::EXIT,
    }
}

/// `BuildToolCategories`: the tools in their categories, for the Tools grid. Ids are the setting names ShareX keeps
/// in `HiddenTools` (the names of the label strings). `hide` is `!_trayMenu`: OCR from the main window's grid hides it.
fn tool_categories(cx: &App, hide: bool) -> Vec<ToolCategory> {
    let hidden = &AppState::get(cx).config.hidden_tools;
    macro_rules! t {
        ($key:ident, $icon:expr, $picture:expr, $action:expr) => {
            ToolEntry {
                id: stringify!($key),
                label: tr(m::$key).into(),
                icon: $icon,
                picture: $picture,
                badge: None,
                visible: !hidden.iter().any(|h| h == stringify!($key)),
                enabled: true,
                action: Rc::new($action),
            }
        };
    }
    let new = |tool: ToolEntry| ToolEntry { badge: Some(tr(m::MainMenuBuilder_NewBadge).into()), ..tool };
    let offered = |on: HotkeyType, tool: ToolEntry| job_offered(on).then_some(tool);
    vec![
        ToolCategory::new(
            tr(m::MainMenuBuilder_ToolCategoryScreen),
            [
                Some(t!(MainMenuBuilder_ColorPicker, i::PALETTE, tools::COLOR_PICKER, job(HotkeyType::ColorPicker))),
                Some(t!(MainMenuBuilder_Ruler, i::MEASURE, tools::MEASURE, job(HotkeyType::Ruler))),
                offered(HotkeyType::MouseHighlighter, t!(MainMenuBuilder_MouseHighlighter, i::MOUSE_HIGHLIGHTER, tools::MOUSE_HIGHLIGHTER, crate::mouse_highlighter_settings::show)),
                Some(t!(MainMenuBuilder_PinToScreenDialog, i::PIN, tools::PIN_TO_SCREEN, job(HotkeyType::PinToScreen))),
                Some(t!(MainMenuBuilder_ClassicRuler, i::RULER, tools::RULER, job(HotkeyType::ClassicRuler))),
                Some(t!(MainMenuBuilder_ScreenColorPicker, i::SCREEN_COLOR_PICKER, tools::SCREEN_COLOR_PICKER, job(HotkeyType::ScreenColorPicker))),
            ]
            .into_iter()
            .flatten()
            .collect(),
        ),
        ToolCategory::new(
            tr(m::MainMenuBuilder_ToolCategoryImages),
            vec![
                t!(MainMenuBuilder_BackgroundRemover, i::BACKGROUND_REMOVER, tools::BACKGROUND_REMOVER, job(HotkeyType::BackgroundRemover)),
                t!(MainMenuBuilder_IconConverter, i::ICON_CONVERTER, tools::ICON_CONVERTER, job(HotkeyType::IconConverter)),
                t!(MainMenuBuilder_ImageBeautifier, i::IMAGE_BEAUTIFIER, tools::IMAGE_BEAUTIFIER, job(HotkeyType::ImageBeautifier)),
                t!(MainMenuBuilder_ImageCombiner, i::COMBINE, tools::IMAGE_COMBINER, job(HotkeyType::ImageCombiner)),
                t!(MainMenuBuilder_ImageComparer, i::IMAGE_COMPARER, tools::IMAGE_COMPARER, job(HotkeyType::ImageComparer)),
                t!(MainMenuBuilder_ImageConverter, i::IMAGE_CONVERTER, tools::IMAGE_CONVERTER, job(HotkeyType::ImageConverter)),
                t!(MainMenuBuilder_ImageEditor, i::IMAGE_EDITOR, tools::IMAGE_EDITOR, job(HotkeyType::ImageEditor)),
                t!(MainMenuBuilder_ImageEffects, i::MAGIC_WAND, tools::IMAGE_EFFECTS, job(HotkeyType::ImageEffects)),
                t!(MainMenuBuilder_ImageResizer, i::RESIZE, tools::IMAGE_RESIZER, job(HotkeyType::ImageResizer)),
                t!(MainMenuBuilder_ImageSplitter, i::SPLIT, tools::IMAGE_SPLITTER, job(HotkeyType::ImageSplitter)),
                t!(MainMenuBuilder_ImageThumbnailer, i::IMAGE_THUMBNAILER, tools::IMAGE_THUMBNAILER, job(HotkeyType::ImageThumbnailer)),
                new(t!(MainMenuBuilder_PhotoEditor, i::LAYERS, tools::PHOTO_EDITOR, job(HotkeyType::PhotoEditor))),
                t!(MainMenuBuilder_ImageViewer, i::EYE, tools::IMAGE_VIEWER, job(HotkeyType::ImageViewer)),
                t!(MainMenuBuilder_ImageWatermark, i::STAMP, tools::IMAGE_WATERMARK, job(HotkeyType::ImageWatermark)),
            ],
        ),
        ToolCategory::new(
            tr(m::MainMenuBuilder_ToolCategoryVideo),
            vec![
                t!(MainMenuBuilder_AnimatedGifMaker, i::ANIMATED_GIF_MAKER, tools::ANIMATED_GIF_MAKER, crate::animated_gif_maker_window::show),
                t!(MainMenuBuilder_AnimatedGifTrimmer, i::SCISSORS_FRAME, tools::ANIMATED_GIF_TRIMMER, job(HotkeyType::AnimatedGifTrimmer)),
                new(t!(MainMenuBuilder_AudioEditor, i::AUDIO, tools::AUDIO_EDITOR, job(HotkeyType::AudioEditor))),
                t!(MainMenuBuilder_VideoConverter, i::VIDEO_CONVERTER, tools::VIDEO_CONVERTER, job(HotkeyType::VideoConverter)),
                new(t!(MainMenuBuilder_VideoEditor, i::FILM, tools::VIDEO_EDITOR, job(HotkeyType::VideoEditor))),
                new(t!(MainMenuBuilder_VideoPlayer, i::CIRCLE_PLAY, tools::VIDEO_PLAYER, |cx| crate::video_player::open(None, cx))),
                t!(MainMenuBuilder_VideoThumbnailer, i::CLAPPERBOARD, tools::VIDEO_THUMBNAILER, job(HotkeyType::VideoThumbnailer)),
                new(t!(MainMenuBuilder_VideoTrimmer, i::SCISSORS, tools::VIDEO_TRIMMER, job(HotkeyType::VideoTrimmer))),
            ],
        ),
        ToolCategory::new(
            tr(m::MainMenuBuilder_ToolCategoryData),
            vec![
                t!(MainMenuBuilder_AnalyzeImage, i::ROBOT, tools::ANALYZE_IMAGE, job(HotkeyType::AnalyzeImage)),
                t!(MainMenuBuilder_HashChecker, i::HASH, tools::HASH_CHECKER, job(HotkeyType::HashCheck)),
                t!(MainMenuBuilder_IndexFolder, i::FOLDER_TREE, tools::INDEX_FOLDER, crate::directory_indexer_window::show),
                t!(MainMenuBuilder_Metadata, i::TAG, tools::METADATA, job(HotkeyType::Metadata)),
                t!(MainMenuBuilder_OCR, i::TEXT_RECOGNITION, tools::OCR, ocr(hide)),
                t!(MainMenuBuilder_QRCode, i::QR_CODE, tools::QR_CODE, job(HotkeyType::QRCode)),
                t!(MainMenuBuilder_RemoteStorageBrowser, i::REMOTE_STORAGE_BROWSER, tools::REMOTE_STORAGE_BROWSER, crate::remote_storage_browser::open),
            ],
        ),
        ToolCategory::new(
            tr(m::MainMenuBuilder_ToolCategorySystem),
            [
                offered(HotkeyType::BorderlessWindow, t!(MainMenuBuilder_BorderlessWindow, i::BORDERLESS_WINDOW, tools::BORDERLESS_WINDOW, job(HotkeyType::BorderlessWindow))),
                Some(t!(MainMenuBuilder_ClipboardViewer, i::CLIPBOARD_VIEWER, tools::CLIPBOARD_VIEWER, job(HotkeyType::ClipboardViewer))),
                Some(t!(MainMenuBuilder_InspectWindow, i::INSPECT_WINDOW, tools::INSPECT_WINDOW, job(HotkeyType::InspectWindow))),
                Some(t!(MainMenuBuilder_MonitorTest, i::MONITOR_TEST, tools::MONITOR_TEST, job(HotkeyType::MonitorTest))),
                Some(t!(MainMenuBuilder_NetworkMonitor, i::ACTIVITY, tools::NETWORK_MONITOR, job(HotkeyType::NetworkMonitor))),
            ]
            .into_iter()
            .flatten()
            .collect(),
        ),
    ]
}

/// The Tools grid's tools, and `SetToolVisibility` (saved right away, as ShareX does). `hide` is `!_trayMenu`: true
/// for the main window's grid, false for the tray's.
pub fn tools_source(hide: bool) -> ToolGridSource {
    ToolGridSource {
        categories: Rc::new(move |cx| tool_categories(cx, hide)),
        set_visible: Rc::new(|id, visible, cx| {
            let state = AppState::get_mut(cx);
            let hidden = &mut state.config.hidden_tools;
            let changed = if visible {
                let before = hidden.len();
                hidden.retain(|h| h != id);
                hidden.len() != before
            } else if !hidden.iter().any(|h| h == id) {
                hidden.push(id.to_string());
                true
            } else {
                false
            };
            if changed {
                state.save();
            }
        }),
    }
}

/// `GetAfterCaptureTaskIcon`.
pub(crate) fn after_capture_icon(t: AfterCaptureTasks) -> &'static str {
    let table: [(AfterCaptureTasks, &'static str); 23] = [
        (AfterCaptureTasks::ShowQuickTaskMenu, i::MENU),
        (AfterCaptureTasks::ShowAfterCaptureWindow, i::WINDOW),
        (AfterCaptureTasks::BeautifyImage, i::IMAGE_BEAUTIFIER),
        (AfterCaptureTasks::AddImageEffects, i::MAGIC_WAND),
        (AfterCaptureTasks::AnnotateImage, i::IMAGE_EDITOR),
        (AfterCaptureTasks::OpenInPhotoEditor, i::LAYERS),
        (AfterCaptureTasks::CopyImageToClipboard, i::CLIPBOARD_IMAGE),
        (AfterCaptureTasks::PinToScreen, i::PIN),
        (AfterCaptureTasks::SendImageToPrinter, i::PRINTER),
        (AfterCaptureTasks::SaveImageToFile, i::SAVE),
        (AfterCaptureTasks::SaveImageToFileWithDialog, i::SAVE_AS),
        (AfterCaptureTasks::SaveThumbnailImageToFile, i::IMAGE_DOWNLOAD),
        (AfterCaptureTasks::PerformActions, i::TERMINAL),
        (AfterCaptureTasks::CopyFileToClipboard, i::CLIPBOARD_COPY),
        (AfterCaptureTasks::CopyFilePathToClipboard, i::CLIPBOARD_LIST),
        (AfterCaptureTasks::CopyFolderPathToClipboard, i::FOLDER_BOOKMARK),
        (AfterCaptureTasks::ShowInExplorer, i::FOLDER_OPEN),
        (AfterCaptureTasks::AnalyzeImage, i::ROBOT),
        (AfterCaptureTasks::ScanQRCode, i::QR_CODE),
        (AfterCaptureTasks::DoOCR, i::TEXT_RECOGNITION),
        (AfterCaptureTasks::ShowBeforeUploadWindow, i::WINDOW),
        (AfterCaptureTasks::UploadImageToHost, i::CLOUD_UPLOAD),
        (AfterCaptureTasks::DeleteFile, i::TRASH),
    ];
    table.iter().find(|(f, _)| *f == t).map(|(_, i)| *i).unwrap_or(i::CIRCLE)
}

/// The After capture tasks menu of the main window and the tray. Like the After upload tasks menu, it outlines its
/// checked items in the accent color instead of marking them on the left.
fn after_capture_menu(cx: &App) -> Vec<FlyoutEntry> {
    let state = AppState::get(cx);
    let value = state.config.default_task_settings.after_capture_job;
    let uploads = !crate::upload::uploads_disabled(cx);
    AfterCaptureTasks::ALL
        .iter()
        .filter(|(f, _)| uploads || !(*f == AfterCaptureTasks::ShowBeforeUploadWindow || *f == AfterCaptureTasks::UploadImageToHost))
        .map(|(flag, _)| {
            let flag = *flag;
            let entry = FlyoutEntry::item(sharex_core::text::after_capture_task_description(flag), after_capture_icon(flag), move |cx| {
                AppState::get_mut(cx).config.default_task_settings.after_capture_job.toggle(flag);
            })
            .toggle(Toggle::CheckBox(value.contains(flag)))
            .bold_when_checked()
            .outline_when_checked();
            // `createChildren: BuildImageEffectPresetMenu`.
            if flag == AfterCaptureTasks::AddImageEffects { entry.with_children(image_effect_preset_menu) } else { entry }
        })
        .collect()
}

/// `BuildImageEffectPresetMenu`: the default task settings' presets, the selected one checked; "No image effect
/// presets" when there are none.
fn image_effect_preset_menu(cx: &App) -> Vec<FlyoutEntry> {
    let image = AppState::get(cx).config.default_task_settings.image();
    let selected = image.selected_image_effect_preset;
    let items: Vec<FlyoutEntry> = image
        .image_effect_presets
        .iter()
        .enumerate()
        .map(|(index, preset)| {
            FlyoutEntry::item(preset.display_name().to_string(), "", move |cx| {
                let task = &mut AppState::get_mut(cx).config.default_task_settings;
                task.image_settings.get_or_insert_with(Default::default).selected_image_effect_preset = index as i32;
                crate::image_effects_window::presets_changed();
            })
            .toggle(Toggle::Radio(index as i32 == selected))
            .bold_when_checked()
        })
        .collect();
    if items.is_empty() {
        return vec![FlyoutEntry::disabled(tr(m::MainMenuBuilder_NoImageEffectPresets), "")];
    }
    items
}

fn after_upload_icon(t: AfterUploadTasks) -> &'static str {
    match AfterUploadTasks::name_of(t) {
        "ShowAfterUploadWindow" => i::WINDOW,
        "UseURLShortener" => i::SHORT_LINK,
        "ShareURL" => i::SHARE,
        "CopyURLToClipboard" => i::CLIPBOARD_LINK,
        "OpenURL" => i::EXTERNAL_LINK,
        "ShowQRCode" => i::QR_CODE,
        _ => i::CIRCLE,
    }
}

fn after_upload_menu(cx: &App) -> Vec<FlyoutEntry> {
    let value = AppState::get(cx).config.default_task_settings.after_upload_job;
    AfterUploadTasks::ALL
        .iter()
        .map(|(flag, _)| {
            let flag = *flag;
            FlyoutEntry::item(sharex_core::text::after_upload_task_description(flag), after_upload_icon(flag), move |cx| {
                AppState::get_mut(cx).config.default_task_settings.after_upload_job.toggle(flag);
            })
            .toggle(Toggle::CheckBox(value.contains(flag)))
            .bold_when_checked()
            .outline_when_checked()
        })
        .collect()
}

/// Where a Destinations menu reads its task settings from and writes picks back to: the default task
/// settings for the tray and main menu, or one target's settings on the Task page (`BuildDestinationsMenu(settings)`).
#[derive(Clone)]
pub struct DestinationBinding {
    read: Rc<dyn Fn(&App) -> TaskSettings>,
    write: Rc<dyn Fn(&mut App, Box<dyn FnOnce(&mut TaskSettings)>)>,
}

impl DestinationBinding {
    pub fn new(
        read: impl Fn(&App) -> TaskSettings + 'static,
        write: impl Fn(&mut App, Box<dyn FnOnce(&mut TaskSettings)>) + 'static,
    ) -> Self {
        Self { read: Rc::new(read), write: Rc::new(write) }
    }

    /// The default task settings (tray and main menu).
    fn defaults() -> Self {
        Self::for_target(DestinationTarget::Defaults)
    }

    /// Reads and writes exactly one target's task settings: the defaults, or one hotkey's.
    pub fn for_target(target: DestinationTarget) -> Self {
        Self::new(
            move |cx| {
                let state = AppState::get(cx);
                match target {
                    DestinationTarget::Defaults => state.config.default_task_settings.clone(),
                    DestinationTarget::Hotkey(id) => state.hotkeys.by_id(id).map(|h| h.task_settings.clone()).unwrap_or_default(),
                }
            },
            move |cx, f| {
                let state = AppState::get_mut(cx);
                with_target_settings(target, &mut state.config.default_task_settings, &mut state.hotkeys.hotkeys, f);
            },
        )
    }
}

/// Which task settings a Destinations menu edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationTarget {
    Defaults,
    Hotkey(sharex_core::settings::HotkeyId),
}

/// Runs `f` on the target's settings only: `defaults` for `Defaults`, one hotkey's for `Hotkey(id)` (nothing
/// if it is gone). Pure, so the write routing is tested without an `App`.
fn with_target_settings(
    target: DestinationTarget,
    defaults: &mut TaskSettings,
    hotkeys: &mut [sharex_core::settings::HotkeySettings],
    f: impl FnOnce(&mut TaskSettings),
) {
    match target {
        DestinationTarget::Defaults => f(defaults),
        DestinationTarget::Hotkey(id) => {
            if let Some(h) = hotkeys.iter_mut().find(|h| h.id() == Some(id)) {
                f(&mut h.task_settings)
            }
        }
    }
}

/// `BuildDestinationsMenu`: the uploaders of each data type; the selected one is in the accent color.
/// The pure model in `destination_menu_model` is built from the default task settings and mapped onto
/// flyout entries here.
fn destinations_menu(cx: &App) -> Vec<FlyoutEntry> {
    destination_entries(cx, &DestinationBinding::defaults(), true, true)
}

/// The Destinations menu bound to `binding`'s task settings. `with_settings_item` appends the separator and
/// "Destination settings..." (the tray's menu has it; the Task page's `Destinations...` menu does not).
/// `accent_text` draws each category's selected destination in the accent color (the tray's menu does; the
/// Task page's `Destinations...` menu shows the category headers as plain menu text).
pub fn destination_entries(cx: &App, binding: &DestinationBinding, with_settings_item: bool, accent_text: bool) -> Vec<FlyoutEntry> {
    let model = destinations_menu_model(&(binding.read)(cx));
    let mut items: Vec<FlyoutEntry> = model.sections.iter().map(|s| section_entry(binding, s, accent_text)).collect();
    if with_settings_item {
        items.push(FlyoutEntry::Separator);
        items.push(FlyoutEntry::item(model.settings_item, i::DESTINATION_SETTINGS, crate::destination_settings::open));
    }
    items
}

/// One category submenu. The header and accent text are fixed when the Destinations menu is built; the
/// submenu's items are re-read from the state when it opens, and the nested "File uploader" children from
/// that same moment, matching the menu's behaviour before the model existed.
fn section_entry(binding: &DestinationBinding, section: &DestinationSection, accent_text: bool) -> FlyoutEntry {
    let kind = section.kind;
    let binding = binding.clone();
    let entry = FlyoutEntry::parent(section.header.clone(), section_icon(kind), move |cx| {
        let model = destinations_menu_model(&(binding.read)(cx));
        let Some(current) = model.sections.iter().find(|s| s.kind == kind) else { return Vec::new() };
        current.items.iter().map(|item| item_entry(&binding, kind, item)).collect()
    });
    if accent_text {
        entry.accent_text(section.accent.clone())
    } else {
        entry
    }
}

/// One destination: a radio item that writes its value back to the bound task settings. "File uploader"
/// carries the nested file destinations.
fn item_entry(binding: &DestinationBinding, kind: DestinationSectionKind, item: &DestinationMenuItem) -> FlyoutEntry {
    let value = item.value.clone();
    let write = binding.write.clone();
    let mut entry = FlyoutEntry::item(item.label.clone(), "", move |cx| {
        let value = value.clone();
        write(cx, Box::new(move |task| set_destination(kind, task, &value)))
    })
    .toggle(Toggle::Radio(item.selected))
    .bold_when_checked();
    if !item.children.is_empty() {
        let children = item.children.clone();
        let binding = binding.clone();
        entry = entry.with_children(move |_| children.iter().map(|child| file_item_entry(&binding, kind, child)).collect());
    }
    entry
}

/// One nested file destination under "File uploader": picking one also routes the category through it.
fn file_item_entry(binding: &DestinationBinding, kind: DestinationSectionKind, child: &DestinationMenuItem) -> FlyoutEntry {
    let value = child.value.clone();
    let write = binding.write.clone();
    FlyoutEntry::item(child.label.clone(), "", move |cx| {
        let value = value.clone();
        write(cx, Box::new(move |task| set_file_destination(kind, task, &value)))
    })
    .toggle(Toggle::Radio(child.selected))
    .bold_when_checked()
}

/// `BuildDestinationsMenu`'s submenu icons.
fn section_icon(kind: DestinationSectionKind) -> &'static str {
    match kind {
        DestinationSectionKind::Image => i::IMAGE,
        DestinationSectionKind::Text => i::FILE_TEXT,
        DestinationSectionKind::File => i::FILE_UPLOAD,
        DestinationSectionKind::UrlShortener => i::SHORT_LINK,
        DestinationSectionKind::UrlSharing => i::SHARE,
    }
}

/// Writes a picked destination back to the task settings (`UpdateUploaderMenuNames`' setters).
fn set_destination(kind: DestinationSectionKind, task: &mut TaskSettings, value: &str) {
    match kind {
        DestinationSectionKind::Image => task.image_destination = value.into(),
        DestinationSectionKind::Text => task.text_destination = value.into(),
        DestinationSectionKind::File => task.file_destination = value.into(),
        DestinationSectionKind::UrlShortener => task.url_shortener_destination = value.into(),
        DestinationSectionKind::UrlSharing => task.url_sharing_service_destination = value.into(),
    }
}

/// A nested file destination also selects "File uploader" as its category's destination.
fn set_file_destination(kind: DestinationSectionKind, task: &mut TaskSettings, value: &str) {
    match kind {
        DestinationSectionKind::Image => {
            task.image_destination = "FileUploader".into();
            task.image_file_destination = value.into();
        }
        DestinationSectionKind::Text => {
            task.text_destination = "FileUploader".into();
            task.text_file_destination = value.into();
        }
        // Only the image and text categories have a "File uploader" entry with nested children.
        _ => {}
    }
}

fn debug_menu(cx: &App) -> Vec<FlyoutEntry> {
    let uploads = !crate::upload::uploads_disabled(cx);
    let mut v = vec![
        FlyoutEntry::item(tr(m::MainMenuBuilder_ShowDebugLog), i::FILE_TEXT, crate::debug_log_window::show),
        FlyoutEntry::item(tr(m::MainMenuBuilder_DisplayDiagnostics), i::MONITOR, crate::display_diagnostics_window::show),
    ];
    if uploads {
        // `MainFormCommand.Test*`: the ShareX logo, a line of text and the website, with the default task.
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TestImageUpload), i::IMAGE_UPLOAD, |cx| test_image_upload(false, cx)));
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TestTextUpload), i::FILE_UPLOAD, |cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::upload_jobs::upload_text(tr(m::MainForm_tsmiTestTextUpload_Click_Text_upload_test).to_owned(), task, false, cx);
        }));
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TestFileUpload), i::UPLOAD, |cx| test_image_upload(true, cx)));
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TestUrlShortener), i::SHORT_LINK, |cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::upload_jobs::shorten_url(WEBSITE.to_owned(), task, cx);
        }));
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TestUrlSharing), i::SHARE, |cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::upload_jobs::share_url(WEBSITE.to_owned(), task, cx);
        }));
    }
    v
}

/// `Links.Website`.
const WEBSITE: &str = "https://getsharex.com";

/// `UploadManager.UploadImage(ShareXResources.Logo)`, or with `as_file` `UploadImage(Logo, ImageDestination.FileUploader,
/// DefaultTaskSettings.FileDestination)`: the logo uploaded and nothing else (`AfterCaptureJob = UploadImageToHost`).
fn test_image_upload(as_file: bool, cx: &mut App) {
    let Ok(logo) = image::load_from_memory_with_format(crate::about_window::LOGO_PNG, image::ImageFormat::Png) else { return };
    let mut task = AppState::get(cx).default_task_settings();
    task.use_default_after_capture_job = false;
    task.after_capture_job = AfterCaptureTasks::UploadImageToHost;
    if as_file {
        task.use_default_destinations = false;
        task.image_destination = "FileUploader".to_owned();
        task.image_file_destination = task.file_destination.clone();
    }
    crate::tasks::run_capture_task(logo.into_rgba8(), Default::default(), task, cx);
}

/// Whether the tray menu has Restart as administrator on `os` (`std::env::consts::OS`): Windows only, the one system
/// where ShareX restarts elevated (`runas`); elsewhere it would only restart (D159, #1501).
fn shows_restart_as_admin(os: &str) -> bool {
    os == "windows"
}

/// `BuildTrayMenu`.
pub fn tray_menu(cx: &App) -> Vec<FlyoutEntry> {
    let state = AppState::get(cx);
    let uploads = !crate::upload::uploads_disabled(cx);
    let uploader_settings = crate::upload::uploader_settings_enabled();
    let hotkeys_disabled = state.config.disable_hotkeys;
    let mut v = vec![FlyoutEntry::parent(tr(m::MainMenuBuilder_Capture), i::CAMERA, |cx| capture_menu(cx, false))];
    if uploads {
        v.push(FlyoutEntry::parent(tr(m::MainMenuBuilder_Upload), i::UPLOAD, upload_menu));
    }
    v.push(FlyoutEntry::parent(tr(m::MainMenuBuilder_Workflows), i::WORKFLOWS, |cx| workflows_menu(cx, true)));
    v.push(FlyoutEntry::grid_parent(tr(m::MainMenuBuilder_Tools), i::WRENCH, tools_source(false)));
    v.push(FlyoutEntry::Separator);
    v.push(FlyoutEntry::parent(tr(m::MainMenuBuilder_AfterCaptureTasks), i::AFTER_CAPTURE_TASKS, after_capture_menu));
    if uploads {
        v.push(FlyoutEntry::parent(tr(m::MainMenuBuilder_AfterUploadTasks), i::AFTER_UPLOAD_TASKS, after_upload_menu));
        v.push(FlyoutEntry::parent(tr(m::MainMenuBuilder_Destinations), i::DESTINATIONS, destinations_menu));
    }
    v.push(FlyoutEntry::Separator);
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_ApplicationSettings), i::SETTINGS, crate::app_settings::open));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_TaskSettings), i::SLIDERS, crate::task_settings::open_default));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_HotkeySettings), i::KEYBOARD, crate::hotkey_settings::open));
    v.push(FlyoutEntry::item(
        if hotkeys_disabled { tr(m::MainMenuBuilder_EnableHotkeys) } else { tr(m::MainMenuBuilder_DisableHotkeys) },
        if hotkeys_disabled { i::KEYBOARD } else { i::KEYBOARD_OFF },
        job(HotkeyType::DisableHotkeys),
    ));
    if uploader_settings {
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_DestinationSettings), i::DESTINATION_SETTINGS, crate::destination_settings::open));
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_CustomUploaderSettings), i::CUSTOM_UPLOADER_SETTINGS, crate::custom_uploader_settings::open));
    }
    v.push(FlyoutEntry::Separator);
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_ScreenshotsFolder), i::SCREENSHOTS_FOLDER, job(HotkeyType::OpenScreenshotsFolder)));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_History), i::HISTORY, job(HotkeyType::OpenHistory)));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_ImageHistory), i::IMAGE_HISTORY, job(HotkeyType::OpenImageHistory)));
    v.push(FlyoutEntry::Separator);
    if shows_restart_as_admin(std::env::consts::OS) {
        v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_RestartAsAdministrator), i::RESTART_AS_ADMIN, |cx| crate::unsaved::before_closing(cx, |cx| crate::restart(true, cx))));
    }
    v.extend(crate::recent_tasks::tray_entry(cx));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_ActionsToolbar), i::TOOLBAR, job(HotkeyType::ToggleActionsToolbar)));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_ShowShareX), i::WINDOW, job(HotkeyType::OpenMainWindow)));
    v.push(FlyoutEntry::item(tr(m::MainMenuBuilder_Exit), i::EXIT, job(HotkeyType::ExitShareX)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// While set, Tools > OCR records its hide flag here instead of starting Region Capture.
        static OCR_STARTS: std::cell::RefCell<Option<Vec<bool>>> = const { std::cell::RefCell::new(None) };
    }

    /// Records an OCR start from a menu; whether it was recorded (and so must not run).
    pub(super) fn record_ocr_start(hide: bool) -> bool {
        OCR_STARTS.with(|s| s.borrow_mut().as_mut().map(|v| v.push(hide)).is_some())
    }

    fn run_ocr_tool(source: &ToolGridSource, cx: &mut App) {
        let ocr = (source.categories)(cx)
            .into_iter()
            .flat_map(|c| c.entries)
            .find(|e| e.id == "MainMenuBuilder_OCR")
            .expect("the Tools grid has OCR");
        (ocr.action)(cx);
    }

    /// The tools are shown by name, without the "..." of a menu item that opens a window, which reads as a name cut off
    /// in the grid. The catalogs are read as files because the shown language is shared with the other tests.
    #[test]
    fn tool_names_have_no_ellipsis_in_any_language() {
        let state = test_state(false);
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
            cx.set_global(state);
            let tools: Vec<&str> = tool_categories(cx, false).into_iter().flat_map(|c| c.entries).map(|e| e.id).collect();
            assert!(!tools.is_empty());
            let catalogs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../sharex-l10n/locales/main");
            for code in sharex_l10n::LANGUAGES {
                let catalog = std::fs::read_to_string(catalogs.join(format!("{code}.yml"))).unwrap();
                for tool in &tools {
                    let name = catalog.lines().find_map(|l| l.trim().strip_prefix(tool)?.strip_prefix(": "));
                    let name = name.unwrap_or_else(|| panic!("{code} has no {tool}")).trim_matches('"');
                    assert!(!name.is_empty() && !name.ends_with(['.', '…', ' ']), "{code} {tool}: {name}");
                }
            }
        });
    }

    #[test]
    fn every_tool_and_sidebar_section_has_its_own_picture() {
        let state = test_state(false);
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
            cx.set_global(state);
            let vivid = |key| sharex_icons::svg_source(key, sharex_icons::IconPack::Vivid, false).is_some();
            let mut seen = std::collections::HashSet::new();
            for tool in tool_categories(cx, false).into_iter().flat_map(|c| c.entries) {
                assert!(tool.picture.starts_with("tools/") && vivid(tool.picture), "{}", tool.id);
                assert!(seen.insert(tool.picture), "{} shares its picture", tool.id);
            }
            for section in navigation(cx) {
                assert!(section.picture.starts_with("sidebar/") && vivid(section.picture), "{}", section.label);
                assert!(seen.insert(section.picture), "{} shares its picture", section.label);
            }
        });
    }

    #[test]
    fn ocr_hides_the_main_window_from_its_own_tools_grid_and_not_from_the_trays() {
        // `OCRImage(autoHideMainWindow: !_trayMenu)`.
        let state = test_state(false);
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
            cx.set_global(state);
            crate::theme::apply(cx);
            sharex_l10n::set_language("en");
            OCR_STARTS.with(|s| *s.borrow_mut() = Some(Vec::new()));

            let main_grid = navigation(cx)
                .into_iter()
                .find_map(|s| match s.action {
                    NavAction::Grid(source) => Some(source),
                    _ => None,
                })
                .expect("the navigation has the Tools grid");
            run_ocr_tool(&main_grid, cx);
            let tray_grid = tray_menu(cx)
                .into_iter()
                .find_map(|e| match e {
                    FlyoutEntry::Item(i) => match i.children {
                        Some(sharex_ui::flyout::SubmenuSource::Grid(source)) => Some(source),
                        _ => None,
                    },
                    _ => None,
                })
                .expect("the tray menu has the Tools grid");
            run_ocr_tool(&tray_grid, cx);

            let starts = OCR_STARTS.with(|s| s.borrow_mut().take());
            assert_eq!(starts, Some(vec![true, false]));
        });
    }

    #[test]
    fn destination_headers_keep_the_accent_in_the_tray_and_are_plain_on_the_task_page() {
        // The tray's Destinations menu draws each category's selected destination in the accent color; the
        // Task page's `Destinations...` menu shows the same headers as plain text.
        let state = test_state(false);
        let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
        sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
            cx.set_global(state);
            crate::theme::apply(cx);
            sharex_l10n::set_language("en");
            let binding = DestinationBinding::defaults();

            let categories = |items: Vec<FlyoutEntry>| -> Vec<sharex_ui::flyout::FlyoutItem> {
                items
                    .into_iter()
                    .filter_map(|e| match e {
                        FlyoutEntry::Item(i) if i.children.is_some() => Some(i),
                        _ => None,
                    })
                    .collect()
            };
            let tray = destination_entries(cx, &binding, true, true);
            let task = destination_entries(cx, &binding, false, false);
            // The settings row is the only entry with its icon and no children, so the icon identifies it.
            let is_settings_row = |e: &FlyoutEntry| {
                matches!(e, FlyoutEntry::Item(item) if item.children.is_none()
                    && matches!(&item.icon, sharex_ui::flyout::EntryIcon::Key(k) if *k == i::DESTINATION_SETTINGS))
            };
            let tray_has_settings = tray.iter().any(is_settings_row);
            let task_has_settings = task.iter().any(is_settings_row);
            let tray = categories(tray);
            let task = categories(task);

            assert!(!tray.is_empty(), "the tray's Destinations menu has category submenus");
            assert_eq!(tray.len(), task.len(), "both menus list the same categories");
            assert!(tray_has_settings, "the tray's menu keeps Destination settings...");
            assert!(!task_has_settings, "the Task page's menu has no Destination settings item");
            for (t, k) in tray.iter().zip(&task) {
                assert_eq!(t.label, k.label, "the header text is the same in both menus");
                let accent = t.accent_text.as_ref().map(|a| a.to_string()).unwrap_or_default();
                assert!(!accent.is_empty(), "tray header {:?} has accent text", t.label.to_string());
                assert!(k.accent_text.is_none(), "Task page header {:?} is plain text", k.label.to_string());
            }
        });
    }

    #[test]
    fn the_tray_lists_the_workflows_alone_and_the_main_menu_adds_hotkey_settings() {
        use sharex_core::settings::HotkeySettings;
        let workflow = |job| HotkeySettings { task_settings: TaskSettings { job, ..Default::default() }, ..Default::default() };
        let hotkeys = vec![workflow(HotkeyType::OpenHistory), workflow(HotkeyType::None), workflow(HotkeyType::OpenHistory)];
        let labels = |entries: Vec<FlyoutEntry>| -> Vec<String> {
            entries.into_iter().map(|e| match e { FlyoutEntry::Item(i) => i.label.to_string(), _ => "-".into() }).collect()
        };
        let tray = labels(workflow_entries(&hotkeys, false, true));
        assert_eq!(tray.len(), 2);
        assert!(!tray.contains(&"-".to_string()));
        let main = labels(workflow_entries(&hotkeys, false, false));
        assert_eq!(&main[..2], &tray[..]);
        assert_eq!(main[2], "-");
        assert_eq!(main[3], tr(m::MainMenuBuilder_AddWorkflowsFromHotkeySettings));
        // Without workflows the tray's menu is empty, the main window's has the item alone.
        assert!(workflow_entries(&[], false, true).is_empty());
        assert_eq!(labels(workflow_entries(&[], false, false)), vec![tr(m::MainMenuBuilder_AddWorkflowsFromHotkeySettings).to_string()]);
    }

    /// D164 (#1532): the Borderless window jobs and the Mouse highlighter are offered only where they can run.
    #[test]
    fn windows_only_tools_are_offered_only_where_they_run() {
        for job in [HotkeyType::BorderlessWindow, HotkeyType::ActiveWindowBorderless] {
            assert!(offered_with(job, true, false));
            assert!(!offered_with(job, false, true));
        }
        assert!(offered_with(HotkeyType::MouseHighlighter, false, true));
        assert!(!offered_with(HotkeyType::MouseHighlighter, true, false));
        assert!(offered_with(HotkeyType::ColorPicker, false, false));
    }

    /// The Pixel editor is not part of the Rust app: no platform offers its job.
    #[test]
    fn the_pixel_editor_is_never_offered() {
        for (borderless, highlighter) in [(false, false), (true, true)] {
            assert!(!offered_with(HotkeyType::PixelEditor, borderless, highlighter));
        }
    }

    /// Restart as administrator is a Windows item: ShareX can't restart elevated on macOS or Linux (D159, #1501).
    #[test]
    fn restart_as_administrator_is_shown_on_windows_only() {
        assert!(shows_restart_as_admin("windows"));
        assert!(!shows_restart_as_admin("macos"));
        assert!(!shows_restart_as_admin("linux"));
    }

    #[test]
    fn picks_write_to_the_task_settings_they_are_given() {
        let mut hotkey = TaskSettings::default();
        set_destination(DestinationSectionKind::Image, &mut hotkey, "Flickr");
        set_file_destination(DestinationSectionKind::Text, &mut hotkey, "FTP");
        assert_eq!(hotkey.image_destination, "Flickr");
        assert_eq!((hotkey.text_destination.as_str(), hotkey.text_file_destination.as_str()), ("FileUploader", "FTP"));
    }

    #[test]
    fn a_binding_writes_only_to_its_own_target() {
        use sharex_core::settings::HotkeySettings;
        let hk = HotkeySettings::default;
        let mut defaults = TaskSettings::default();
        let mut hotkeys = vec![hk(), hk(), hk()];
        let untouched = TaskSettings::default();

        let second = hotkeys[1].id().unwrap();
        with_target_settings(DestinationTarget::Hotkey(second), &mut defaults, &mut hotkeys, |t| {
            set_destination(DestinationSectionKind::Image, t, "Flickr")
        });
        assert_eq!(hotkeys[1].task_settings.image_destination, "Flickr");
        assert_eq!(hotkeys[0].task_settings.image_destination, untouched.image_destination);
        assert_eq!(hotkeys[2].task_settings.image_destination, untouched.image_destination);
        assert_eq!(defaults.image_destination, untouched.image_destination);

        with_target_settings(DestinationTarget::Defaults, &mut defaults, &mut hotkeys, |t| {
            set_destination(DestinationSectionKind::Text, t, "Gist")
        });
        assert_eq!(defaults.text_destination, "Gist");
        assert!(hotkeys.iter().all(|h| h.task_settings.text_destination == untouched.text_destination));

        // A hotkey that no longer exists is ignored, not redirected to the defaults.
        with_target_settings(DestinationTarget::Hotkey(hk().id().unwrap()), &mut defaults, &mut hotkeys, |t| {
            set_destination(DestinationSectionKind::File, t, "FTP")
        });
        assert_eq!(defaults.file_destination, untouched.file_destination);
    }

    fn test_state(disable_upload: bool) -> AppState {
        let dir = sharex_test_support::temp_path("disable-upload");
        let mut state = AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true });
        state.config.disable_upload = disable_upload;
        state
    }

    fn tray_labels(entries: Vec<FlyoutEntry>) -> Vec<String> {
        entries
            .into_iter()
            .filter_map(|e| match e {
                FlyoutEntry::Item(i) => Some(i.label.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn disable_upload_setting_keeps_uploader_settings_openable_while_system_policy_hides_and_blocks_them() {
        // 1. User setting `config.disable_upload = true` (`system_disabled = false`, #1536):
        //    Upload menus are hidden, Destination settings and Custom uploader settings stay in navigation and tray,
        //    both windows open, navigation keeps its four group separators, and `is_upload_allowed` refuses.
        crate::upload::with_disable_upload_policy_for_test(false, || {
            let mut state = test_state(true);
            state.uploaders.custom_uploaders_list.push(sharex_uploaders::CustomUploaderItem {
                name: "Sample".into(),
                destination_type: sharex_uploaders::custom::CustomUploaderDestinationType::ImageUploader,
                request_url: "https://example.invalid/upload".into(),
                ..Default::default()
            });
            let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
            sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
                cx.set_global(state);
                crate::theme::apply(cx);
                sharex_l10n::set_language("en");

                let nav = navigation(cx);
                let nav_labels: Vec<&str> = nav.iter().map(|s| s.label).collect();
                assert!(!nav_labels.contains(&tr(m::MainMenuBuilder_Upload)));
                assert!(!nav_labels.contains(&tr(m::MainMenuBuilder_AfterUploadTasks)));
                assert!(!nav_labels.contains(&tr(m::MainMenuBuilder_Destinations)));
                assert!(nav_labels.contains(&tr(m::MainMenuBuilder_DestinationSettings)));
                assert!(nav_labels.contains(&tr(m::MainMenuBuilder_CustomUploaderSettings)));

                let sep_before: Vec<&str> = nav.iter().filter(|s| nav_separator_before(s)).map(|s| s.label).collect();
                assert_eq!(
                    sep_before,
                    vec![
                        tr(m::MainMenuBuilder_AfterCaptureTasks),
                        tr(m::MainMenuBuilder_ApplicationSettings),
                        tr(m::MainMenuBuilder_ScreenshotsFolder),
                        tr(m::MainMenuBuilder_Debug),
                    ]
                );

                let tray = tray_labels(tray_menu(cx));
                assert!(!tray.iter().any(|l| l == tr(m::MainMenuBuilder_Upload)));
                assert!(!tray.iter().any(|l| l == tr(m::MainMenuBuilder_AfterUploadTasks)));
                assert!(!tray.iter().any(|l| l == tr(m::MainMenuBuilder_Destinations)));
                assert!(tray.iter().any(|l| l == tr(m::MainMenuBuilder_DestinationSettings)));
                assert!(tray.iter().any(|l| l == tr(m::MainMenuBuilder_CustomUploaderSettings)));

                crate::destination_settings::open(cx);
                crate::custom_uploader_settings::open(cx);
                assert!(!crate::upload::is_upload_allowed(cx));
            });

            let titles = opened_titles.borrow();
            assert_eq!(
                titles.as_slice(),
                &[
                    "ShareX - Destination settings",
                    "ShareX - Custom uploader settings",
                    "ShareX",
                ]
            );
        });

        // 2. System policy `SystemOptions.DisableUpload = true` (`config.disable_upload = false`):
        //    Both settings items are hidden from navigation and tray, and `open` opens neither window.
        crate::upload::with_disable_upload_policy_for_test(true, || {
            let state = test_state(false);
            let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
            gpui::Application::with_platform(platform).run(move |cx| {
                cx.set_global(state);
                crate::theme::apply(cx);
                sharex_l10n::set_language("en");

                let nav_labels: Vec<&str> = navigation(cx).iter().map(|s| s.label).collect();
                assert!(!nav_labels.contains(&tr(m::MainMenuBuilder_DestinationSettings)));
                assert!(!nav_labels.contains(&tr(m::MainMenuBuilder_CustomUploaderSettings)));

                let tray = tray_labels(tray_menu(cx));
                assert!(!tray.iter().any(|l| l == tr(m::MainMenuBuilder_DestinationSettings)));
                assert!(!tray.iter().any(|l| l == tr(m::MainMenuBuilder_CustomUploaderSettings)));

                crate::destination_settings::open(cx);
                crate::custom_uploader_settings::open(cx);
            });

            assert!(opened_titles.borrow().is_empty());
        });
    }
}
