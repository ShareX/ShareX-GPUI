//! Auto capture (`ShareX/Presentation/AutoCapture/AutoCaptureWindow.axaml`, `AutoCaptureWindowIntegration`): a custom
//! region or the whole screen captured every few seconds through the task's after capture tasks, with the time left,
//! a progress bar and the number taken. It can hide in the tray with its own clock icon while it runs, and wait while
//! other tasks are still working. The settings are `ApplicationConfig.AutoCapture*`, saved as they change.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use crate::tray::ToolTrayIcon;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use sharex_core::drawing::DRect;
use sharex_core::settings::TaskSettings;
use sharex_core::AfterCaptureTasks;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::controls::{button_icon, button_text, ButtonContent};
use sharex_ui::form::{check_box, radio_button, RadioContent};
use sharex_ui::{dialog, fields, hsla, icon, Theme};
use std::time::{Duration, Instant};
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

const DODGER_BLUE: Rgba8 = Rgba8::rgb(0x1E90FF);
const GRAY: Rgba8 = Rgba8::rgb(0x808080);
/// `NumericUpDown` `Minimum="1" Maximum="86400"`.
const MIN_REPEAT: f64 = 1.0;
const MAX_REPEAT: f64 = 86400.0;

#[derive(Default)]
struct AutoCaptureGlobal {
    window: Option<WindowHandle<AutoCaptureWindow>>,
}

impl Global for AutoCaptureGlobal {}

/// `AutoCaptureWindowIntegration.Dispatch`: runs `f` on the window, opening it first when there is none.
fn with_window(cx: &mut App, f: impl FnOnce(&mut AutoCaptureWindow, &mut Window, &mut Context<AutoCaptureWindow>) + 'static) {
    if let Some(handle) = cx.default_global::<AutoCaptureGlobal>().window {
        let mut f = Some(f);
        let done = handle.update(cx, |view, window, cx| {
            if let Some(f) = f.take() {
                f(view, window, cx);
            }
        });
        if done.is_ok() {
            return;
        }
        cx.default_global::<AutoCaptureGlobal>().window = None;
        if let Some(f) = f {
            return open(cx, f);
        }
        return;
    }
    open(cx, f);
}

fn open(cx: &mut App, f: impl FnOnce(&mut AutoCaptureWindow, &mut Window, &mut Context<AutoCaptureWindow>) + 'static) {
    // A request while the window is opening runs once it is open.
    let Some((opening, f)) = sharex_ui::single_window::begin_joining("auto capture", cx, f, |f, handle: &WindowHandle<AutoCaptureWindow>, cx| {
        let _ = handle.update(cx, |view, window, cx| f(view, window, cx));
    }) else {
        return;
    };
    // Width 460, Height 430, CanResize False, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(460.0), px(430.0)), cx);
    let title = SharedString::from(tr(m::AutoCaptureWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.default_global::<AutoCaptureGlobal>().window = window.window_handle().downcast::<AutoCaptureWindow>();
        cx.new(|cx| AutoCaptureWindow::new(window, cx))
    });
    opening.when_open(opened, cx, move |opened, cx| match opened {
        Ok(handle) => {
            let _ = handle.update(cx, |view, window, cx| f(view, window, cx));
        }
        Err(e) => log::error!("opening the Auto capture window failed: {e:#}"),
    });
}

/// `TaskHelpers.OpenAutoCapture`.
pub fn show(task: TaskSettings, cx: &mut App) {
    with_window(cx, move |view, window, cx| {
        view.task = task;
        view.show_and_activate(window, cx);
    });
}

/// `TaskHelpers.StartAutoCapture`: opens the window and starts, unless it runs already.
pub fn start(task: TaskSettings, cx: &mut App) {
    with_window(cx, move |view, window, cx| {
        if !view.running {
            view.task = task;
            view.show_and_activate(window, cx);
            view.execute(window, cx);
        }
    });
}

/// `TaskHelpers.StopAutoCapture`.
pub fn stop(cx: &mut App) {
    let Some(handle) = cx.try_global::<AutoCaptureGlobal>().and_then(|g| g.window) else { return };
    let _ = handle.update(cx, |view, window, cx| {
        if view.running {
            view.execute(window, cx);
        }
    });
}

/// `UpdateStatus`: the time left in seconds with one decimal, how far the wait is in percent, and the progress bar
/// value, for `delay_ms` between captures and `elapsed_ms` since the last one.
pub(crate) fn countdown(delay_ms: u64, elapsed_ms: u64) -> (String, i32) {
    let time_left = delay_ms.saturating_sub(elapsed_ms);
    let percentage = if delay_ms > 0 { (100.0 - time_left as f64 / delay_ms as f64 * 100.0) as i32 } else { 100 };
    (sharex_core::locale::decimal(time_left as f64 / 1000.0, 1), percentage)
}

/// `FormatString="0.0"` for the repeat time.
fn format_repeat(value: f64) -> String {
    format!("{value:.1}")
}

/// A typed repeat time, in range; text that is not a number keeps the last value.
pub(crate) fn parse_repeat(text: &str) -> Option<f64> {
    let v = sharex_ui::numeric::typed_number(text)?;
    Some(v.clamp(MIN_REPEAT, MAX_REPEAT))
}

/// The screen bounds (`CaptureHelpers.GetScreenBounds`): every monitor together, in desktop pixels.
fn screen_bounds() -> DRect {
    sharex_capture::monitors()
        .ok()
        .and_then(|list| list.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b)))
        .map(|b| DRect { x: b.x, y: b.y, width: b.width as i32, height: b.height as i32 })
        .unwrap_or_default()
}

/// The task an Auto capture image runs (`TakeScreenshot`): no editor, no sounds and no toast after the task.
pub(crate) fn capture_task(task: &TaskSettings) -> TaskSettings {
    let mut task = task.clone();
    // Beautify image opens the image editor too.
    task.after_capture_job.set(AfterCaptureTasks::BeautifyImage, false);
    task.after_capture_job.set(AfterCaptureTasks::AnnotateImage, false);
    task.after_capture_job.set(AfterCaptureTasks::OpenInPhotoEditor, false);
    let mut general = task.general();
    general.play_sound_after_upload = false;
    general.play_sound_after_action = false;
    general.show_toast_notification_after_task_completed = false;
    task.general_settings = Some(general);
    task
}

pub struct AutoCaptureWindow {
    task: TaskSettings,
    running: bool,
    /// `Stop` ran: the status icon turns gray.
    stopped: bool,
    /// A capture worked since the start: one that fails after that is only skipped, as the screen can't be read while the
    /// computer is locked.
    captured: bool,
    count: u32,
    delay_ms: u64,
    wait_uploads: bool,
    /// When the wait for the next capture started (`_stopwatch`); `None` before the first capture.
    since: Option<Instant>,
    /// The custom region kept while Fullscreen is picked (`_customRegion`).
    custom_region: DRect,
    fullscreen: bool,
    repeat_input: Entity<InputState>,
    timer: Option<Task<()>>,
    status_timer: Option<Task<()>>,
    tray: Option<ToolTrayIcon>,
    hidden_in_tray: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AutoCaptureWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = &AppState::get(cx).config;
        let custom_region = config.auto_capture_region;
        let repeat = config.auto_capture_repeat_time;
        let repeat_input = cx.new(|cx| InputState::new(window, cx).default_value(format_repeat(repeat.clamp(MIN_REPEAT, MAX_REPEAT))));
        sharex_ui::text_undo::number_box(&repeat_input, cx);
        let mut subscriptions = vec![cx.subscribe_in(&repeat_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.repeat_event(state, e, window, cx))];
        // `OnWindowPropertyChanged`: minimized while Minimize to tray is on, it goes to the tray. Minimizing resizes
        // and deactivates the window, so both are watched.
        subscriptions.push(cx.observe_window_bounds(window, |this, window, cx| this.minimized_to_tray(window, cx)));
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| this.minimized_to_tray(window, cx)));
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(view) = entity.upgrade() {
                view.update(cx, |this, _| this.closed());
            }
            true
        });
        subscriptions.push(cx.on_release(|this, cx| {
            this.closed();
            if cx.try_global::<AutoCaptureGlobal>().is_some() {
                cx.global_mut::<AutoCaptureGlobal>().window = None;
            }
        }));
        Self {
            task: AppState::get(cx).default_task_settings(),
            running: false,
            stopped: false,
            captured: false,
            count: 0,
            delay_ms: 0,
            wait_uploads: false,
            since: None,
            custom_region,
            fullscreen: false,
            repeat_input,
            timer: None,
            status_timer: None,
            tray: None,
            hidden_in_tray: false,
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subscriptions: subscriptions,
        }
    }

    fn minimized_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.hidden_in_tray && AppState::get(cx).config.auto_capture_minimize_to_tray && crate::sys::is_minimized(crate::platform::native_handle(window)) {
            self.hide_to_tray(window, cx);
        }
    }

    /// `OnClosed`: stops and takes the tray icon away.
    fn closed(&mut self) {
        self.running = false;
        self.timer = None;
        self.status_timer = None;
        self.tray = None;
    }

    /// `ShowAndActivate`. The tray icon stays, as in C#; minimizing again goes back to the tray.
    fn show_and_activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden_in_tray = false;
        let native = crate::platform::native_handle(window);
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            crate::sys::set_foreground(native);
            let _ = handle.update(cx, |_, window, cx| {
                crate::main_window::show_on_screen(window, cx);
                window.activate_window();
            });
        })
        .detach();
    }

    /// `HideToTray`.
    fn hide_to_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tray.is_some() {
            self.hidden_in_tray = true;
            crate::platform::set_window_visible(window, false, cx);
            return;
        }
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        self.tray = ToolTrayIcon::new(
            "auto-capture",
            i::CLOCK,
            tr(m::AutoCaptureWindow_Title),
            move |cx| {
                // `OnTrayIconClick`: `RestoreFromTray`.
                let _ = handle.update(cx, |_, window, cx| {
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |this, cx| {
                            this.tray = None;
                            this.hidden_in_tray = false;
                            this.show_and_activate(window, cx);
                        });
                    }
                });
            },
            cx,
        );
        // Without a tray icon there would be no way back, so the window stays.
        if self.tray.is_some() {
            self.hidden_in_tray = true;
            crate::platform::set_window_visible(window, false, cx);
        }
    }

    /// `Execute`: starts or stops.
    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.stop();
        } else {
            self.start(window, cx);
        }
        cx.notify();
    }

    /// `Start`: the first capture after a second, then one every repeat time; the status every 250 ms.
    /// Not without a region, which the hotkey gets to where the button can't.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = &AppState::get(cx).config;
        if config.auto_capture_region.is_empty() {
            return;
        }
        self.running = true;
        self.stopped = false;
        self.captured = false;
        self.delay_ms = (config.auto_capture_repeat_time.clamp(MIN_REPEAT, MAX_REPEAT) * 1000.0) as u64;
        self.wait_uploads = config.auto_capture_wait_upload;
        let minimize = config.auto_capture_minimize_to_tray;
        self.schedule(Duration::from_secs(1), cx);
        self.status_timer = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }));
        if minimize {
            self.hide_to_tray(window, cx);
        }
    }

    /// `Stop`.
    fn stop(&mut self) {
        self.running = false;
        self.stopped = true;
        self.timer = None;
        self.status_timer = None;
        self.since = None;
    }

    /// `_screenshotTimer`: one tick after `after`.
    fn schedule(&mut self, after: Duration, cx: &mut Context<Self>) {
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |this, cx| this.tick(cx));
        }));
    }

    /// `OnScreenshotTimerTick`: waits a second more while tasks run (Wait until tasks complete) or another capture is on its way, else captures and
    /// waits the repeat time.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.running {
            return;
        }
        let busy = AppState::get(cx).tasks.iter().any(|t| crate::tasks::is_busy(t.status));
        // Another capture is on its way: the desktop portal would turn this one away.
        if (self.wait_uploads && busy) || crate::screen_grab::pending(cx) {
            self.schedule(Duration::from_secs(1), cx);
            return;
        }
        self.since = Some(Instant::now());
        self.schedule(Duration::from_millis(self.delay_ms), cx);
        self.count += 1;
        self.take_screenshot(cx);
        cx.notify();
    }

    /// `TakeScreenshot`: the region (the cursor in it when the task shows the cursor) through the task, without the
    /// Quick task menu and the After capture window.
    fn take_screenshot(&mut self, cx: &mut Context<Self>) {
        let r = AppState::get(cx).config.auto_capture_region;
        if r.is_empty() {
            return;
        }
        let rect = sharex_capture::PixelRect { x: r.x, y: r.y, width: r.width as u32, height: r.height as u32 };
        let show_cursor = self.task.capture().show_cursor;
        let hdr = self.task.capture().hdr_screenshot_color_correction;
        let task = capture_task(&self.task);
        let work = sharex_ui::large_stack::spawn_fallible("auto-capture", move || {
            let mut image = sharex_capture::capture_rect_with_cursor(rect, show_cursor)?;
            if hdr {
                sharex_capture::correct_hdr(&mut image, (rect.x, rect.y));
            }
            if show_cursor && let Some((cursor, (x, y))) = sharex_capture::cursor_image(None) {
                sharex_capture::draw_cursor(&mut image, &cursor, (x - rect.x) as i64, (y - rect.y) as i64);
            }
            anyhow::Ok(image)
        });
        cx.spawn(async move |this, cx| match work.await {
            Ok(image) => {
                let _ = this.update(cx, |this, _| this.captured = true);
                cx.update(|cx| crate::tasks::run_capture_task_directly(image, Default::default(), task, cx));
            }
            Err(e) => {
                log::error!("auto capture failed: {e:#}");
                if this.update(cx, |this, cx| this.stop_unless_captured(cx)).unwrap_or(false) {
                    cx.update(|cx| crate::message_box::show_over_active(crate::message_box::MessageBox::error(format!("{e:#}")), |_, _, _| {}, cx));
                }
            }
        })
        .detach();
    }

    /// Stops after a failed capture when none has worked since the start (`OnScreenshotTimerTick`'s `catch`): the next
    /// ones would fail too. Whether it stopped, for the error to be shown.
    fn stop_unless_captured(&mut self, cx: &mut Context<Self>) -> bool {
        let stop = self.running && !self.captured;
        if stop {
            self.stop();
            cx.notify();
        }
        stop
    }

    /// `SelectRegionAsync`: Region Capture with the task's options.
    fn select_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let task = self.task.clone();
        crate::jobs::select_region(
            &task,
            Box::new(move |selection, cx| {
                let Some((image, (x, y))) = selection else { return };
                let region = DRect { x, y, width: image.width() as i32, height: image.height() as i32 };
                let _ = handle.update(cx, |_, _, cx| {
                    if let Some(view) = view.upgrade() {
                        view.update(cx, |this, cx| {
                            this.custom_region = region;
                            AppState::get_mut(cx).config.auto_capture_region = region;
                            cx.notify();
                        });
                    }
                });
            }),
            cx,
        );
    }

    /// `OnFullscreenChanged` and `OnCustomRegionChanged`.
    fn set_fullscreen(&mut self, fullscreen: bool, cx: &mut Context<Self>) {
        if self.fullscreen == fullscreen {
            return;
        }
        self.fullscreen = fullscreen;
        let config = &mut AppState::get_mut(cx).config;
        if fullscreen {
            self.custom_region = config.auto_capture_region;
            config.auto_capture_region = screen_bounds();
        } else {
            config.auto_capture_region = self.custom_region;
        }
        cx.notify();
    }

    fn repeat_event(&mut self, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_repeat(&state.read(cx).value()) {
                    AppState::get_mut(cx).config.auto_capture_repeat_time = v;
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = format_repeat(AppState::get(cx).config.auto_capture_repeat_time.clamp(MIN_REPEAT, MAX_REPEAT));
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// The spinner buttons: `Increment="0.1"`.
    fn step_repeat(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = AppState::get(cx).config.auto_capture_repeat_time.clamp(MIN_REPEAT, MAX_REPEAT);
        let value = ((current + if up { 0.1 } else { -0.1 }) * 10.0).round() / 10.0;
        let value = value.clamp(MIN_REPEAT, MAX_REPEAT);
        AppState::get_mut(cx).config.auto_capture_repeat_time = value;
        self.repeat_input.set_text(format_repeat(value), window, cx);
        cx.notify();
    }

    fn numeric(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let state = self.repeat_input.clone();
        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_repeat(up, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = AppState::get(cx).config.auto_capture_repeat_time;
        let (can_up, can_down) = (value < MAX_REPEAT, value > MIN_REPEAT);
        fields::text_box(p)
            .w(px(120.0))
            .flex_none()
            .h(px(40.0))
            .pr(px(0.0))
            .child(
                div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(
                    sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0(), tr(m::AutoCaptureWindow_RepeatTime)).text_center(),
                    &state,
                )),
            )
            .spin_keys(&state, can_up.then(|| step(true)), can_down.then(|| step(false)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button("auto-repeat-up", true, can_up, p, step(true)))
                    .child(sharex_ui::form::spin_button("auto-repeat-down", false, can_down, p, step(false))),
            )
            .into_any_element()
    }
}

fn tool_panel(p: &Palette) -> gpui::Div {
    crate::tool_style::panel(p).p(px(14.0))
}

impl Render for AutoCaptureWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let config = &AppState::get(cx).config;
        let (region, minimize, wait) = (config.auto_capture_region, config.auto_capture_minimize_to_tray, config.auto_capture_wait_upload);
        let has_region = !region.is_empty();

        let radio = |id: &'static str, text: &'static str, fullscreen: bool, cx: &mut Context<Self>| {
            let view = cx.entity().downgrade();
            // A `*` column: a label longer than the column (German "Benutzerdefinierter Bereich") is cut at its edge on
            // one line, as Avalonia clips the RadioButton, instead of running into the next one. The radio itself is no
            // wider than the column, so its focus outline stays inside the clip.
            div().flex_1().min_w_0().overflow_hidden().flex().child(
                radio_button(
                    id,
                    text,
                    RadioContent::Text,
                    div().text_font(sharex_ui::fonts::INTER).text_size(px(14.0)).font_weight(FontWeight::NORMAL).whitespace_nowrap().child(text),
                    self.fullscreen == fullscreen,
                    &p,
                    move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.set_fullscreen(fullscreen, cx));
                    },
                )
                .max_w_full(),
            )
        };
        let region_text = if has_region {
            tr(m::AutoCaptureWindow_Region)
                .replace("{0}", &region.x.to_string())
                .replace("{1}", &region.y.to_string())
                .replace("{2}", &region.width.to_string())
                .replace("{3}", &region.height.to_string())
        } else {
            tr(m::AutoCaptureWindow_NoRegion).to_owned()
        };
        let select_enabled = !self.fullscreen;
        let select_label = tr(m::AutoCaptureWindow_SelectRegion);
        let select = sharex_ui::a11y::name(dialog::button_for("auto-select-region", ButtonContent::TextBlock, select_enabled, &p), select_label)
            .text_color(hsla(button_text(ButtonContent::TextBlock, select_enabled, &p).rest))
            .child(sharex_ui::fields::icon_label(
                7.0,
                |size| button_icon(i::REGION, size, false, select_enabled, &p),
                div().text_font(theme.font_family).child(sharex_ui::rounded_text::rounded_text(select_label)),
            ))
            .when(select_enabled, |d| d.on_click(cx.listener(|this, _, w, cx| this.select_region(w, cx))));
        let region_panel = tool_panel(&p)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().flex().gap(px(8.0)).child(radio("auto-custom-region", tr(m::AutoCaptureWindow_CustomRegion), false, cx)).child(radio("auto-fullscreen", tr(m::AutoCaptureWindow_Fullscreen), true, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .bg(hsla(p.control_background))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .px(px(9.0))
                            .py(px(7.0))
                            .font_weight(FontWeight::NORMAL)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(region_text),
                    )
                    .child(select),
            );

        let label = |text: &'static str| div().flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text);
        let toggle = |id: &'static str, text: &'static str, checked: bool, set: fn(&mut sharex_core::settings::ApplicationConfig, bool)| {
            check_box(id, text, checked, true, &p, move |value, _, cx| set(&mut AppState::get_mut(cx).config, value)).font_weight(FontWeight::SEMIBOLD)
        };
        let options_panel = tool_panel(&p)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().flex().items_center().gap(px(8.0)).child(label(tr(m::AutoCaptureWindow_RepeatTime))).child(self.numeric(&p, cx)).child(label(tr(m::AutoCaptureWindow_Seconds))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .my(px(-1.0))
                    .child(toggle("auto-minimize", tr(m::AutoCaptureWindow_AutoMinimize), minimize, |c, v| c.auto_capture_minimize_to_tray = v))
                    .child(toggle("auto-wait", tr(m::AutoCaptureWindow_WaitTasks), wait, |c, v| c.auto_capture_wait_upload = v)),
            );

        let (execute_icon, execute_text) = if self.running { (i::STOP, tr(m::AutoCaptureWindow_Stop)) } else { (i::PLAY, tr(m::AutoCaptureWindow_Start)) };
        let execute = sharex_ui::a11y::name(dialog::button_for("auto-execute", ButtonContent::TextBlock, has_region, &p), execute_text)
            .w(px(240.0))
            .h(px(42.0))
            .min_h(px(42.0))
            .text_color(hsla(button_text(ButtonContent::TextBlock, has_region, &p).rest))
            .child(sharex_ui::fields::icon_label(
                8.0,
                |size| button_icon(execute_icon, size, false, has_region, &p),
                div().text_font(theme.font_family).child(sharex_ui::rounded_text::rounded_text(execute_text)),
            ))
            .when(has_region, |d| d.on_click(cx.listener(|this, _, w, cx| this.execute(w, cx))));

        // `UpdateStatus` while running, `Ready` with a gray icon after Stop, the secondary text colour before.
        let (status_text, percentage, status_color) = match (self.running, self.since) {
            // Before the first capture the stopwatch reads 0, so the whole wait is left.
            (true, since) => {
                let elapsed = since.map_or(0, |s| s.elapsed().as_millis() as u64);
                let (left, percentage) = countdown(self.delay_ms, elapsed);
                let text = tr(m::AutoCaptureWindow_Status).replace("{0}", &left).replace("{1}", &percentage.to_string()).replace("{2}", &self.count.to_string());
                (text, percentage.clamp(0, 100), DODGER_BLUE)
            }
            (false, _) => (tr(m::AutoCaptureWindow_Ready).to_owned(), 0, if self.stopped { GRAY } else { p.text_secondary }),
        };
        let track = p.list_medium();
        let footer = div()
            .flex_none()
            .bg(hsla(p.background_panel))
            .scaled_border_t(1.0)
            .border_color(hsla(p.border))
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon(i::TIMER, 16.0, status_color))
                    .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().font_weight(FontWeight::NORMAL).child(status_text)),
            )
            .child(div().h(px(4.0)).rounded(px(2.0)).bg(hsla(track)).overflow_hidden().child(div().h_full().w(gpui::relative(percentage as f32 / 100.0)).bg(sharex_ui::accent_gradient(&p))));

        div()
            .id("auto-capture")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().p(px(14.0)).flex().flex_col().gap(px(12.0)).child(region_panel).child(options_panel).child(div().flex().justify_center().child(execute)))
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_matches_update_status() {
        let sep = sharex_core::locale::decimal_separator();
        assert_eq!(countdown(60_000, 0), (format!("60{sep}0"), 0));
        assert_eq!(countdown(60_000, 15_000), (format!("45{sep}0"), 25));
        assert_eq!(countdown(1_000, 5_000), (format!("0{sep}0"), 100));
        assert_eq!(countdown(0, 0).1, 100);
    }

    #[test]
    fn repeat_time_is_clamped_to_the_box_range() {
        assert_eq!(parse_repeat("0.2"), Some(1.0));
        assert_eq!(parse_repeat(" 2.5 "), Some(2.5));
        assert_eq!(parse_repeat("999999"), Some(86400.0));
        assert_eq!(parse_repeat("x"), None);
        assert_eq!(format_repeat(60.0), "60.0");
    }

    #[test]
    fn capture_task_drops_the_editor_sounds_and_toast() {
        let mut task = TaskSettings::default();
        let editors = [AfterCaptureTasks::BeautifyImage, AfterCaptureTasks::AnnotateImage, AfterCaptureTasks::OpenInPhotoEditor];
        for editor in editors {
            task.after_capture_job.set(editor, true);
        }
        task.after_capture_job.set(AfterCaptureTasks::SaveImageToFile, true);
        let t = capture_task(&task);
        assert!(editors.iter().all(|&editor| !t.after_capture_job.contains(editor)));
        assert!(t.after_capture_job.contains(AfterCaptureTasks::SaveImageToFile));
        let g = t.general();
        assert!(!g.play_sound_after_upload && !g.play_sound_after_action && !g.show_toast_notification_after_task_completed);
    }
}
