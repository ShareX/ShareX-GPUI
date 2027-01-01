//! Scrolling capture (`ShareX.ScreenCaptureLib/Presentation/ScrollingCapture/ScrollingCaptureWindow.axaml`,
//! `ScrollingCaptureWindowIntegration`, `TaskHelpers.OpenScrollingCapture`): the window opens minimized and asks for a
//! scrollable window region at once; the capture runs in `sharex_capture::scrolling` on a background thread and the
//! stitched result shows in a preview that scrolls and drags. Capture, Upload/Save, Copy, Options and Help sit in the
//! top toolbar, the status and the result size below the preview.
//!
//! One window at a time: the hotkey or menu entry run again while it is open stops a capture in progress, or picks a
//! new window. The options are the task's capture settings (`CaptureSettingsReference.ScrollingCaptureOptions`),
//! written back when OK closes the Options overlay.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::screen_recording::{BorderAccent, RegionOutlineWindow};
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, ClickEvent, Context, Corners, CursorStyle,
    Entity, FocusHandle, FontWeight, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use image::RgbaImage;
use sharex_capture::scrolling::{self, ScreenTarget, ScrollingOptions, ScrollingStatus};
use sharex_core::settings::task::{ScrollMethod, ScrollingCaptureOptions};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, screen_capture as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_icon, button_text, ButtonContent};
use sharex_ui::form::{check_box, combo_list};
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{dialog, fields, hsla, icon, Theme};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// `Links.DocsScrollingScreenshot`.
const HELP_URL: &str = "https://getsharex.com/docs/scrolling-screenshot";
/// The preview is drawn in strips of at most this many rows: a long capture is taller than a GPU texture can be.
const TILE_ROWS: u32 = 4096;

const DODGER_BLUE: Rgba8 = Rgba8::rgb(0x1E90FF);
const INDIAN_RED: Rgba8 = Rgba8::rgb(0xCD5C5C);
const GOLDENROD: Rgba8 = Rgba8::rgb(0xDAA520);
const MEDIUM_SEA_GREEN: Rgba8 = Rgba8::rgb(0x3CB371);

#[derive(Default)]
struct ScrollingCaptureGlobal {
    window: Option<WindowHandle<ScrollingCaptureWindow>>,
}

impl Global for ScrollingCaptureGlobal {}

/// `TaskHelpers.OpenScrollingCapture` (`ScrollingCaptureWindowIntegration.StartStopAsync`): opens the window, which
/// starts picking a window, or, when it is open, starts or stops a capture in it.
pub fn start_stop(task: TaskSettings, cx: &mut App) {
    if let Some(handle) = cx.default_global::<ScrollingCaptureGlobal>().window
        && handle.update(cx, |view, window, cx| view.start_stop(window, cx)).is_ok()
    {
        return;
    }
    // A request while the window is opening starts or stops a capture in it once it is open, as one made after does.
    let Some(opening) = sharex_ui::single_window::begin_with("scrolling capture", cx, |handle: &WindowHandle<ScrollingCaptureWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| view.start_stop(window, cx));
    }) else {
        return;
    };
    // Width 900, Height 650, MinWidth 620, MinHeight 440, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(650.0)), cx);
    let title = SharedString::from(tr(s::ScrollingCaptureWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(620.0), px(440.0))),
        is_resizable: true,
        // `WindowState = Minimized`: it opens without the focus and is minimized at once (`SelectWindowAsync`), and comes
        // up once the capture is done. (GPUI does not draw a window created hidden after it is restored.)
        focus: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        crate::platform::note_opened_without_focus(window, cx);
        window.set_window_title(&title);
        cx.new(|cx| ScrollingCaptureWindow::new(task, window, cx))
    });
    opening.when_open(opened, cx, |opened, cx| match opened {
        Ok(handle) => {
            cx.default_global::<ScrollingCaptureGlobal>().window = Some(handle);
            // `Opened`: the first capture starts.
            let _ = handle.update(cx, |view, window, cx| view.start_stop(window, cx));
        }
        Err(e) => log::error!("opening the Scrolling capture window failed: {e:#}"),
    });
}

/// The capture settings `task` reads its options from (`CaptureSettingsReference`).
fn stored_options(task: &TaskSettings, cx: &App) -> ScrollingCaptureOptions {
    AppState::get(cx).capture_owner(task).capture().scrolling_capture_options
}

/// Writes the options back where [`stored_options`] reads them.
fn save_options(task: &TaskSettings, options: &ScrollingCaptureOptions, cx: &mut App) {
    let settings = AppState::get_mut(cx).capture_owner_mut(task);
    settings.capture_settings.get_or_insert_with(Default::default).scrolling_capture_options = options.clone();
}

/// The task's own look of Region Capture, such as its magnifier (C# takes the usual one, ShareX/ShareX#9444), set to pick
/// one window or control: that is what a scrolling capture works on, and nothing is drawn on it.
fn selection_options(task: &sharex_core::settings::task::RegionCaptureOptions) -> sharex_region::RegionOptions {
    sharex_region::RegionOptions {
        quick_capture: true,
        multi_region_mode: false,
        allow_multiple_regions: false,
        enable_annotations: false,
        detect_windows: true,
        detect_controls: true,
        ..crate::jobs::region_options(task)
    }
}

/// The loop's options from the settings, clamped to the Options overlay's ranges.
pub(crate) fn loop_options(o: &ScrollingCaptureOptions) -> ScrollingOptions {
    let method = match o.scroll_method {
        ScrollMethod::MouseWheel => scrolling::ScrollMethod::MouseWheel,
        ScrollMethod::DownArrow => scrolling::ScrollMethod::DownArrow,
        ScrollMethod::PageDown => scrolling::ScrollMethod::PageDown,
        ScrollMethod::ScrollMessage => scrolling::ScrollMethod::ScrollMessage,
    };
    ScrollingOptions {
        start_delay: Duration::from_millis(o.start_delay.max(0) as u64),
        auto_scroll_top: o.auto_scroll_top,
        scroll_delay: Duration::from_millis(o.scroll_delay.max(0) as u64),
        scroll_method: method,
        scroll_amount: o.scroll_amount.max(1) as u32,
        auto_ignore_bottom_edge: o.auto_ignore_bottom_edge,
    }
}

/// A `NumericUpDown` of the Options overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Number {
    StartDelay,
    ScrollDelay,
    ScrollAmount,
}

impl Number {
    const ALL: [Number; 3] = [Number::StartDelay, Number::ScrollDelay, Number::ScrollAmount];

    fn id(self) -> &'static str {
        match self {
            Number::StartDelay => "scroll-start-delay",
            Number::ScrollDelay => "scroll-delay",
            Number::ScrollAmount => "scroll-amount",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Number::StartDelay => tr(s::ScrollingCaptureWindow_Start_delay),
            Number::ScrollDelay => tr(s::ScrollingCaptureWindow_Scroll_delay),
            Number::ScrollAmount => tr(s::ScrollingCaptureWindow_Scroll_amount),
        }
    }

    /// `Minimum`, `Maximum` and `Increment`.
    pub(crate) fn range(self) -> (i32, i32, i32) {
        match self {
            Number::StartDelay | Number::ScrollDelay => (100, 5000, 100),
            Number::ScrollAmount => (1, 6, 1),
        }
    }

    fn get(self, o: &ScrollingCaptureOptions) -> i32 {
        match self {
            Number::StartDelay => o.start_delay,
            Number::ScrollDelay => o.scroll_delay,
            Number::ScrollAmount => o.scroll_amount,
        }
    }

    fn set(self, o: &mut ScrollingCaptureOptions, value: i32) {
        match self {
            Number::StartDelay => o.start_delay = value,
            Number::ScrollDelay => o.scroll_delay = value,
            Number::ScrollAmount => o.scroll_amount = value,
        }
    }

    /// A value in range, as `NumericUpDown` coerces it.
    pub(crate) fn clamp(self, value: i32) -> i32 {
        let (min, max, _) = self.range();
        value.clamp(min, max)
    }

    /// Typed text as a value (`FormatString="0"`); text that is not a number keeps the last value.
    pub(crate) fn parse(self, text: &str) -> Option<i32> {
        let v = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
        Some(self.clamp(v.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32))
    }
}

/// `ScrollMethod` names (`Helpers.GetLocalizedEnumDescriptions<ScrollMethod>`).
fn method_names() -> Vec<SharedString> {
    [h::ScrollMethod_MouseWheel, h::ScrollMethod_DownArrow, h::ScrollMethod_PageDown, h::ScrollMethod_ScrollMessage].into_iter().map(|k| SharedString::from(tr(k))).collect()
}

/// The status line: icon, colour and text.
#[derive(Clone)]
struct Status {
    icon: &'static str,
    color: Option<Rgba8>,
    text: SharedString,
}

impl Status {
    fn plain(text: impl Into<SharedString>) -> Self {
        Self { icon: i::CIRCLE_DASHED, color: None, text: text.into() }
    }

    /// `SetStatus`.
    fn of(status: ScrollingStatus) -> Self {
        match status {
            ScrollingStatus::Failed => Self { icon: i::CIRCLE_X, color: Some(INDIAN_RED), text: tr(s::ScrollingCaptureWindow_Capture_failed).into() },
            ScrollingStatus::PartiallySuccessful => Self { icon: i::WARNING, color: Some(GOLDENROD), text: tr(s::ScrollingCaptureWindow_Capture_partially_successful).into() },
            ScrollingStatus::Successful => Self { icon: i::CIRCLE_CHECK, color: Some(MEDIUM_SEA_GREEN), text: tr(s::ScrollingCaptureWindow_Capture_successful).into() },
        }
    }
}

/// A strip of the preview image.
struct Tile {
    image: Arc<RenderImage>,
    y: u32,
    height: u32,
}

/// Cuts the result into strips the GPU can hold, off the UI thread.
fn tiles(image: &RgbaImage) -> Vec<Tile> {
    let (w, h) = image.dimensions();
    (0..h)
        .step_by(TILE_ROWS as usize)
        .map(|y| {
            let height = TILE_ROWS.min(h - y);
            let strip = image::imageops::crop_imm(image, 0, y, w, height).to_image();
            Tile { image: sharex_ui::to_render_image(strip), y, height }
        })
        .collect()
}

struct Pan {
    start: Point<Pixels>,
    offset: Point<Pixels>,
}

pub struct ScrollingCaptureWindow {
    task: TaskSettings,
    options: ScrollingCaptureOptions,
    /// The Options overlay's values until OK.
    draft: ScrollingCaptureOptions,
    options_open: bool,
    method_open: bool,
    inputs: Vec<Entity<InputState>>,
    capturing: bool,
    /// `_captureOperation`: picking a window or capturing.
    busy: bool,
    close_requested: bool,
    stop: Arc<AtomicBool>,
    status: Status,
    result: Option<Arc<RgbaImage>>,
    preview: Vec<Tile>,
    preview_size: (u32, u32),
    scroll: ScrollHandle,
    pan: Option<Pan>,
    border: Option<WindowHandle<RegionOutlineWindow>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ScrollingCaptureWindow {
    fn new(task: TaskSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = stored_options(&task, cx);
        let inputs: Vec<Entity<InputState>> = Number::ALL
            .iter()
            .map(|n| {
                let state = cx.new(|cx| InputState::new(window, cx).default_value(n.get(&options).to_string()));
                sharex_ui::text_undo::number_box(&state, cx);
                state
            })
            .collect();
        let mut subscriptions: Vec<Subscription> = Number::ALL
            .iter()
            .zip(&inputs)
            .map(|(n, input)| {
                let n = *n;
                cx.subscribe_in(input, window, move |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(n, state, e, window, cx))
            })
            .collect();
        // `Activated`: bringing the window up while it captures stops the capture.
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.capturing {
                this.request_stop(cx);
            }
        }));
        // `Closing`: a capture in progress stops first, then the window closes.
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let Some(view) = entity.upgrade() else { return true };
            view.update(cx, |this, cx| {
                if this.capturing {
                    this.close_requested = true;
                    this.request_stop(cx);
                    false
                } else {
                    this.close_border(cx);
                    true
                }
            })
        });
        subscriptions.push(cx.on_release(|this, cx| {
            this.stop.store(true, Ordering::Relaxed);
            // Released while capturing (ShareX closing): the border must not stay behind.
            this.close_border(cx);
            if let Some(g) = cx.try_global::<ScrollingCaptureGlobal>()
                && g.window.is_some()
            {
                cx.global_mut::<ScrollingCaptureGlobal>().window = None;
            }
        }));
        Self {
            task,
            draft: options.clone(),
            options,
            options_open: false,
            method_open: false,
            inputs,
            capturing: false,
            busy: false,
            close_requested: false,
            stop: Arc::new(AtomicBool::new(false)),
            status: Status::plain(tr(s::ScrollingCaptureWindow_Ready)),
            result: None,
            preview: Vec::new(),
            preview_size: (0, 0),
            scroll: ScrollHandle::new(),
            pan: None,
            border: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subscriptions: subscriptions,
        }
    }

    /// `StartStopAsync`.
    pub fn start_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.capturing {
            self.request_stop(cx);
            return;
        }
        if !self.busy {
            self.select_window(window, cx);
        }
    }

    fn request_stop(&mut self, cx: &mut Context<Self>) {
        self.status = Status { text: tr(s::ScrollingCaptureWindow_Stopping_capture).into(), ..self.status.clone() };
        self.stop.store(true, Ordering::Relaxed);
        cx.notify();
    }

    /// `SelectWindowAsync`: minimized, 250 ms, then Region Capture with window detection on ([`selection_options`]).
    fn select_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.options_open = false;
        self.method_open = false;
        window.minimize_window();
        cx.notify();
        let capture = self.task.capture();
        let (hdr, options) = (capture.hdr_screenshot_color_correction, selection_options(&capture.region_capture_options));
        let editor_options = self.task.image_editor_options();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let (send, grabbed) = async_channel::bounded(1);
            let _ = cx.update(|_, cx| crate::screen_grab::grab(cx, sharex_capture::capture_all, move |screenshot, _| drop(send.try_send(screenshot))));
            let Ok(grabbed) = grabbed.recv().await else { return };
            let _ = this.update_in(cx, move |this, window, cx| {
                let screenshot = match grabbed {
                    Ok(mut s) => {
                        if hdr {
                            s.correct_hdr();
                        }
                        s
                    }
                    Err(e) => {
                        log::error!("capture failed: {e:#}");
                        this.status = Status { text: e.to_string().into(), ..Status::of(ScrollingStatus::Failed) };
                        this.busy = false;
                        this.restore_and_activate(window, cx);
                        cx.notify();
                        return;
                    }
                };
                let screenshot = crate::jobs::restrict_to_active_monitor(screenshot, &options);
                let view = cx.entity().downgrade();
                let handle = window.window_handle();
                sharex_region::start(screenshot, options, editor_options, cx, move |result, _, cx| {
                    let selection = match result {
                        sharex_region::RegionResult::Captured { rect, window: Some(w), .. } if rect.width > 0 && rect.height > 0 => Some((rect, w)),
                        _ => None,
                    };
                    let _ = handle.update(cx, |_, window, cx| {
                        if let Some(view) = view.upgrade() {
                            view.update(cx, |this, cx| this.selected(selection, window, cx));
                        }
                    });
                });
            });
        })
        .detach();
    }

    /// The window region was picked, or not (`SelectWindowAsync` returning false: "Selection cancelled").
    fn selected(&mut self, selection: Option<(sharex_capture::PixelRect, sharex_capture::WindowInfo)>, window: &mut Window, cx: &mut Context<Self>) {
        match selection {
            Some((rect, target)) => self.capture(rect, target, window, cx),
            None => {
                self.busy = false;
                self.status = Status::plain(tr(s::ScrollingCaptureWindow_Selection_cancelled));
                self.restore_and_activate(window, cx);
                cx.notify();
            }
        }
    }

    /// `CaptureSelectedWindowAsync`.
    fn capture(&mut self, rect: sharex_capture::PixelRect, target: sharex_capture::WindowInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.capturing = true;
        self.close_requested = false;
        self.result = None;
        self.preview.clear();
        self.preview_size = (0, 0);
        self.status = Status { icon: i::LOADING, color: Some(DODGER_BLUE), text: tr(s::ScrollingCaptureWindow_Capturing).into() };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = stop.clone();
        // `Options.ShowRegion`: the lime border 1px outside the region while it captures.
        if self.options.show_region {
            let region = sharex_record::PixelRect::new(rect.x, rect.y, rect.width, rect.height);
            let opening = RegionOutlineWindow::open(region, tr(s::ScrollingCaptureWindow_Title), BorderAccent::Scrolling, cx);
            let this_capture = stop.clone();
            cx.spawn(async move |this, cx| {
                let handle = match opening.await {
                    Ok(handle) => handle,
                    Err(e) => return log::warn!("showing the scrolling capture region failed: {e:#}"),
                };
                // GPUI opens the border asynchronously: one that opens after its capture ended (or the window went)
                // closes again.
                let kept = this.update(cx, |this, _| {
                    let current = this.capturing && Arc::ptr_eq(&this.stop, &this_capture);
                    if current {
                        this.border = Some(handle);
                    }
                    current
                });
                if !matches!(kept, Ok(true)) {
                    cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window())).ok();
                }
            })
            .detach();
        }
        cx.notify();
        let options = loop_options(&self.options);
        let (tx, rx) = async_channel::bounded(1);
        let mut screen = ScreenTarget { rect, window: target.handle, hdr: self.task.capture().hdr_screenshot_color_correction };
        std::thread::Builder::new()
            .name("scrolling-capture".into())
            .spawn(move || {
                let outcome = scrolling::run(&mut screen, &options, &stop, |_| {});
                let _ = tx.send_blocking(outcome);
            })
            .map_err(|e| log::error!("starting the scrolling capture failed: {e:#}"))
            .ok();
        cx.spawn_in(window, async move |this, cx| {
            let (status, result) = rx.recv().await.unwrap_or((ScrollingStatus::Failed, None));
            // Shared with the tile thread rather than copied: the stitched image can be hundreds of megabytes.
            let result = result.map(Arc::new);
            let tiles = match &result {
                Some(image) => {
                    let image = image.clone();
                    sharex_ui::large_stack::spawn("scrolling-capture-tiles", move || tiles(&image)).await.map_err(|e| log::error!("{e}")).ok()
                }
                None => None,
            };
            let _ = this.update_in(cx, move |this, window, cx| this.captured(status, result, tiles, window, cx));
        })
        .detach();
    }

    fn close_border(&mut self, cx: &mut App) {
        if let Some(border) = self.border.take() {
            let _ = border.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn captured(&mut self, status: ScrollingStatus, result: Option<Arc<RgbaImage>>, tiles: Option<Vec<Tile>>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_border(cx);
        self.capturing = false;
        self.busy = false;
        self.status = Status::of(status);
        crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &self.task);
        // `LoadImage`: the preview at the top left.
        if let Some(image) = result {
            self.preview_size = image.dimensions();
            self.result = Some(image);
            self.preview = tiles.unwrap_or_default();
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        self.restore_and_activate(window, cx);
        if self.options.auto_upload {
            self.upload(cx);
        }
        cx.notify();
        if self.close_requested {
            window.remove_window();
        }
    }

    /// `RestoreAndActivate`, after the current update: the window's messages come in synchronously. GPUI restores it
    /// (to the place it keeps for it) and presses Alt to win the foreground; the window is brought to the front first so
    /// that Alt does not show the captured window's access keys.
    fn restore_and_activate(&self, window: &mut Window, cx: &mut Context<Self>) {
        let native = crate::platform::native_handle(window);
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            crate::sys::set_foreground(native);
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        })
        .detach();
    }

    /// `UploadResult`: a copy through the task's after capture tasks (`UploadManager.RunImageTask`).
    fn upload(&self, cx: &mut App) {
        if let Some(image) = &self.result {
            crate::tasks::run_capture_task((**image).clone(), Default::default(), self.task.clone(), cx);
        }
    }

    /// `CopyResult`.
    fn copy(&self) {
        if let Some(image) = &self.result
            && let Err(e) = sharex_core::clipboard::copy_image(image)
        {
            log::error!("{e:#}");
        }
    }

    /// `OnOptionsClick` (`LoadOptions`).
    fn open_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = self.options.clone();
        for (n, input) in Number::ALL.iter().zip(self.inputs.clone()) {
            let value = n.clamp(n.get(&self.draft)).to_string();
            input.set_text(value, window, cx);
        }
        self.options_open = true;
        self.method_open = false;
        cx.notify();
    }

    /// `OnSaveOptionsClick`.
    fn save_options(&mut self, cx: &mut Context<Self>) {
        for n in Number::ALL {
            let value = n.clamp(n.get(&self.draft));
            n.set(&mut self.draft, value);
        }
        self.options = self.draft.clone();
        save_options(&self.task, &self.options, cx);
        self.options_open = false;
        self.method_open = false;
        cx.notify();
    }

    fn number_event(&mut self, number: Number, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = number.parse(&state.read(cx).value()) {
                    number.set(&mut self.draft, v);
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = number.clamp(number.get(&self.draft)).to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    fn step_number(&mut self, number: Number, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (_, _, step) = number.range();
        let value = number.clamp(number.get(&self.draft).saturating_add(if up { step } else { -step }));
        number.set(&mut self.draft, value);
        let index = Number::ALL.iter().position(|n| *n == number).unwrap_or(0);
        self.inputs[index].set_text(value.to_string(), window, cx);
        cx.notify();
    }

    /// `OnPreviewPointerPressed`: a left press on the image starts dragging it.
    fn pan_start(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.preview.is_empty() {
            return;
        }
        self.pan = Some(Pan { start: e.position, offset: self.scroll.offset() });
        cx.notify();
    }

    fn pan_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(pan) = &self.pan else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.pan = None;
            cx.notify();
            return;
        }
        let max = self.scroll.max_offset();
        let x = (pan.offset.x + (e.position.x - pan.start.x)).clamp(-max.x.max(px(0.0)), px(0.0));
        let y = (pan.offset.y + (e.position.y - pan.start.y)).clamp(-max.y.max(px(0.0)), px(0.0));
        self.scroll.set_offset(point(x, y));
        cx.notify();
    }

    fn pan_end(&mut self, cx: &mut Context<Self>) {
        if self.pan.take().is_some() {
            cx.notify();
        }
    }

    fn method_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = "scroll-method";
        let names = method_names();
        let selected = self.draft.scroll_method.index();
        let open = self.method_open;
        let select = Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.method_open = false;
            if let Some(m) = ScrollMethod::ALL.get(index) {
                this.draft.scroll_method = *m;
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.method_open = open;
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::a11y::name(fields::combo(id, names.get(selected).cloned(), "", true, p), tr(s::ScrollingCaptureWindow_Scroll_method))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(|this, e, _, cx| {
                if sharex_ui::dismiss::just_closed("scroll-method", e) {
                    return;
                }
                this.method_open = !this.method_open;
                cx.notify();
            }));
        // `ComboBox` with its default `HorizontalAlignment="Left"`: as wide as its content, its list at least as wide.
        let mut el = div().relative().flex_none().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if open {
            let list = combo_list("scroll-method-list", names, selected, 126.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    /// A `NumericUpDown`: the number box with the two spinner buttons on the right.
    fn numeric(&self, number: Number, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = number.id();
        let index = Number::ALL.iter().position(|n| *n == number).unwrap_or(0);
        let state = self.inputs[index].clone();
        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_number(number, up, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max, _), value) = (number.range(), number.get(&self.draft));
        let (can_up, can_down) = (value < max, value > min);
        let number_box = fields::text_box(p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .pr(px(0.0))
            .child(div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0(), number.label()).text_center(), &state)))
            .spin_keys(&state, can_up.then(|| step(true)), can_down.then(|| step(false)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(true)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(false))),
            );
        div().flex_1().min_w_0().flex().child(number_box).into_any_element()
    }

    fn options_overlay(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ms = tr(s::ScrollingCaptureWindow_Milliseconds);
        let times = tr(s::ScrollingCaptureWindow_Times);
        let show_amount = self.draft.scroll_method != ScrollMethod::PageDown;
        let panel_scroll = sharex_ui::focus::keyed_scroll("scroll-options-panel", window, cx);
        // `ColumnDefinitions="170,*,Auto"`: the hints share one column as wide as the widest one shown.
        let hint_width = text_width(ms, window, cx).max(if show_amount { text_width(times, window, cx) } else { 0.0 });
        let label = |text: &'static str| div().w(px(170.0)).flex_none().font_weight(FontWeight::NORMAL).child(text);
        let hint = move |text: &'static str| div().w(px(hint_width)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text);
        let row = |number: Number, unit: &'static str, this: &Self, cx: &mut Context<Self>| {
            div().flex().items_center().gap(px(8.0)).child(label(number.label())).child(this.numeric(number, p, cx)).child(hint(unit))
        };
        let grid = div()
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(row(Number::StartDelay, ms, self, cx))
            .child(row(Number::ScrollDelay, ms, self, cx))
            .child(div().flex().items_center().gap(px(8.0)).child(label(tr(s::ScrollingCaptureWindow_Scroll_method))).child(self.method_combo(p, window, cx)))
            .when(show_amount, |d| d.child(row(Number::ScrollAmount, times, self, cx)));
        let toggle = |id: &'static str, text: &'static str, checked: bool, set: fn(&mut ScrollingCaptureOptions, bool), cx: &mut Context<Self>| {
            let view = cx.entity().downgrade();
            check_box(id, text, checked, true, p, move |value, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    set(&mut this.draft, value);
                    cx.notify();
                });
            })
            .font_weight(FontWeight::SEMIBOLD)
        };
        // `StackPanel Spacing="8"` of 32 high check boxes; ours are 34 with their 1px margins, so they sit 6 apart and
        // the stack gives back the outer margins.
        let checks = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .my(px(-1.0))
            .child(toggle("scroll-auto-top", tr(s::ScrollingCaptureWindow_Automatically_scroll_to_top), self.draft.auto_scroll_top, |o, v| o.auto_scroll_top = v, cx))
            .child(toggle("scroll-ignore-bottom", tr(s::ScrollingCaptureWindow_Auto_ignore_bottom_edge), self.draft.auto_ignore_bottom_edge, |o, v| o.auto_ignore_bottom_edge = v, cx))
            .child(toggle("scroll-show-region", tr(s::ScrollingCaptureWindow_Show_capture_region), self.draft.show_region, |o, v| o.show_region = v, cx))
            .child(toggle("scroll-auto-upload", tr(s::ScrollingCaptureWindow_Automatically_upload_save), self.draft.auto_upload, |o, v| o.auto_upload = v, cx));
        let text_button = |id: &'static str, text: &'static str| sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::Text, true, p), text).child(text);
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(text_button("scroll-options-cancel", tr(s::ScrollingCaptureWindow_Cancel)).on_click(cx.listener(|this, _, _, cx| {
                this.options_open = false;
                this.method_open = false;
                cx.notify();
            })))
            .child(text_button("scroll-options-ok", tr(s::ScrollingCaptureWindow_OK)).on_click(cx.listener(|this, _, _, cx| this.save_options(cx))));
        let heading = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(icon(i::SETTINGS, 20.0, p.accent_icon))
            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(s::ScrollingCaptureWindow_Options_heading)));
        // `Border OptionsOverlay`: the modal tint over the window, a 500 wide `tool-panel` with padding 18 in its middle.
        sharex_ui::focus::modal_scope(div().id("scroll-options-overlay"))
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(p.overlay_modal))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(500.0))
                    .max_h(px(620.0))
                    .p(px(18.0))
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(4.0))
                    .flex()
                    .flex_col()
                    // The `ScrollViewer` inside the panel's padding, with its bar.
                    .child(
                        div()
                            .id("scroll-options-panel")
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&panel_scroll)
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(heading)
                            .child(grid)
                            .child(checks)
                            .child(buttons)
                            .vertical_scroll_bar(&panel_scroll, cx),
                    ),
            )
            .into_any_element()
    }

    fn preview(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (w, h) = (self.preview_size.0 as f32, self.preview_size.1 as f32);
        let panning = self.pan.is_some();
        let tiles: Vec<(Arc<RenderImage>, f32, f32)> = self.preview.iter().map(|t| (t.image.clone(), t.y as f32, t.height as f32)).collect();
        let image = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                for (image, y, height) in &tiles {
                    let r = Bounds::new(point(bounds.origin.x, bounds.origin.y + px(*y)), size(px(w), px(*height)));
                    let _ = window.paint_image(r, r, Corners::default(), image.clone(), 0, false);
                }
            },
        )
        .w(px(w))
        .h(px(h))
        .flex_none();
        // `ScrollViewer` with both bars on Auto; the image (`Stretch="None"`) in the middle when it is smaller.
        let viewer = div()
            .id("scroll-preview")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .id("scroll-preview-content")
                    .min_w_full()
                    .min_h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("scroll-preview-image")
                            .flex_none()
                            .when(panning, |d| d.cursor(CursorStyle::ClosedHand))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.pan_start(e, cx)))
                            .child(image),
                    ),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.pan_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.pan_end(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.pan_end(cx)))
            .child(sharex_ui::scroll_bar::both(&self.scroll));
        let empty = self.preview.is_empty().then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(icon(i::SCROLLING_CAPTURE, 48.0, p.text_secondary))
                .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(s::ScrollingCaptureWindow_Select_scrollable_window)))
        });
        // `Border.tool-panel Padding="1"`.
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .p(px(1.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            .child(viewer)
            .children(empty)
            .into_any_element()
    }
}

/// How wide `text` is in the theme's 13px font at Normal weight, rounded up.
fn text_width(text: &str, window: &Window, cx: &App) -> f32 {
    sharex_ui::fields::text_width(text, Theme::get(cx).font_family, FontWeight::NORMAL, 13.0, window)
}

/// `Button.compact`: 34 high, padding 10,4, an icon and a `TextBlock` 7 apart. The icon takes the button's
/// `FontSize` (13) and the text is Normal (`Button TextBlock`).
fn compact_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, font: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::TextBlock, enabled, p), label)
        .min_h(px(sharex_ui::layout_round::round_up(34.0, sharex_ui::border::scale())))
        .h(px(sharex_ui::layout_round::round_up(34.0, sharex_ui::border::scale())))
        .py(px(4.0))
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
        // A `TextBlock`: ShareX's font, not the button content's.
        .child(sharex_ui::fields::icon_label(7.0, |size| button_icon(key, size, false, enabled, p), div().text_font(font).child(sharex_ui::rounded_text::rounded_text(label))))
}

impl Render for ScrollingCaptureWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let idle = !self.capturing && !self.busy;
        let has_result = idle && self.result.is_some();
        let toolbar = div()
            .docked_top_toolbar(&p)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(compact_button("scroll-capture", i::SCAN_LINE, tr(s::ScrollingCaptureWindow_Capture), idle, theme.font_family, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.start_stop(w, cx)))))
            .child(compact_button("scroll-upload", i::UPLOAD, tr(s::ScrollingCaptureWindow_Upload_Save), has_result, theme.font_family, &p).when(has_result, |d| d.on_click(cx.listener(|this, _, _, cx| this.upload(cx)))))
            .child(compact_button("scroll-copy", i::COPY, tr(s::ScrollingCaptureWindow_Copy), has_result, theme.font_family, &p).when(has_result, |d| d.on_click(cx.listener(|this, _, _, _| this.copy()))))
            .child(compact_button("scroll-options", i::SETTINGS, tr(s::ScrollingCaptureWindow_Options), idle, theme.font_family, &p).when(idle, |d| d.on_click(cx.listener(|this, _, w, cx| this.open_options(w, cx)))))
            .child(div().flex_1())
            .child(
                sharex_ui::controls::IconButton::new("scroll-help", i::HELP)
                    .size(34.0)
                    .icon_size(13.0)
                    .tooltip(tr(s::ScrollingCaptureWindow_Help))
                    .on_click(|_, _, _| sharex_core::shell::open_url(HELP_URL)),
            );
        let status_color = self.status.color.unwrap_or(p.text_secondary);
        let status = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(icon(self.status.icon, 17.0, status_color))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.status.text.clone()))
            .when(self.preview_size.0 > 0, |d| {
                d.child(div().flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(format!("{}x{}", self.preview_size.0, self.preview_size.1)))
            });
        let preview = self.preview(&p, cx);
        let overlay = if self.options_open { Some(self.options_overlay(&p, window, cx)) } else { None };
        div()
            .id("scrolling-capture")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(div().size_full().px(px(12.0)).pb(px(12.0)).flex().flex_col().gap(px(8.0)).child(toolbar).child(preview).child(status))
            .children(overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_the_overlay_ranges() {
        assert_eq!(Number::StartDelay.parse("50"), Some(100));
        assert_eq!(Number::ScrollDelay.parse(" 750.4 "), Some(750));
        assert_eq!(Number::ScrollDelay.parse("99999"), Some(5000));
        assert_eq!(Number::ScrollAmount.parse("0"), Some(1));
        assert_eq!(Number::ScrollAmount.parse("9"), Some(6));
        assert_eq!(Number::ScrollAmount.parse("abc"), None);
    }

    #[test]
    fn loop_options_follow_the_settings() {
        let o = ScrollingCaptureOptions { start_delay: 500, scroll_delay: 200, scroll_method: ScrollMethod::ScrollMessage, scroll_amount: 3, auto_scroll_top: true, auto_ignore_bottom_edge: false, ..Default::default() };
        let l = loop_options(&o);
        assert_eq!(l.start_delay, Duration::from_millis(500));
        assert_eq!(l.scroll_delay, Duration::from_millis(200));
        assert_eq!(l.scroll_method, scrolling::ScrollMethod::ScrollMessage);
        assert_eq!(l.scroll_amount, 3);
        assert!(l.auto_scroll_top);
        assert!(!l.auto_ignore_bottom_edge);
        assert_eq!(loop_options(&ScrollingCaptureOptions { scroll_amount: 0, start_delay: -5, ..Default::default() }).scroll_amount, 1);
    }

    #[test]
    fn a_window_is_picked_with_the_tasks_magnifier() {
        let task = sharex_core::settings::task::RegionCaptureOptions {
            use_square_magnifier: true,
            magnifier_size: 200,
            active_monitor_mode: true,
            quick_capture: false,
            multi_region_mode: true,
            detect_windows: false,
            detect_controls: false,
            ..Default::default()
        };
        let options = selection_options(&task);
        assert!(options.use_square_magnifier && options.active_monitor_mode && options.magnifier_size == 200);
        assert!(options.quick_capture && options.detect_windows && options.detect_controls);
        assert!(!options.multi_region_mode && !options.allow_multiple_regions && !options.enable_annotations);
    }

    #[test]
    fn long_results_are_cut_into_strips() {
        let image = RgbaImage::new(3, TILE_ROWS * 2 + 10);
        let t = tiles(&image);
        assert_eq!(t.len(), 3);
        assert_eq!((t[2].y, t[2].height), (TILE_ROWS * 2, 10));
    }
}
