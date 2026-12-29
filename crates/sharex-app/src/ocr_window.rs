//! OCR (`ShareX.Tools/Tools/OCR/OCRWindow.axaml`, `OCRViewModel`, `Controls/OCRPreview`, `TaskHelpers.OCRImage`): the
//! image on a canvas with a box over every piece of text read from it, and the text beside it to edit, copy or open in a
//! web service. Recognition is `sharex_ocr`, off the UI thread; the options are the task's capture settings
//! (`CaptureSettingsReference.OCROptions`), saved as they change.

mod languages;
mod preview;

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::section_heading;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui::component::progress::Progress;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, Corners, CursorStyle, Entity,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Render, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use image::RgbaImage;
use sharex_core::settings::task::{OcrOptions, OcrServiceLink};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_ocr::{OcrResult, OcrTextRegion};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::ocr::{self as ocr, LINE_ENDING};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_icon, button_text, ButtonContent};
use sharex_ui::{dialog, fields, form, hsla, icon, Theme};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use sharex_ui::text_undo::SetText as _;

const DEFAULT_SIZE: (f32, f32) = (1100.0, 680.0);
const MIN_SIZE: (f32, f32) = (820.0, 520.0);
/// The result panel's column: 420 wide unless saved, at least 300 (`MinWidth="300"`).
const DEFAULT_RESULT_WIDTH: f32 = 420.0;
const MIN_RESULT_WIDTH: f32 = 300.0;
/// The images bigger than this many pixels are not enlarged with sharp pixels (see [`OcrWindow::sharp_image`]).
const MAX_SHARP_PIXELS: u64 = 24_000_000;

/// The boxes and the scan line: `Colors.DodgerBlue` (see [`OcrWindow::preview`]).
const HIGHLIGHT: Rgba8 = Rgba8::rgb(0x1E90FF);

/// `OCR.Brush.Canvas`.
fn canvas_color(p: &Palette) -> Rgba8 {
    if p.is_dark() { Rgba8::rgb(0x1C1C1C) } else { Rgba8::rgb(0xE9E9EC) }
}

/// What to do with the text when the window closes (`ShowOCRWindowAsync`'s result).
pub type OnClosed = Box<dyn FnOnce(String, &mut App)>;

/// `TaskHelpers.OCRImage()`: Region Capture with the task's settings, then OCR on the selection.
pub fn ocr_region(task: TaskSettings, cx: &mut App) {
    ocr_region_in(task, false, cx);
}

/// `OCRImage(autoHideMainWindow: !_trayMenu)` from Tools > OCR: with `hide` (the main window's menu) the main window is
/// hidden, given 250 ms to leave the screen, and shown and activated again once the region is picked or cancelled,
/// before the OCR window opens. The tray's menu leaves it as it is.
pub fn ocr_region_from_menu(task: TaskSettings, hide: bool, cx: &mut App) {
    if !hide {
        return ocr_region(task, cx);
    }
    cx.spawn(async move |cx| {
        // Hidden from the task, not the click: the main window cannot be updated inside its own menu's click.
        let hidden = crate::main_window::hide_for_capture_after_frame(cx).await;
        if hidden {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
        }
        cx.update(|cx| ocr_region_in(task, hidden, cx));
    })
    .detach();
}

fn ocr_region_in(task: TaskSettings, restore_main_window: bool, cx: &mut App) {
    let capture_task = task.clone();
    crate::jobs::capture_region_image(
        &capture_task,
        Box::new(move |image, cx| {
            // `finally { MainWindowIntegration.Activate(); }`: picked, cancelled or failed.
            if restore_main_window {
                crate::main_window::restore_after_capture(true, cx);
            }
            if let Some(image) = image {
                ocr_image(image, None, task, None, cx);
            }
        }),
        cx,
    );
}

/// `TaskHelpers.OCRImage(filePath)`: an image file that exists, whose text is saved beside it when the window closes
/// with some.
pub fn ocr_file(path: PathBuf, task: TaskSettings, cx: &mut App) {
    if !path.is_file() {
        return;
    }
    let work = sharex_ui::large_stack::spawn_fallible("ocr-load-image", {
        let path = path.clone();
        move || sharex_imaging::load_image(&path)
    });
    cx.spawn(async move |cx| {
        match work.await {
            Ok(image) => cx.update(|cx| ocr_image(image, Some(path), task, None, cx)),
            Err(e) => {
                log::error!("OCR: loading {} failed: {e:#}", path.display());
                let text = tr(sharex_l10n::image_editor::EditorView_FailedToLoadImageFileFormat).replace("{0}", &format!("{e:#}"));
                cx.update(|cx| crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx));
            }
        }
    })
    .detach();
}

/// `TaskHelpers.OCRImage(bmp, filePath, taskSettings)`: the OCR window, or with `Silent` the text straight to the
/// clipboard. `on_closed` runs when it is done (the window closed, or the silent text copied), as the task awaits it.
pub fn ocr_image(image: impl Into<Arc<RgbaImage>>, file_path: Option<PathBuf>, task: TaskSettings, on_closed: Option<OnClosed>, cx: &mut App) {
    let image = image.into();
    let options = stored_options(&task, cx);
    if options.silent {
        return ocr_silently(image, file_path, task, options, on_closed, cx);
    }
    // Links that are all default ones follow the language (`IsDefaultSettings`).
    update_options(&task, cx, OcrOptions::refresh_default_service_links);
    show(image, file_path, task, on_closed, cx);
}

/// `AsyncOCRImage`: the text in the clipboard (or an empty clipboard), saved beside the file, then the sound.
fn ocr_silently(image: Arc<RgbaImage>, file_path: Option<PathBuf>, task: TaskSettings, options: OcrOptions, on_closed: Option<OnClosed>, cx: &mut App) {
    // Downloaded script models are used when they are there; nothing is asked or downloaded here.
    let downloaded_models = AppState::get(cx).paths.models_folder();
    let work = sharex_ui::large_stack::spawn_fallible("ocr-recognize", move || sharex_ocr::recognize(&image, &downloaded_models));
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let text = match result {
                Ok(r) => r.text(options.single_line, options.separate_paragraphs, LINE_ENDING),
                Err(e) => {
                    log::error!("OCR failed: {e:#}");
                    // `e.ShowError(false)`.
                    crate::message_box::show_over_active(crate::message_box::MessageBox::error(e.to_string()), |_, _, _| {}, cx);
                    if let Some(done) = on_closed {
                        done(String::new(), cx);
                    }
                    return;
                }
            };
            let mut saved = true;
            if text.is_empty() {
                let _ = sharex_core::clipboard::clear();
            } else {
                if let Err(e) = sharex_core::clipboard::copy_text(&text) {
                    log::error!("copying the OCR text failed: {e:#}");
                }
                if let Some(path) = &file_path {
                    saved = save_text_beside(path, &text, cx);
                }
            }
            if saved {
                crate::sound::play_general(sharex_core::NotificationSound::ActionCompleted, &task.general());
            }
            if let Some(done) = on_closed {
                done(text, cx);
            }
        });
    })
    .detach();
}

/// Saves the text beside the image, or shows the error box (`e.ShowError(false)`) and gives false.
fn save_text_beside(image_path: &std::path::Path, text: &str, cx: &mut App) -> bool {
    let path = ocr::text_file_path(image_path);
    let saved = ocr::save_text(&path, text);
    if let Err(e) = &saved {
        log::error!("saving the OCR text to {} failed: {e:#}", path.display());
        crate::message_box::show_over_active(crate::message_box::MessageBox::error(format!("{}\n\n{e:#}", path.display())), |_, _, _| {}, cx);
    }
    saved.is_ok()
}

/// `CaptureSettingsReference.OCROptions` as they are now where the task keeps them: the hotkey's own capture settings or
/// the default task settings. C# shares one object, so each window reads them here instead of keeping a copy.
pub(crate) fn stored_options(task: &TaskSettings, cx: &App) -> OcrOptions {
    AppState::get(cx).capture_owner(task).capture().ocr_options
}

/// Changes the options where the task keeps them (see [`stored_options`]).
pub(crate) fn update_options(task: &TaskSettings, cx: &mut App, change: impl FnOnce(&mut OcrOptions)) {
    let settings = AppState::get_mut(cx).capture_owner_mut(task);
    change(&mut settings.capture_settings.get_or_insert_with(Default::default).ocr_options);
}

/// Opens the window (`ToolsIntegration.ShowOCRWindowAsync`), where it was last, at its last size.
fn show(image: Arc<RgbaImage>, file_path: Option<PathBuf>, task: TaskSettings, on_closed: Option<OnClosed>, cx: &mut App) {
    let options = stored_options(&task, cx);
    let ws = &options.window_state;
    let mut window_size = size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1));
    if ws.size.width > 0 && ws.size.height > 0 {
        window_size = size(px((ws.size.width as f32).max(MIN_SIZE.0)), px((ws.size.height as f32).max(MIN_SIZE.1)));
    }
    let centered = sharex_ui::window_place::centered(None, window_size, cx);
    // Only a position still on a connected screen (`WindowStartupLocation.Manual`, put there before the map on X11).
    let bounds = sharex_ui::window_place::at_saved_location((ws.location.x, ws.location.y), centered.size, cx).unwrap_or(centered);
    let opens_maximized = ws.is_maximized;
    let window_bounds = if opens_maximized { sharex_ui::window_place::maximized(bounds) } else { gpui::WindowBounds::Windowed(bounds) };
    let title = SharedString::from(tr(t::OCRWindow_ShareX_Optical_character_recognition));
    let window_options = gpui::WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let on_closed = Rc::new(Cell::new(on_closed));
    let failed = on_closed.clone();
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        let view = cx.new(|cx| OcrWindow::new(image, file_path, task, options, on_closed.take(), window, cx));
        // `SaveNormalWindowBounds` on `Resized` and `PositionChanged`, where only sampling gives the normal placement
        // and the maximized state (X11), each on the next frame: a maximize can move the window before its state says
        // so. A window opening maximized isn't sampled as it opens: the window manager may have maximized it first.
        view.update(cx, |v, cx| {
            v.placement = sharex_ui::window_place::TrackedPlacement::opening(opens_maximized);
            v.x11_sampled = sharex_ui::native::wm_places_windows(window);
            if v.x11_sampled {
                if !opens_maximized {
                    v.placement.sample(window);
                }
                cx.observe_window_bounds(window, |_, window, cx| {
                    cx.on_next_frame(window, |v: &mut OcrWindow, window, _| {
                        v.placement.sample(window);
                    })
                })
                .detach();
            }
        });
        // `Closing`: a last sample, for a move or maximize the next frame hasn't sampled yet (X11). The window's own
        // close paths sample before `remove_window` too.
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            v.update(cx, |v, _| {
                v.placement.sample(window);
            });
            true
        });
        // `OnOpened`: recognition starts once the window is up.
        view.update(cx, |v, cx| v.recognize(window, cx));
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| {
        if let Err(e) = opened {
            log::error!("opening the OCR window failed: {e:#}");
            if let Some(done) = failed.take() {
                done(String::new(), cx);
            }
        }
    });
}

/// Keeps the place and size of the OCR windows that are open, for ShareX's exit: they close after the settings are saved.
pub fn save_open_windows(cx: &mut App) {
    for window in cx.windows() {
        if let Some(ocr) = window.downcast::<OcrWindow>() {
            let _ = ocr.update(cx, |v, window, cx| {
                v.placement.sample(window);
                v.last_bounds = Some(sharex_ui::window_place::saved_window_bounds(window));
                v.save_window_state(cx);
            });
        }
    }
}

/// The preview's pointer state between events.
#[derive(Default)]
struct Pointer {
    /// A left press that may still be a click on a region, and that region.
    press: Option<(f32, f32)>,
    press_region: Option<usize>,
    /// A drag of the zoomed image: where it started and the pan then.
    drag: Option<((f32, f32), (f32, f32))>,
    /// The region under the pointer, the one just clicked (shown copied), and where their tooltip opened.
    hovered: Option<usize>,
    copied: Option<usize>,
    tooltip_at: Option<(f32, f32)>,
}

pub struct OcrWindow {
    task: TaskSettings,
    file_path: Option<PathBuf>,
    image: Arc<RgbaImage>,
    render: Arc<RenderImage>,
    /// The image enlarged by a whole factor with nearest neighbour, for previews over 100%, and the factor.
    sharp: Option<(u32, Arc<RenderImage>)>,
    sharp_pending: Option<u32>,
    result: Option<OcrResult>,
    regions: Rc<Vec<OcrTextRegion>>,
    no_text_found: bool,
    busy: bool,
    busy_since: Instant,
    error: String,
    version: u64,
    /// Counts the images asked for, so a file that loads after a later image was picked is dropped.
    source_version: u64,
    text: Entity<TextareaState>,
    single_line: bool,
    separate_paragraphs: bool,
    auto_copy: bool,
    close_after_opening: bool,
    services: Vec<OcrServiceLink>,
    selected_service: Option<usize>,
    editing_service: Option<usize>,
    editing_services: bool,
    service_name: Entity<InputState>,
    service_url: Entity<InputState>,
    combo_open: bool,
    edit_combo_open: bool,
    view: preview::View,
    pointer: Pointer,
    preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    content_width: Rc<Cell<f32>>,
    result_width: f32,
    /// The result sheet's height inside its border, for where Avalonia rounds its bottom row's margin (#1087).
    sheet_height: sharex_ui::layout_round::Measured,
    /// A drag of the splitter: the pointer's x and the result width when it started.
    split_drag: Option<(f32, f32)>,
    last_bounds: Option<gpui::WindowBounds>,
    /// The window's normal placement and maximized state as last sampled, where they are sampled (X11, `x11_sampled`).
    placement: sharex_ui::window_place::TrackedPlacement,
    x11_sampled: bool,
    on_closed: Option<OnClosed>,
    focus: FocusHandle,
    languages: languages::Languages,
    /// Keeps the OCR models loaded while the window is open, for reading the image again when an option changes; they
    /// are freed when it closes.
    _engine: sharex_ocr::EngineHold,
    _subs: Vec<Subscription>,
}

impl OcrWindow {
    fn new(image: Arc<RgbaImage>, file_path: Option<PathBuf>, task: TaskSettings, options: OcrOptions, on_closed: Option<OnClosed>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx)));
        let service_name = cx.new(|cx| InputState::new(window, cx));
        let service_url = cx.new(|cx| InputState::new(window, cx));
        let mut subs = vec![
            // `OnResultTextChanged`: an edit clears the error. Text the window sets itself sends no `Change`.
            cx.subscribe(&text, |this: &mut Self, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.error.clear();
                    cx.notify();
                }
            }),
            cx.subscribe(&service_name, |this: &mut Self, state, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change)
                    && let Some(link) = this.editing_service.and_then(|i| this.services.get_mut(i))
                {
                    link.name = state.read(cx).value().to_string();
                    this.save_options(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&service_url, |this: &mut Self, state, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change)
                    && let Some(link) = this.editing_service.and_then(|i| this.services.get_mut(i))
                {
                    link.url = state.read(cx).value().to_string();
                    this.save_options(cx);
                    cx.notify();
                }
            }),
        ];
        let (languages, downloads) = languages::Languages::new(window, cx);
        subs.push(downloads);
        // The window keeps its place and size for next time, and hands back its text (`Closed`).
        cx.on_release(|this: &mut Self, cx| this.closed(cx)).detach();
        let services = options.service_links.clone();
        let selected_service = (!services.is_empty()).then(|| (options.selected_service_link.max(0) as usize).min(services.len() - 1));
        let render = crate::image_preview::preview_texture(&image);
        Self {
            task,
            file_path,
            image,
            render,
            sharp: None,
            sharp_pending: None,
            result: None,
            regions: Rc::new(Vec::new()),
            no_text_found: false,
            busy: false,
            busy_since: Instant::now(),
            error: String::new(),
            version: 0,
            source_version: 0,
            text,
            single_line: options.single_line,
            separate_paragraphs: options.separate_paragraphs,
            auto_copy: options.auto_copy,
            close_after_opening: options.close_window_after_opening_service_link,
            services,
            selected_service,
            editing_service: None,
            editing_services: false,
            service_name,
            service_url,
            combo_open: false,
            edit_combo_open: false,
            view: preview::View::default(),
            pointer: Pointer::default(),
            preview_bounds: Rc::new(Cell::new(Bounds::default())),
            content_width: Rc::new(Cell::new(0.0)),
            sheet_height: Default::default(),
            result_width: if options.result_panel_width > 0.0 { (options.result_panel_width as f32).max(MIN_RESULT_WIDTH) } else { DEFAULT_RESULT_WIDTH },
            split_drag: None,
            last_bounds: None,
            placement: Default::default(),
            x11_sampled: false,
            on_closed,
            focus: sharex_ui::focus::initial_focus(window, cx),
            languages,
            _engine: sharex_ocr::EngineHold::new(),
            _subs: subs,
        }
    }

    /// `ResultText`, with the platform's line endings (`Environment.NewLine`) as the C# text box has them.
    fn result_text(&self, cx: &App) -> String {
        let text = self.text.read(cx).value().replace("\r\n", "\n");
        if LINE_ENDING == "\n" { text } else { text.replace('\n', LINE_ENDING) }
    }

    /// Whether the text is no longer what was read, so reading again would lose what the user typed.
    fn text_edited(&self, cx: &App) -> bool {
        let text = self.text.read(cx).value().replace("\r\n", "\n");
        match &self.result {
            Some(result) => text != self.format(result),
            None => !self.busy && !text.is_empty(),
        }
    }

    /// `CanUseResult`.
    fn can_use_result(&self, cx: &App) -> bool {
        !self.busy && !self.text.read(cx).value().trim().is_empty()
    }

    /// `GetResultText`: the lines joined as the options say.
    fn format(&self, result: &OcrResult) -> String {
        result.text(self.single_line, self.separate_paragraphs, "\n")
    }

    /// `RecognizeAsync`: the latest recognition wins.
    fn recognize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recognize_in(None, window, cx);
    }

    /// [`recognize`](Self::recognize), with the model to trust when the user says which language the image is in.
    fn recognize_in(&mut self, trusted: Option<&'static sharex_ocr::DownloadableModel>, window: &mut Window, cx: &mut Context<Self>) {
        self.languages.trusted = trusted;
        self.version += 1;
        let version = self.version;
        self.busy = true;
        self.busy_since = Instant::now();
        self.error.clear();
        self.text.set_text("", window, cx);
        self.result = None;
        self.regions = Rc::new(Vec::new());
        self.no_text_found = false;
        self.pointer = Pointer::default();
        let image = self.image.clone();
        let downloaded_models = AppState::get(cx).paths.models_folder();
        let work = sharex_ui::large_stack::spawn_fallible("ocr-recognize", move || match trusted {
            Some(model) => sharex_ocr::recognize_trusting(&image, &downloaded_models, model),
            None => sharex_ocr::recognize(&image, &downloaded_models),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.version != version {
                    return;
                }
                this.busy = false;
                match result {
                    Ok(result) => {
                        let text = this.format(&result);
                        this.no_text_found = result.regions.is_empty();
                        this.regions = Rc::new(result.regions.clone());
                        this.result = Some(result);
                        this.text.set_text(text, window, cx);
                        // Only when there is text (`AutoCopy && !string.IsNullOrWhiteSpace(ResultText)`).
                        if this.auto_copy && !this.text.read(cx).value().trim().is_empty() {
                            this.copy_text(this.result_text(cx));
                        }
                    }
                    Err(e) => {
                        log::warn!("OCR failed: {e:#}");
                        this.error = e.to_string();
                    }
                }
                this.languages.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `ReformatResult`: the lines are kept, so changing how they are joined only reformats them.
    fn reformat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy
            && let Some(result) = &self.result
        {
            let text = self.format(result);
            self.text.set_text(text, window, cx);
        }
        self.save_options(cx);
        cx.notify();
    }

    /// `SaveOptions`.
    fn save_options(&self, cx: &mut App) {
        let (single_line, separate, auto_copy, close) = (self.single_line, self.separate_paragraphs, self.auto_copy, self.close_after_opening);
        let services = self.services.clone();
        let selected = self.selected_service.unwrap_or(0) as i32;
        update_options(&self.task, cx, |o| {
            o.single_line = single_line;
            o.separate_paragraphs = separate;
            o.auto_copy = auto_copy;
            o.close_window_after_opening_service_link = close;
            o.selected_service_link = selected;
            o.service_links = services;
        });
    }

    /// `SaveWindowState`: the window's place, size and panel width for next time.
    fn save_window_state(&self, cx: &mut App) {
        let result_width = self.result_width;
        let bounds = self.last_bounds;
        let x11 = self.x11_sampled.then(|| self.placement.to_save());
        update_options(&self.task, cx, |o| {
            if let Some((normal, maximized)) = x11 {
                // X11: the frame's position and the last normal placement seen, as GPUI has no restore rectangle there.
                if let Some(((x, y), (width, height))) = normal {
                    o.window_state.location = sharex_core::drawing::DPoint { x, y };
                    o.window_state.size = sharex_core::drawing::DSize { width, height };
                }
                o.window_state.is_maximized = maximized;
            } else if let Some(bounds) = bounds {
                let (b, maximized) = match bounds {
                    gpui::WindowBounds::Windowed(b) => (b, false),
                    gpui::WindowBounds::Maximized(b) | gpui::WindowBounds::Fullscreen(b) => (b, true),
                };
                o.window_state.is_maximized = maximized;
                o.window_state.location = sharex_core::drawing::DPoint { x: f32::from(b.origin.x).round() as i32, y: f32::from(b.origin.y).round() as i32 };
                o.window_state.size = sharex_core::drawing::DSize { width: f32::from(b.size.width).round() as i32, height: f32::from(b.size.height).round() as i32 };
            }
            o.result_panel_width = result_width.round() as f64;
        });
    }

    /// `SaveWindowState` and the window's result, as it closes.
    fn closed(&mut self, cx: &mut App) {
        self.version += 1;
        self.save_window_state(cx);
        // `Result`: the text trimmed; saved beside an image file (`OCRImage(bmp, filePath)`).
        let result = self.result_text(cx).trim().to_string();
        if !result.is_empty()
            && let Some(path) = &self.file_path
        {
            save_text_beside(path, &result, cx);
        }
        if let Some(done) = self.on_closed.take() {
            done(result, cx);
        }
    }

    /// `CopyTextAsync`: a clipboard held by another application must not stop the window.
    fn copy_text(&self, text: String) {
        if let Err(e) = sharex_core::clipboard::copy_text(&text) {
            log::warn!("copying the OCR text failed: {e:#}");
        }
    }

    /// `SelectRegionAsync`: the window hides for the capture (`Task.Delay(250)`), then comes back.
    fn select_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        crate::platform::set_window_visible(window, false, cx);
        let handle = window.window_handle();
        let task = self.task.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                crate::jobs::capture_region_image(
                    &task,
                    Box::new(move |image, cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            crate::platform::set_window_visible(window, true, cx);
                            window.activate_window();
                            if let Some(image) = image {
                                let _ = this.update(cx, |this, cx| this.replace_source(image, window, cx));
                            }
                        });
                    }),
                    cx,
                );
            });
        })
        .detach();
    }

    /// `SelectImageAsync`.
    fn select_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(t::OCRWindow_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = receiver.await else { return };
            let Ok(version) = this.update(cx, |this, _| {
                this.source_version += 1;
                this.source_version
            }) else {
                return;
            };
            let work = sharex_ui::large_stack::spawn_fallible("ocr-load-image", move || sharex_imaging::load_image(&path));
            match work.await {
                Ok(image) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.source_version == version {
                            this.replace_source(image, window, cx);
                        }
                    });
                }
                Err(e) => {
                    log::warn!("OCR: loading the image failed: {e:#}");
                    let text = tr(sharex_l10n::image_editor::EditorView_FailedToLoadImageFileFormat).replace("{0}", &e.to_string());
                    let _ = cx.update(|_, cx| crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx));
                }
            }
        })
        .detach();
    }

    /// `ReplaceSourceAsync`: a new image, read at once.
    fn replace_source(&mut self, image: RgbaImage, window: &mut Window, cx: &mut Context<Self>) {
        if image.width() == 0 || image.height() == 0 {
            return;
        }
        let old = std::mem::replace(&mut self.render, crate::image_preview::preview_texture(&image));
        for texture in std::iter::once(old).chain(self.sharp.take().map(|(_, sharp)| sharp)) {
            let _ = window.drop_image(texture);
        }
        self.source_version += 1;
        self.image = Arc::new(image);
        self.sharp_pending = None;
        self.view = preview::View::default();
        self.languages.image_replaced();
        self.recognize(window, cx);
    }

    /// `OpenService`.
    fn open_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_use_result(cx) {
            return;
        }
        let Some(link) = self.selected_service.and_then(|i| self.services.get(i)) else { return };
        if let Some(url) = ocr::generate_link(&link.url, self.result_text(cx).trim()) {
            sharex_core::shell::open_url(&url);
            if self.close_after_opening {
                self.placement.sample(window);
                window.remove_window();
            }
        }
    }

    fn set_editing_service(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_service = index;
        let (name, url) = index.and_then(|i| self.services.get(i)).map(|l| (l.name.clone(), l.url.clone())).unwrap_or_default();
        self.service_name.set_text(name, window, cx);
        self.service_url.set_text(url, window, cx);
    }

    /// `EditServices`.
    fn edit_services(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.selected_service.or((!self.services.is_empty()).then_some(0));
        self.set_editing_service(index, window, cx);
        self.editing_services = true;
        self.combo_open = false;
        cx.notify();
    }

    /// `CloseServiceEditor`.
    fn close_service_editor(&mut self, cx: &mut Context<Self>) {
        self.editing_services = false;
        self.edit_combo_open = false;
        self.editing_service = None;
        self.save_options(cx);
        cx.notify();
    }

    /// `NewService`.
    fn new_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.services.push(OcrServiceLink::new(tr(t::OCRViewModel_New_service_name), "https://example.com/search?q={0}"));
        let index = self.services.len() - 1;
        self.set_editing_service(Some(index), window, cx);
        self.selected_service = Some(index);
        self.save_options(cx);
        cx.notify();
    }

    /// `RemoveService`: the one before it is selected next.
    fn remove_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.editing_service.filter(|&i| i < self.services.len()) else { return };
        self.services.remove(index);
        let next = (!self.services.is_empty()).then(|| index.saturating_sub(1).min(self.services.len() - 1));
        self.set_editing_service(next, window, cx);
        self.selected_service = next;
        self.save_options(cx);
        cx.notify();
    }

    /// `ResetServices`.
    fn reset_services(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.services = OcrOptions::default_service_links();
        let first = (!self.services.is_empty()).then_some(0);
        self.set_editing_service(first, window, cx);
        self.selected_service = first;
        self.save_options(cx);
        cx.notify();
    }

    /// `OnKeyDown`: Escape backs out of the service editor before it closes the window. An open list takes it first.
    fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.combo_open || self.edit_combo_open || self.languages.open {
            self.languages.open = false;
            self.combo_open = false;
            self.edit_combo_open = false;
            cx.notify();
        } else if self.editing_services {
            self.close_service_editor(cx);
        } else {
            self.placement.sample(window);
            window.remove_window();
        }
    }
}

/// The preview's pointer handling (`OCRPreview`'s `OnPointer*`).
impl OcrWindow {
    fn image_size(&self) -> (f32, f32) {
        (self.image.width() as f32, self.image.height() as f32)
    }

    fn local(&self, position: gpui::Point<Pixels>) -> ((f32, f32), (f32, f32)) {
        let b = self.preview_bounds.get();
        ((f32::from(position.x - b.origin.x), f32::from(position.y - b.origin.y)), (f32::from(b.size.width), f32::from(b.size.height)))
    }

    fn hit(&self, point: (f32, f32), bounds: (f32, f32)) -> Option<usize> {
        let layout = self.view.layout(self.image_size(), bounds)?;
        preview::hit_test(&self.regions, &layout, point)
    }

    /// `SetHoveredRegion`: a new region shows its tooltip where the pointer is.
    fn set_hovered(&mut self, region: Option<usize>, point: (f32, f32)) {
        if region == self.pointer.hovered {
            return;
        }
        self.pointer.hovered = region;
        self.pointer.copied = None;
        self.pointer.tooltip_at = region.map(|_| point);
    }

    fn on_wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let notches = crate::image_viewer::model::wheel_notches(e.delta, crate::sys::wheel_lines_per_notch(), f32::from(window.line_height()));
        if notches == 0.0 {
            return;
        }
        let (point, bounds) = self.local(e.position);
        if self.view.zoom_at(self.image_size(), bounds, point, preview::WHEEL_ZOOM_FACTOR.powf(notches)) {
            let hit = self.hit(point, bounds);
            self.set_hovered(hit, point);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn on_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let (point, bounds) = self.local(e.position);
        self.pointer.press = None;
        if e.button == MouseButton::Left && e.click_count == 2 {
            // Double-click fits the image again.
            self.view = preview::View::default();
            self.pointer.drag = None;
            cx.notify();
            return;
        }
        if e.button == MouseButton::Left {
            self.pointer.press = Some(point);
            self.pointer.press_region = self.hit(point, bounds);
        }
        if self.view.zoom > 1.0
            && let Some(layout) = self.view.layout(self.image_size(), bounds)
        {
            self.pointer.drag = Some((point, layout.pan));
            cx.notify();
        }
    }

    fn on_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (point, bounds) = self.local(e.position);
        // A button released where the window did not see it (outside it, or over a dialog) ends the drag, as losing the
        // pointer capture does in C#.
        if e.pressed_button.is_none() && (self.pointer.drag.is_some() || self.pointer.press.is_some()) {
            self.pointer.drag = None;
            self.pointer.press = None;
            self.pointer.press_region = None;
        }
        if let Some(press) = self.pointer.press
            && !preview::is_click_distance(press, point)
        {
            self.pointer.press = None;
        }
        if let Some((start, start_pan)) = self.pointer.drag {
            if self.pointer.press.is_none() {
                self.set_hovered(None, point);
            }
            self.view.drag(self.image_size(), bounds, start_pan, (point.0 - start.0, point.1 - start.1));
            cx.notify();
            return;
        }
        let hit = self.hit(point, bounds);
        if hit != self.pointer.hovered {
            self.set_hovered(hit, point);
            cx.notify();
        }
    }

    fn on_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let (point, bounds) = self.local(e.position);
        self.pointer.drag = None;
        if e.button == MouseButton::Left
            && let (Some(press), Some(region)) = (self.pointer.press, self.pointer.press_region)
            && preview::is_click_distance(press, point)
            && self.hit(point, bounds) == Some(region)
        {
            // `RegionClicked`: the region's text is copied, and it flashes with "Copied to clipboard" (`ShowCopied`).
            self.set_hovered(Some(region), point);
            self.pointer.copied = Some(region);
            self.pointer.tooltip_at = Some(point);
            if let Some(r) = self.regions.get(region) {
                self.copy_text(r.text.clone());
            }
        }
        self.pointer.press = None;
        self.pointer.press_region = None;
        cx.notify();
    }

    /// Enlarged pixels stay sharp so the text looks like the capture; shrinking is smoothed. GPUI draws images with
    /// linear filtering only, so a preview over 100% draws a copy enlarged by a whole factor with nearest neighbour,
    /// made off the UI thread ([`sharp_factor`]).
    fn sharp_image(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if scale <= 1.0 {
            return None;
        }
        let factor = sharp_factor(self.image.dimensions(), scale);
        if factor <= 1 {
            return None;
        }
        match &self.sharp {
            Some((f, image)) if *f == factor => return Some(image.clone()),
            _ => {}
        }
        if self.sharp_pending != Some(factor) {
            self.sharp_pending = Some(factor);
            let source = self.image.clone();
            let work = sharex_ui::large_stack::spawn("ocr-sharp-zoom", move || {
                let enlarged = image::imageops::resize(&*source, source.width() * factor, source.height() * factor, image::imageops::FilterType::Nearest);
                sharex_ui::to_render_image(enlarged)
            });
            let expected = self.image.clone();
            cx.spawn_in(window, async move |this, cx| {
                let outcome = work.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if Arc::ptr_eq(&this.image, &expected) && this.sharp_pending == Some(factor) {
                        this.sharp_pending = None;
                        match outcome {
                            Ok(image) => {
                                if let Some((_, old)) = this.sharp.replace((factor, image)) {
                                    let _ = window.drop_image(old);
                                }
                                cx.notify();
                            }
                            Err(e) => log::error!("{e}"),
                        }
                    }
                });
            })
            .detach();
        }
        // The smooth image until the sharp one is ready, or an older sharp one.
        self.sharp.as_ref().map(|(_, image)| image.clone())
    }
}

/// How many times an image is enlarged for a zoom of `scale`: very large images at high zoom stop at [`MAX_SHARP_PIXELS`]
/// and at the longest side of a GPU texture, past which nothing is drawn.
fn sharp_factor((width, height): (u32, u32), scale: f32) -> u32 {
    let pixels = (MAX_SHARP_PIXELS as f64 / (f64::from(width) * f64::from(height))).sqrt() as u32;
    let side = crate::image_viewer::model::MAX_TEXTURE_SIDE / width.max(height).max(1);
    (scale.ceil() as u32).min(pixels).min(side).max(1)
}

/// The floating toolbar's buttons (`Border.ocr-toolbar Button`): 36 high, padding 14,0, round, no fill at rest.
fn toolbar_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    let pressed = hsla(p.control_background);
    sharex_ui::a11y::name(div().id(id), label)
        .h(px(36.0))
        // A padding rounds halves to even on its own: 14px is 18 device pixels at 125%, where GPUI makes 17.5 into 17.
        .px(px(sharex_ui::layout_round::round(14.0, sharex_ui::border::scale())))
        .rounded(px(18.0))
        .flex()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
        .when(enabled, |d| d.hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)))
        // `StackPanel Spacing="8"`: the `IconPresenter` and a `TextBlock`, centred as Avalonia does (no border or padding
        // above it): the 22 device pixel line is 12 down in the 45 pixel button at 125%, where flex centring gives 11.
        .items_start()
        .child(div().mt(px(sharex_ui::layout_round::center(36.0, sharex_ui::form::text_block_line_scaled(sharex_ui::fields::BUTTON_FONT_SIZE), sharex_ui::border::scale()))).child(sharex_ui::fields::icon_label(8.0, |size| button_icon(key, size, false, enabled, p), sharex_ui::fields::button_text_block(label, cx))))
}

/// A 40 wide icon button with a tooltip (`Width="40" Padding="0"`, the button's 13px `IconPresenter`), its icon at the
/// box's rounded size and centred as Avalonia does ([`sharex_ui::controls::IconButton`]).
fn icon_button(id: &'static str, key: &'static str, tip: &'static str, enabled: bool) -> sharex_ui::controls::IconButton {
    sharex_ui::controls::IconButton::new(id, key).icon_size(13.0).disabled(!enabled).tooltip(tip)
}

/// A button holding an icon and a `TextBlock` (the button's 13px), in a `StackPanel Spacing="8"`.
fn text_icon_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::TextBlock, enabled, p), label)
        .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
        .child(sharex_ui::fields::icon_label(8.0, |size| button_icon(key, size, false, enabled, p), sharex_ui::fields::button_text_block(label, cx)))
}

fn sheet(p: &Palette) -> gpui::Div {
    div().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(10.0)).overflow_hidden()
}

impl OcrWindow {
    fn service_combo(&self, editor: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = if editor { "ocr-edit-service" } else { "ocr-service" };
        let names: Vec<SharedString> = self.services.iter().map(|s| SharedString::from(s.name.clone())).collect();
        let selected = if editor { self.editing_service } else { self.selected_service };
        let enabled = !names.is_empty();
        let open = if editor { self.edit_combo_open } else { self.combo_open };
        let select = Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            if editor {
                this.edit_combo_open = false;
                this.set_editing_service(Some(index), window, cx);
            } else {
                this.combo_open = false;
                this.selected_service = Some(index);
                this.save_options(cx);
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if editor {
                this.edit_combo_open = open;
            } else {
                this.combo_open = open;
            }
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, names.clone(), selected, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        let placeholder = if editor { tr(t::OCRWindow_Select_a_service) } else { "" };
        let trigger = sharex_ui::a11y::name(fields::combo(id, selected.and_then(|i| names.get(i).cloned()), placeholder, enabled, p), tr(t::OCRWindow_Open_service)).font_weight(FontWeight::SEMIBOLD).when(enabled, |d| {
            d.on_click(cx.listener(move |this, e, _, cx| {
                if sharex_ui::dismiss::just_closed(id, e) {
                    return;
                }
                if editor {
                    this.edit_combo_open = !this.edit_combo_open;
                } else {
                    this.combo_open = !this.combo_open;
                }
                cx.notify();
            }))
        });
        let mut el = div().relative().flex_1().min_w_0().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1().min_w_0());
        if open {
            let list = form::combo_list(format!("{id}-list"), names, selected.unwrap_or(usize::MAX), 200.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            // The main combo sits at the bottom of the window, so its list opens upwards: it doesn't fit below.
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    fn preview(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let shadow_scale = window.scale_factor();
        let bounds_cell = self.preview_bounds.clone();
        let b = bounds_cell.get();
        let bounds = (f32::from(b.size.width), f32::from(b.size.height));
        let layout = self.view.layout(self.image_size(), bounds);
        let sharp = layout.and_then(|l| self.sharp_image(l.scale, window, cx));
        let image = sharp.unwrap_or_else(|| self.render.clone());
        let regions = self.regions.clone();
        let (hovered, copied) = (self.pointer.hovered, self.pointer.copied);
        // `HighlightBrush` is `ShareX.Brush.Accent`, a gradient, so `OCRPreview` falls back to `Colors.DodgerBlue`.
        let accent = HIGHLIGHT;
        let scan = self.busy.then(|| preview::scan_position(self.busy_since.elapsed().as_secs_f32()));
        if self.busy {
            window.request_animation_frame();
        }
        let (view, image_size) = (self.view, self.image_size());
        let painter = canvas(
            move |bounds: Bounds<Pixels>, _, _| bounds_cell.set(bounds),
            move |bounds: Bounds<Pixels>, _, window, _| {
                let size_now = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let Some(layout) = view.layout(image_size, size_now) else { return };
                let origin = bounds.origin;
                let r = Bounds::new(point(origin.x + px(layout.image.x), origin.y + px(layout.image.y)), size(px(layout.image.width), px(layout.image.height)));
                let corners = Corners::all(px(preview::IMAGE_CORNER_RADIUS));
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    // A soft shadow separates the image from a background of the same colour (`OCRPreview.ImageShadow`).
                    window.paint_drop_shadows(r, corners, &[sharex_ui::shadow::from_avalonia(window.scale_factor(), 0.0, 6.0, 24.0, 0.0, Rgba8::argb(0x5A000000))]);
                    let _ = window.paint_image(r, r, corners, image.clone(), 0, false);
                    if let Some(position) = scan {
                        // The scan line: the image dimmed, a glow and a 2px line in the accent colour.
                        window.paint_quad(gpui::fill(r, hsla(Rgba8::argb(0x33000000))).corner_radii(corners));
                        let y = layout.image.y + position * layout.image.height;
                        let glow = preview::scan_glow(layout.image.height);
                        let clear = hsla(Rgba8 { a: 0, ..accent });
                        let strong = hsla(Rgba8 { a: 110, ..accent });
                        for (top, from, to) in [(y - glow, clear, strong), (y, strong, clear)] {
                            let band = Bounds::new(point(r.origin.x, origin.y + px(top)), size(r.size.width, px(glow)));
                            let band = band.intersect(&r);
                            window.paint_quad(gpui::fill(band, gpui::linear_gradient(180.0, gpui::linear_color_stop(from, 0.0), gpui::linear_color_stop(to, 1.0))));
                        }
                        let line = Bounds::new(point(r.origin.x, origin.y + px(y - 1.0)), size(r.size.width, px(2.0))).intersect(&r);
                        window.paint_quad(gpui::fill(line, hsla(accent)));
                    }
                    for (index, region) in regions.iter().enumerate() {
                        let alpha = if copied == Some(index) { 0.55 } else if hovered == Some(index) { 0.32 } else { 0.14 };
                        let to_screen = |p: &sharex_ocr::Point| point(r.origin.x + px(p.x * layout.scale), r.origin.y + px(p.y * layout.scale));
                        let mut fill = gpui::PathBuilder::fill();
                        let mut stroke = gpui::PathBuilder::stroke(px(1.5));
                        for (k, p) in region.points.iter().enumerate() {
                            if k == 0 {
                                fill.move_to(to_screen(p));
                                stroke.move_to(to_screen(p));
                            } else {
                                fill.line_to(to_screen(p));
                                stroke.line_to(to_screen(p));
                            }
                        }
                        fill.close();
                        stroke.close();
                        if let Ok(path) = fill.build() {
                            window.paint_path(path, hsla(Rgba8 { a: (alpha * 255.0f32).round() as u8, ..accent }));
                        }
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, hsla(accent));
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        let cursor = preview::cursor(self.pointer.drag.is_some(), self.view.zoom > 1.0, self.pointer.hovered.is_some());
        let tooltip = self.pointer.tooltip_at.and_then(|at| {
            let text = if self.pointer.copied.is_some() { tr(t::OCRWindow_Copied_to_clipboard).to_string() } else { self.regions.get(self.pointer.hovered?)?.text.clone() };
            Some((at, text))
        });
        let idle = !self.busy;
        let toolbar = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(20.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("ocr-toolbar")
                    .occlude()
                    .flex()
                    .gap(px(2.0))
                    .p(px(4.0))
                    .rounded(px(22.0))
                    .bg(hsla(p.background_popup))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .shadow(vec![sharex_ui::shadow::from_avalonia(shadow_scale, 0.0, 10.0, 28.0, -8.0, Rgba8::argb(0x60000000))])
                    .child(toolbar_button("ocr-select-region", i::CROP, tr(t::OCRWindow_Select_region), idle, p, cx).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.select_region(w, cx)))))
                    .child(toolbar_button("ocr-select-image", i::IMAGE, tr(t::OCRWindow_Select_image), idle, p, cx).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.select_image(w, cx))))),
            );
        div()
            .id("ocr-canvas")
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .rounded(px(10.0))
            .overflow_hidden()
            .bg(hsla(canvas_color(p)))
            .child(
                div()
                    .id("ocr-preview")
                    .absolute()
                    .inset_0()
                    .cursor(cursor)
                    .child(painter)
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, w, cx| this.on_wheel(e, w, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.on_down(e, cx)))
                    .on_mouse_down(MouseButton::Middle, cx.listener(|this, e: &MouseDownEvent, _, cx| this.on_down(e, cx)))
                    // A drag is followed by the window's handler, so it goes on over the rest of the window (`Pointer.Capture`).
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if this.pointer.drag.is_none() {
                            this.on_move(e, cx);
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_up(e, cx)))
                    .on_mouse_up(MouseButton::Middle, cx.listener(|this, e: &MouseUpEvent, _, cx| this.on_up(e, cx)))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.pointer.drag.is_none() {
                            this.set_hovered(None, (0.0, 0.0));
                            cx.notify();
                        }
                    })),
            )
            .child(toolbar)
            // The region's tooltip opens below the pointer where it entered the region (`ToolTip` with `Placement="Pointer"`).
            .when_some(tooltip, |d, ((x, y), text)| {
                d.child(sharex_ui::dismiss::popup(div().absolute().left(px(x)).top(px(y + 20.0)).child(tooltip_bubble(text, p))).with_priority(2))
            })
            .into_any_element()
    }

    fn result_panel(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let idle = !self.busy;
        let can_use = self.can_use_result(cx);
        let text_box = div()
            .flex_1()
            .min_h_0()
            .relative()
            .text_size(px(14.0))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(p.text))
            // `Padding="18,4,18,12"`; the text area's own inset (9 left, 8 down, measured) comes off it.
            .pl(px(9.0))
            .pr(px(9.0))
            .pt(px(4.0))
            .pb(px(12.0))
            // Wrapped at the room's edge, as C# wraps at the scroll viewer inside the padding, and its lines Inter's
            // 14px lines apart (16.94), as the `TextPresenter` spaces them, every line with text or not (#1636).
            .child(div().size_full().relative().top(px(-8.0)).child(sharex_ui::text_area::wrap_room(&self.text, sharex_ui::text_menu::textarea(Textarea::new(&self.text).appearance(false).text_size(px(15.0)).line_height(px(14.0 * sharex_ui::fonts::INTER_LINE_HEIGHT)).disabled(!idle).aria_label(tr(t::OCRWindow_Result)).h_full(), &self.text), cx)))
            .when(self.no_text_found, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(icon(i::TEXT_RECOGNITION, 34.0, p.text_secondary))
                        .child(div().font_weight(FontWeight::NORMAL).text_size(px(13.0)).text_color(hsla(p.text_secondary)).child(tr(t::OCRWindow_No_text_found))),
                )
            })
            .when(!self.error.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .px(px(24.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(icon(i::WARNING, 34.0, p.task_cancel_border))
                        .child(div().font_weight(FontWeight::NORMAL).text_size(px(13.0)).text_center().child(sharex_ui::line_text::wrapping(self.error.clone()))),
                )
            });
        // `MinHeight="34"` rows (42.5 device pixels at 125%, which Avalonia rounds up to 43) in a `StackPanel
        // Spacing="2"`, whose offsets round as a whole, inside `Padding="18,10,14,6"` (#1087).
        let scale = window.scale_factor();
        let row = sharex_ui::layout_round::round_up(34.0, scale);
        let gaps = sharex_ui::layout_round::stack(&[row; 3], 2.0, scale).0;
        let switch = |id: &'static str, label: &'static str, on: bool, enabled: bool, f: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>| {
            form::switch_row_in(row, 13.0, id, label, on, enabled, p, cx.listener(move |this, _, w, cx| f(this, w, cx)))
        };
        let round = |v: f32| px(sharex_ui::layout_round::round(v, scale));
        let options = div()
            .scaled_border_t(1.0)
            .border_color(hsla(p.separator))
            .pt(round(10.0))
            .pb(round(6.0))
            .pl(round(18.0))
            .pr(round(14.0))
            .flex()
            .flex_col()
            .child(switch("ocr-single-line", tr(t::OCRWindow_Single_line), self.single_line, true, |this, w, cx| {
                this.single_line = !this.single_line;
                this.reformat(w, cx);
            }, cx))
            .child(switch("ocr-separate-paragraphs", tr(t::OCRWindow_Separate_paragraphs), self.separate_paragraphs, !self.single_line, |this, w, cx| {
                this.separate_paragraphs = !this.separate_paragraphs;
                this.reformat(w, cx);
            }, cx).mt(px(gaps[0])))
            .child(switch("ocr-auto-copy", tr(t::OCRWindow_Copy_recognized_text_automatically), self.auto_copy, true, |this, _, cx| {
                this.auto_copy = !this.auto_copy;
                this.save_options(cx);
                cx.notify();
            }, cx).mt(px(gaps[1])));
        let services = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(self.service_combo(false, p, window, cx))
            .child(icon_button("ocr-open-service", i::EXTERNAL_LINK, tr(t::OCRWindow_Open_service), can_use).on_click(cx.listener(|this, _, w, cx| this.open_service(w, cx))))
            .child(icon_button("ocr-edit-services", i::SETTINGS, tr(t::OCRWindow_Edit_services), true).on_click(cx.listener(|this, _, w, cx| this.edit_services(w, cx))));
        let copy_all = sharex_ui::a11y::name(dialog::button_for("ocr-copy-all", ButtonContent::Primary, can_use, p), tr(t::OCRWindow_Copy_all))
            // A height rounds up to device pixels (52.5 is 53 at 125%).
            .h(px(sharex_ui::layout_round::round_up(42.0, scale)))
            // Centred in the button's content as Avalonia does: 19 device pixels down at 150%, not flex centring's 18.
            .child(sharex_ui::fields::button_content(
                42.0,
                sharex_ui::form::text_block_line_scaled(sharex_ui::fields::BUTTON_FONT_SIZE),
                sharex_ui::fields::icon_label(8.0, |size| button_icon(i::COPY, size, true, can_use, p), sharex_ui::fields::button_text_block(tr(t::OCRWindow_Copy_all), cx)),
            ))
            .when(can_use, |d| d.on_click(cx.listener(|this, _, _, cx| this.copy_text(this.result_text(cx)))));
        // The bottom row (`StackPanel Margin="16,6,16,16" Spacing="16"`) measures its margins rounded on their own (6px is
        // 8 device pixels at 125%), but Avalonia puts its content at its slot's start plus 6, rounded halves to even: 7.5
        // past the row's top at 683 in the reference's 125% window is 690, a pixel less. The row's top is where the Grid
        // leaves it, the sheet's height less the row's, so where the half pixel goes depends on that height.
        let (_, bottom_extent) = sharex_ui::layout_round::stack(&[40.0, sharex_ui::layout_round::round_up(42.0, scale)], 16.0, scale);
        let bottom_height = sharex_ui::layout_round::round(6.0, scale) + bottom_extent + sharex_ui::layout_round::round(16.0, scale);
        let bottom_top = self.sheet_height.size(0).map(|h| h - bottom_height);
        let bottom_margin = bottom_top.map(|t| sharex_ui::layout_round::margin_at(t, 6.0, scale)).unwrap_or(6.0);
        let retry = self.retry_strip(p, window, cx);
        sheet(p)
            .relative()
            .child(self.sheet_height.probe(0, false))
            .w(px(self.result_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .pt(px(16.0))
                    .pb(px(8.0))
                    .px(px(18.0))
                    .child(icon(i::TEXT_RECOGNITION, 18.0, p.accent_icon))
                    .child(section_heading(tr(t::OCRWindow_Result), p).flex_1()),
            )
            .child(text_box)
            .child(retry)
            .child(options)
            .child(
                div()
                    .flex_none()
                    .h(px(bottom_height))
                    .pt(px(bottom_margin))
                    .px(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(services)
                    .child(copy_all),
            )
            .into_any_element()
    }

    fn service_editor(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let has_service = self.editing_service.is_some();
        let text_row = |label: &'static str, state: &Entity<InputState>, placeholder: Option<&'static str>, cx: &mut Context<Self>| {
            sharex_ui::focus::skip_input(state, !has_service, cx);
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().w(px(75.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(label))
                .child(
                    fields::text_box(p)
                        .flex_1()
                        .min_w_0()
                        .relative()
                        .when(!has_service, |d| d.bg(hsla(p.control_background_disabled)))
                        .child(form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), has_service, p))
                        .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), label).disabled(!has_service), state)))
                        .children(placeholder.and_then(|text| fields::watermark(state, text, 8.0, cx))),
                )
        };
        let editor = sheet(p)
            .id("ocr-service-editor")
            .w(px(620.0))
            .p(px(20.0))
            // No shadow: `Border.ocr-sheet` declares `BoxShadow="0 20 48 -12 #70000000"`, but none shows around it on the
            // modal overlay, even after the window is resized (measured on Windows, #1751), as the editor's dialogs.
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(section_heading(tr(t::OCRWindow_Edit_services), p).flex_1())
                    .child(
                        // `StackPanel Spacing="8"`.
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(text_icon_button("ocr-new-service", i::PLUS, tr(t::OCRWindow_New), true, p, cx).on_click(cx.listener(|this, _, w, cx| this.new_service(w, cx))))
                            .child(text_icon_button("ocr-remove-service", i::TRASH, tr(t::OCRWindow_Remove), has_service, p, cx).when(has_service, |d| d.on_click(cx.listener(|this, _, w, cx| this.remove_service(w, cx)))))
                            .child(text_icon_button("ocr-reset-services", i::RESET, tr(t::OCRWindow_Reset), true, p, cx).on_click(cx.listener(|this, _, w, cx| this.reset_services(w, cx)))),
                    ),
            )
            .child(div().flex().child(self.service_combo(true, p, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(text_row(tr(t::OCRWindow_Name), &self.service_name.clone(), None, cx))
                    .child(text_row(tr(t::OCRWindow_URL), &self.service_url.clone(), Some(tr(t::OCRWindow_Use_0_where_the_recognized_text_belongs)), cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div().flex_1().flex().child(
                            form::check_box("ocr-close-after-opening", tr(t::OCRWindow_Close_after_opening), self.close_after_opening, true, p, {
                                let view = cx.entity().downgrade();
                                move |on, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.close_after_opening = on;
                                        this.save_options(cx);
                                        cx.notify();
                                    });
                                }
                            })
                            .self_center(),
                        ),
                    )
                    .child(
                        sharex_ui::a11y::name(dialog::primary_button("ocr-close-editor", p), tr(t::OCRWindow_Close))
                            .min_w(px(96.0))
                            .child(tr(t::OCRWindow_Close))
                            .on_click(cx.listener(|this, _, _, cx| this.close_service_editor(cx))),
                    ),
            );
        let view = cx.entity().downgrade();
        dialog::modal(editor, p, move |_, cx| {
            let _ = view.update(cx, |this, cx| this.close_service_editor(cx));
        })
        .into_any_element()
    }
}

/// The tooltip's look ([`sharex_ui::tooltip::Tooltip`]), drawn by the window since it follows the pointer.
fn tooltip_bubble(text: String, p: &Palette) -> gpui::Div {
    // The control's tooltip inherits the window's 13px SemiBold (measured: "Copied to clipboard" is 116px wide).
    div()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(p.text))
        .bg(hsla(p.background_popup))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(4.0))
        .pl(px(8.0))
        .pr(px(8.0))
        .pt(px(5.0))
        .pb(px(7.0))
        .max_w(px(320.0))
        .child(text)
}

impl Render for OcrWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        // The normal bounds, saved as the window closes.
        self.last_bounds = Some(sharex_ui::window_place::saved_window_bounds(window));
        let content_width = self.content_width.clone();
        let measure = canvas(move |bounds: Bounds<Pixels>, _, _| content_width.set(f32::from(bounds.size.width)), |_, _, _, _| {}).absolute().inset_0();
        // `GridSplitter`: 12 wide between the image and the result panel.
        let splitter = div()
            .id("ocr-splitter")
            .w(px(12.0))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                this.split_drag = Some((f32::from(e.position.x), this.result_width));
                cx.stop_propagation();
            }));
        let preview = self.preview(&p, window, cx);
        let result = self.result_panel(&p, window, cx);
        div()
            .id("ocr-window")
            .key_context("OcrWindow")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .relative()
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                if e.keystroke.key == "escape" && !m.control && !m.alt && !m.shift && !m.platform {
                    this.on_escape(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.pointer.drag.is_some() {
                    this.on_move(e, cx);
                }
                if let Some((start_x, start_width)) = this.split_drag {
                    if !e.dragging() {
                        this.split_drag = None;
                        return;
                    }
                    let max = (this.content_width.get() - 12.0).max(MIN_RESULT_WIDTH);
                    this.result_width = (start_width - (f32::from(e.position.x) - start_x)).clamp(MIN_RESULT_WIDTH, max);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.split_drag.take().is_some() | this.pointer.drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _, _, cx| {
                if this.pointer.drag.take().is_some() {
                    cx.notify();
                }
            }))
            .child(div().size_full().p(px(12.0)).child(div().size_full().relative().flex().child(measure).child(preview).child(splitter).child(result)))
            .when(self.editing_services, |d| {
                let editor = self.service_editor(&p, window, cx);
                d.child(editor)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ShareX saves its settings before its windows go.
    #[gpui::test]
    fn the_panel_width_is_kept_when_sharex_closes(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let dir = crate::test_support::temp_dir("ocr-exit");
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            cx.set_global(AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true }));
            show(Arc::new(RgbaImage::new(40, 30)), None, TaskSettings::default(), None, cx);
        });
        cx.run_until_parked();
        let window = cx.windows()[0].downcast::<OcrWindow>().unwrap();
        window.update(cx, |v, _, _| v.result_width = 512.0).unwrap();
        cx.update(save_open_windows);
        let options = cx.update(|cx| stored_options(&TaskSettings::default(), cx));
        assert_eq!(options.result_panel_width, 512.0);
        assert!(options.window_state.size.width > 0);
    }

    #[test]
    fn a_zoomed_image_stays_within_a_texture() {
        assert_eq!(sharp_factor((800, 600), 3.2), 4);
        assert_eq!(sharp_factor((800, 600), 1.0), 1);
        // By its pixels, and by its longest side.
        assert_eq!(sharp_factor((3000, 2000), 8.0), 2);
        assert_eq!(sharp_factor((200, 6000), 8.0), 2);
        assert_eq!(sharp_factor((200, 30_000), 8.0), 1);
    }
}
