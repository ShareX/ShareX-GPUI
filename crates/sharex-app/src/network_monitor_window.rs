//! The Network monitor window (`ShareX.Tools/Tools/NetworkMonitor/NetworkMonitorWindow.axaml`): the connection
//! status with the target and interval, the latency cards, the latency chart and the connection events, written to
//! `Logs/NetworkMonitor.log`. One window at a time (`ToolsIntegration.ShowNetworkMonitorWindow`); monitoring starts
//! when it opens and stops when it closes. The logic is `sharex_tools::network_monitor`.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::panel;
use crate::state::AppState;
use chrono::{DateTime, Local};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, uniform_list, AnyElement, App, AppContext, AsyncWindowContext, Bounds,
    Context, FocusHandle, FontWeight, Global, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, TextAlign, WeakEntity, Window, WindowHandle,
};
use sharex_core::locale;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::network_monitor::{
    self as nm, EventLog, Monitor, ProbeResult, Status, TimeRange, DEFAULT_INTERVAL, INTERVALS, TARGETS,
};
use sharex_ui::controls::button_frame;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::rc::Rc;
use std::time::Instant;

/// The single open window (`ToolsIntegration._networkMonitorWindow`).
#[derive(Default)]
struct OpenNetworkMonitorWindow(Option<WindowHandle<NetworkMonitorWindow>>);
impl Global for OpenNetworkMonitorWindow {}

/// `TaskHelpers.OpenNetworkMonitor`: opens the window, or brings the open one to the front.
pub fn show(cx: &mut App) {
    cx.default_global::<OpenNetworkMonitorWindow>();
    if let Some(handle) = cx.global::<OpenNetworkMonitorWindow>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("network monitor", cx) else { return };
    // `Logs/NetworkMonitor.log`, or no log when ShareX writes no logs (the sandbox).
    let paths = &AppState::get(cx).paths;
    let log_file = paths.log_file().map(|_| paths.logs_folder().join("NetworkMonitor.log"));
    // 1080x760, MinWidth 840, MinHeight 620, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1080.0), px(760.0)), cx);
    let title = SharedString::from(tr(t::NetworkMonitorWindow_ShareX_Network_Monitor));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(840.0), px(620.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenNetworkMonitorWindow>().0 = window.window_handle().downcast::<NetworkMonitorWindow>();
        cx.new(|cx| NetworkMonitorWindow::new(log_file, window, cx))
    });
    opening.detached(opened, "network monitor window", cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combo {
    Target,
    Interval,
    Range,
}

pub struct NetworkMonitorWindow {
    monitor: Monitor,
    log: EventLog,
    target: usize,
    interval: usize,
    range: TimeRange,
    /// When the Average latency and Availability cards were last worked out: after each probe and when the range
    /// changes, as in ShareX, not as time passes.
    summary_time: DateTime<Local>,
    /// What the cards and the chart show, worked out for `summary_time`: the status dot's fade draws every frame.
    summary: nm::Summary,
    chart: Rc<Option<nm::Chart>>,
    /// When the last ping started, for the status dot's fade.
    ping_started: Option<Instant>,
    open_combo: Option<Combo>,
    selected_event: Option<usize>,
    events_scroll: gpui::UniformListScrollHandle,
    /// The monitoring loop; dropping it stops monitoring.
    monitoring: Option<Task<()>>,
    focus: FocusHandle,
}

impl NetworkMonitorWindow {
    fn new(log_file: Option<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            monitor: Monitor::default(),
            log: EventLog::new(log_file),
            target: 0,
            interval: DEFAULT_INTERVAL,
            range: TimeRange::default(),
            summary_time: Local::now(),
            summary: Default::default(),
            chart: Rc::new(None),
            ping_started: None,
            open_combo: None,
            selected_event: None,
            events_scroll: gpui::UniformListScrollHandle::new(),
            monitoring: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
        };
        // `OnOpened`: start right away.
        this.start(window, cx);
        this
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.monitoring.is_none() {
            self.monitoring = Some(cx.spawn_in(window, async move |this, cx| Self::monitor(this, cx).await));
            cx.notify();
        }
    }

    /// Works out the cards and the chart anew, after a sample or another range.
    fn measure(&mut self) {
        self.summary_time = Local::now();
        self.summary = self.monitor.summary(self.range, self.summary_time);
        self.chart = Rc::new(self.monitor.chart(self.range, self.summary_time));
    }

    /// `StopMonitoring`.
    fn pause(&mut self, cx: &mut Context<Self>) {
        if self.monitoring.take().is_some() {
            self.monitor.pause();
            cx.notify();
        }
    }

    /// `MonitorAsync` and `ProbeOnceAsync`: probe, probe a failure again a second later, record the result, wait for
    /// the interval, repeat.
    async fn monitor(this: WeakEntity<Self>, cx: &mut AsyncWindowContext) {
        loop {
            let Some(mut result) = Self::run_probe(&this, cx).await else { return };
            let Ok(confirm) = this.read_with(cx, |this, _| this.monitor.needs_confirmation(&result)) else { return };
            if confirm {
                cx.background_executor().timer(nm::DISCONNECT_CONFIRMATION_DELAY).await;
                let Some(retry) = Self::run_probe(&this, cx).await else { return };
                result = retry;
            }
            let Ok(interval) = this.update(cx, |this, cx| {
                this.apply(&result, cx);
                INTERVALS[this.interval]
            }) else {
                return;
            };
            cx.background_executor().timer(interval).await;
        }
    }

    /// `RunProbeAsync`: pings off the UI thread and records the sample.
    async fn run_probe(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext) -> Option<ProbeResult> {
        let target = this
            .update(cx, |this, cx| {
                this.ping_started = Some(Instant::now());
                cx.notify();
                TARGETS[this.target]
            })
            .ok()?;
        let result = cx.background_executor().spawn(async move { nm::probe(&target, nm::PROBE_TIMEOUT) }).await;
        if !result.success() {
            log::debug!("network monitor probe failed: {}", result.detail);
        }
        this.update(cx, |this, cx| {
            this.monitor.add_sample(&result);
            this.measure();
            cx.notify();
        })
        .ok()?;
        Some(result)
    }

    /// `UpdateConnectionStateAsync`: a change is listed and written to the log.
    fn apply(&mut self, result: &ProbeResult, cx: &mut Context<Self>) {
        if let Some(event) = self.monitor.apply(result) {
            // The selected row moves down one, and is dropped with it past the newest 1000.
            self.selected_event = self.selected_event.map(|i| i + 1).filter(|&i| i < self.monitor.events().len());
            if let Err(e) = self.log.append(&event) {
                log::warn!("writing the network monitor event log failed: {e:#}");
            }
        }
        cx.notify();
    }

    fn copy_all(&self) {
        let text = self.monitor.copy_text();
        if let Err(e) = crate::tasks::copy_text(&text) {
            log::warn!("copying the network monitor events failed: {e:#}");
        }
    }

    /// `ClearLogAsync`: the list is cleared once the file is.
    fn clear_log(&mut self, cx: &mut Context<Self>) {
        match self.log.clear() {
            Ok(()) => {
                self.monitor.clear_events();
                self.selected_event = None;
                cx.notify();
            }
            Err(e) => log::warn!("clearing the network monitor event log failed: {e:#}"),
        }
    }

    /// `OpenLogFile`.
    fn open_log(&self) {
        let Some(path) = self.log.path() else { return };
        match self.log.ensure_exists() {
            Ok(()) => sharex_core::shell::open_path(path),
            Err(e) => log::warn!("creating the network monitor event log failed: {e:#}"),
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A scroll bar's open menu (on the open list's bar) closes on Escape itself.
        if e.keystroke.key == "escape" && !sharex_ui::flyout::has_focus(window) && self.open_combo.take().is_some() {
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn toggle_combo(&mut self, combo: Combo, cx: &mut Context<Self>) {
        self.open_combo = if self.open_combo == Some(combo) { None } else { Some(combo) };
        cx.notify();
    }

    /// A `ComboBox` (MinHeight 40, padding 8,6, which puts the text 8 from the outer edge) at `width`, its item a
    /// normal weight `TextBlock`, Fluent's 12x6 chevron 10 from the right edge, and its list below when open.
    #[allow(clippy::too_many_arguments)]
    fn combo(&self, combo: Combo, width: f32, items: Vec<SharedString>, selected: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open_combo == Some(combo);
        let id = match combo {
            Combo::Target => "nm-target",
            Combo::Interval => "nm-interval",
            Combo::Range => "nm-range",
        };
        let text = items.get(selected).cloned().unwrap_or_default();
        let hover = hsla(p.control_background_hover);
        let select = {
            let entity = cx.entity().downgrade();
            std::rc::Rc::new(move |index: usize, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |this, cx| {
                    match combo {
                        Combo::Target => this.target = index,
                        Combo::Interval => this.interval = index,
                        Combo::Range => {
                            this.range = TimeRange::ALL[index];
                            // `OnSelectedTimeRangeChanged`.
                            this.measure();
                        }
                    }
                    this.open_combo = None;
                    cx.notify();
                });
            })
        };
        let set_open = sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.open_combo = Some(combo);
            } else if this.open_combo == Some(combo) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = div()
            .id(id)
            .w(px(width))
            .h(px(40.0))
            .pl(px(7.0))
            .pr(px(5.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .when(!open, |d| d.hover(move |s| s.bg(hover)))
            .cursor_pointer()
            .font_weight(FontWeight::NORMAL)
            .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().child(text))
            .child(icon(i::CHEVRON_DOWN, 20.0, p.text))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_combo(combo, cx)));
        // Named after the label in front of it (D034).
        let name = tr(match combo {
            Combo::Target => t::NetworkMonitorWindow_Target,
            Combo::Interval => t::NetworkMonitorWindow_Check_every,
            Combo::Range => t::NetworkMonitorWindow_Range,
        });
        let trigger = sharex_ui::a11y::name(combo::keyboard(trigger, &nav, keys, p, window, cx), name);
        let list_keys = nav.read(cx).list();
        div()
            .relative()
            .w(px(width))
            .child(trigger)
            .when(open, |d| {
                // The reference's `ItemTemplate`s set `FontWeight="Normal"`.
                let list = sharex_ui::form::combo_list_weighted((id, 1usize), items, selected, width, list_keys, FontWeight::NORMAL, p,move |i, w, cx| select(i, w, cx));
                sharex_ui::combo::with_drop_down(d, list, 2)
            })
            .into_any_element()
    }

    /// The top `tool-panel`: the status dot and line, Target, Check every, and Start or Pause.
    fn header(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dot_color = match self.monitor.connected() {
            Some(true) => p.status_success,
            Some(false) => p.status_error,
            None => p.text_secondary,
        };
        let opacity = match self.ping_started.map(|s| s.elapsed()) {
            Some(elapsed) if elapsed < nm::PING_ANIMATION => {
                window.request_animation_frame();
                ping_opacity(elapsed.as_secs_f32() / nm::PING_ANIMATION.as_secs_f32())
            }
            _ => 1.0,
        };
        let status = match self.monitor.status() {
            Status::Checking => tr(t::NetworkMonitorViewModel_Checking),
            Status::Paused => tr(t::NetworkMonitorViewModel_Paused),
            Status::Connected => tr(t::NetworkMonitorViewModel_Connected),
            Status::Disconnected => tr(t::NetworkMonitorViewModel_Disconnected),
        };
        let targets: Vec<SharedString> =
            TARGETS.iter().map(|t| SharedString::from(t.name.unwrap_or_else(|| tr(t::NetworkMonitorViewModel_Automatic_recommended)))).collect();
        let intervals: Vec<SharedString> = INTERVALS.iter().map(|i| SharedString::from(tr(sharex_l10n::video_editor::SecondsShort).replace("{0}", &i.as_secs().to_string()))).collect();
        let running = self.monitoring.is_some();
        let (button_icon, button_label) =
            if running { (i::PAUSE, tr(t::NetworkMonitorWindow_Pause)) } else { (i::PLAY, tr(t::NetworkMonitorWindow_Start)) };
        panel(p)
            .p(px(12.0))
            .flex()
            .items_end()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .self_center()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(div().ml(px(8.0)).mr(px(6.0)).size(px(11.0)).rounded(px(6.0)).bg(hsla(dot_color)).opacity(opacity))
                    .child(div().text_size(px(18.0)).line_height(line(18.0)).font_weight(FontWeight::SEMIBOLD).child(status)),
            )
            .child(labelled(tr(t::NetworkMonitorWindow_Target), self.combo(Combo::Target, 235.0, targets, self.target, p, window, cx), p))
            .child(labelled(tr(t::NetworkMonitorWindow_Check_every), self.combo(Combo::Interval, 78.0, intervals, self.interval, p, window, cx), p))
            .child(icon_button("nm-start-pause", button_icon, button_label, true, p).on_click(cx.listener(move |this, _, window, cx| {
                if running {
                    this.pause(cx);
                } else {
                    this.start(window, cx);
                }
            })))
    }

    /// The four `metric-card`s.
    fn cards(&self, p: &Palette) -> impl IntoElement + use<> {
        let summary = self.summary;
        let ms = |v: Option<f64>| v.map_or_else(|| "—".to_string(), milliseconds);
        let value_line = line(21.0);
        div()
            .flex()
            .gap(px(10.0))
            .child(metric_card(tr(t::NetworkMonitorWindow_Current_latency), ms(self.monitor.current_latency()), value_line, p))
            .child(metric_card(tr(t::NetworkMonitorWindow_Average_latency), ms(summary.average_latency_ms), value_line, p))
            .child(metric_card(
                tr(t::NetworkMonitorWindow_Availability),
                summary.availability.map_or_else(|| "—".to_string(), |v| tr(t::NetworkMonitorViewModel_Percentage).replace("{0:0.0}", &locale::decimal(v, 1))),
                value_line,
                p,
            ))
            .child(metric_card(tr(t::NetworkMonitorWindow_Disconnects), locale::number(self.monitor.disconnects() as i64), value_line, p))
    }

    /// The Latency history panel: its heading with the Range combo box, and the chart.
    fn history(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ranges: Vec<SharedString> = TimeRange::ALL
            .iter()
            .map(|r| {
                SharedString::from(tr(match r {
                    TimeRange::Last5Minutes => t::NetworkMonitorViewModel_Last_5_minutes,
                    TimeRange::Last15Minutes => t::NetworkMonitorViewModel_Last_15_minutes,
                    TimeRange::LastHour => t::NetworkMonitorViewModel_Last_hour,
                    TimeRange::Last6Hours => t::NetworkMonitorViewModel_Last_6_hours,
                    TimeRange::Session => t::NetworkMonitorViewModel_Session,
                }))
            })
            .collect();
        let selected = TimeRange::ALL.iter().position(|r| *r == self.range).unwrap_or(0);
        let chart = self.chart.clone();
        let family = Theme::get(cx).font_family;
        grow(panel(p), 1.0)
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .mx(px(12.0))
                    .my(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(section_heading(i::LINE_CHART, tr(t::NetworkMonitorWindow_Latency_history), line(15.0), p))
                    .child(metric_label(tr(t::NetworkMonitorWindow_Range), p))
                    .child(self.combo(Combo::Range, 150.0, ranges, selected, p, window, cx)),
            )
            .child(
                canvas(|_, _, _| (), move |bounds, _, window, cx| paint_chart(chart.as_ref().as_ref(), bounds, family, window, cx))
                    .mx(px(10.0))
                    .mb(px(10.0))
                    .flex_1()
                    .min_h_0(),
            )
    }

    /// The Connection events panel: Copy all, Clear log and Open log, the column headings and the list.
    fn events(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let has_events = !self.monitor.events().is_empty();
        let can_open = self.log.path().is_some();
        let rows: Vec<nm::Event> = self.monitor.events().iter().copied().collect();
        let selected = self.selected_event;
        let event_count = rows.len();
        let entity = cx.entity().downgrade();
        let lp = p.clone();
        let list = uniform_list("nm-events", rows.len(), move |range, _, _| {
            let p = &lp;
            range
                .map(|n| {
                    let nm::Event { timestamp, connected } = rows[n];
                    let time = locale::date_time(&timestamp.naive_local());
                    let is_selected = selected == Some(n);
                    let status_color = if is_selected {
                        p.accent_foreground
                    } else if connected {
                        p.status_success
                    } else {
                        p.status_error
                    };
                    let entity = entity.clone();
                    let hover = hsla(p.control_background_hover);
                    event_a11y(&time, connected, n, is_selected)
                        .apply(div().id(("nm-event", n)))
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .scaled_border_b(1.0)
                        .border_color(hsla(p.border))
                        .flex()
                        .gap(px(12.0))
                        .when(is_selected, |d| d.bg(accent_gradient(p)))
                        .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                        .child(
                            div()
                                .w(px(165.0))
                                .flex_none()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                                .child(time.clone()),
                        )
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(status_color)).child(tr(if connected {
                            t::NetworkMonitorViewModel_Connected
                        } else {
                            t::NetworkMonitorViewModel_Disconnected
                        })))
                        .on_click(move |_, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.selected_event = Some(n);
                                cx.notify();
                            });
                        })
                })
                .collect()
        })
        .track_scroll(&self.events_scroll)
        .size_full();
        let list = sharex_ui::scroll_bar::reserve(list, &self.events_scroll, cx);
        grow(panel(p), 1.15)
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .mx(px(12.0))
                    .my(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(section_heading(i::LIST_RESTART, tr(t::NetworkMonitorWindow_Connection_events), line(15.0), p))
                    .child(icon_button("nm-copy-all", i::COPY, tr(t::NetworkMonitorWindow_Copy_all), has_events, p).when(has_events, |d| {
                        d.on_click(cx.listener(|this, _, _, _| this.copy_all()))
                    }))
                    .child(icon_button("nm-clear-log", i::TRASH, tr(t::NetworkMonitorWindow_Clear_log), has_events, p).when(has_events, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.clear_log(cx)))
                    }))
                    .child(icon_button("nm-open-log", i::FILE_TEXT, tr(t::NetworkMonitorWindow_Open_log), can_open, p).when(can_open, |d| {
                        d.on_click(cx.listener(|this, _, _, _| this.open_log()))
                    })),
            )
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .scaled_border_t(1.0)
                    .scaled_border_b(1.0)
                    .border_color(hsla(p.border))
                    .px(px(10.0))
                    .py(px(7.0))
                    .flex()
                    .gap(px(12.0))
                    .child(div().w(px(165.0)).flex_none().child(metric_label(tr(t::NetworkMonitorWindow_Date), p)))
                    .child(metric_label(tr(t::NetworkMonitorWindow_Status), p)),
            )
            .child(
                // The `ListBox`'s Fluent background (`SystemControlBackgroundChromeMediumLowBrush`: #2B2B2B dark, #F2F2F2
                // light), which is the palette's menu background in both themes.
                sharex_ui::a11y::list_box(div().id("nm-events-list"), event_count).flex_1().min_h_0().relative().bg(hsla(p.background_menu)).child(list).child(sharex_ui::scroll_bar::vertical(&self.events_scroll)).when(!has_events, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(7.0))
                            .child(icon(i::ACTIVITY, 34.0, p.text_secondary))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text_secondary))
                                    .child(tr(t::NetworkMonitorWindow_No_events)),
                            ),
                    )
                }),
            )
    }
}

/// The Avalonia keyframes of `Border.status-dot.pinging` over 0.6 s: opacity 1, 0.2 at 35%, 1 at 70% and after.
fn ping_opacity(progress: f32) -> f32 {
    match progress {
        p if p < 0.35 => 1.0 - 0.8 * p / 0.35,
        p if p < 0.7 => 0.2 + 0.8 * (p - 0.35) / 0.35,
        _ => 1.0,
    }
}

/// A `TextBlock` line of `size`: the font's line spacing, which Avalonia's layout rounds up to whole device pixels
/// (13px Segoe UI lines are 18 high at 100%, not 17.3; a 15px heading is 23 device pixels at 125%, not the 24 of 20
/// rounded first, #1116).
fn line(size: f32) -> Pixels {
    px(sharex_ui::form::text_block_line_scaled(size))
}

/// `{0:0} ms`.
fn milliseconds(value: f64) -> String {
    tr(t::NetworkMonitorViewModel_Milliseconds).replace("{0:0}", &locale::decimal(value, 0))
}

/// `TextBlock.metric-label`: normal weight, secondary text.
fn metric_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

/// A label above a control, 3 apart.
fn labelled(label: &'static str, control: AnyElement, p: &Palette) -> gpui::Div {
    div().flex().flex_col().gap(px(3.0)).child(metric_label(label, p)).child(control)
}

/// `Border.metric-card`: radius 6, padding 14,11, the label over the 21px SemiBold value.
fn metric_card(label: &'static str, value: String, value_line: Pixels, p: &Palette) -> gpui::Div {
    div()
        .flex_1()
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(6.0))
        .px(px(14.0))
        .py(px(11.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(metric_label(label, p))
        .child(div().text_size(px(21.0)).line_height(value_line).font_weight(FontWeight::SEMIBOLD).child(value))
}

/// The accent icon and a `TextBlock.section-heading` (15px), 8 apart, filling the row.
fn section_heading(icon_key: &'static str, text: &'static str, text_line: Pixels, p: &Palette) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        // The icon takes the window's 14px font size (the buttons' icons take their 13px).
        .child(sharex_ui::fields::icon_label_sized(
            14.0,
            f32::from(text_line),
            8.0,
            |size| icon(icon_key, size, p.accent_icon),
            div().text_size(px(15.0)).line_height(text_line).text_color(hsla(p.text)).child(text),
        ))
}

/// A `Button` (height 40, padding 10,6, 13px normal) with an icon and its label 7 apart.
fn icon_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .h(px(40.0))
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest))
        .when(enabled, |d| d.cursor_pointer())
        .child(sharex_ui::fields::icon_label(7.0, |size| sharex_ui::controls::button_icon(icon_key, size, false, enabled, p), sharex_ui::rounded_text::rounded_text(label)))
}

/// `NetworkMonitorChart.Render`. Its colours are fixed, not the theme's.
fn paint_chart(chart: Option<&nm::Chart>, bounds: Bounds<Pixels>, family: &'static str, window: &mut Window, cx: &mut App) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if width < 120.0 || height < 80.0 {
        return;
    }
    let text = hsla(Rgba8::rgb(0x8E949E));
    let grid = hsla(Rgba8::argb(0x378E949E));
    let success = hsla(Rgba8::rgb(0x30BB6C));
    let failure = hsla(Rgba8::rgb(0xEB4E4E));
    let o = bounds.origin;
    let (left, top, plot_w, plot_h) = (52.0, 12.0, (width - 64.0).max(1.0), (height - 42.0).max(1.0));
    let (right, bottom) = (left + plot_w, top + plot_h);
    let at = |x: f32, y: f32| o + point(px(x), px(y));

    let Some(chart) = chart else {
        let empty = tr(t::NetworkMonitorWindow_No_samples);
        let w = measure_text(empty, 12.0, family, window);
        paint_text(empty, at(left + plot_w / 2.0 - w / 2.0, top + plot_h / 2.0 - 8.0), 12.0, text, family, window, cx);
        return;
    };

    for index in 0..=4 {
        let ratio = index as f32 / 4.0;
        let y = bottom - plot_h * ratio;
        window.paint_quad(gpui::fill(Bounds::new(at(left, y - 0.5), size(px(plot_w), px(1.0))), grid));
        paint_text(&milliseconds(chart.max_latency_ms * f64::from(ratio)), at(2.0, y - 7.0), 11.0, text, family, window, cx);
    }

    let middle = chart.start + (chart.end - chart.start) / 2;
    for (time, x, align) in [(chart.start, left, 0.0), (middle, left + plot_w / 2.0, 0.5), (chart.end, right, 1.0)] {
        let label = locale::short_time(&time.naive_local());
        let w = measure_text(&label, 11.0, family, window);
        paint_text(&label, at(x - w * align, bottom + 8.0), 11.0, text, family, window, cx);
    }

    // Consecutive lines of one colour are stroked as one path.
    let points: Vec<(Point<Pixels>, bool)> = chart
        .points
        .iter()
        .map(|p| (at(left + plot_w * p.x as f32, bottom - plot_h * p.y as f32), p.success))
        .collect();
    let mut run: Vec<Point<Pixels>> = Vec::new();
    let mut run_ok = true;
    for pair in points.windows(2) {
        let ((a, a_ok), (b, b_ok)) = (pair[0], pair[1]);
        let ok = a_ok && b_ok;
        if !run.is_empty() && ok != run_ok {
            stroke(&run, if run_ok { success } else { failure }, window);
            run.clear();
        }
        if run.is_empty() {
            run.push(a);
            run_ok = ok;
        }
        run.push(b);
    }
    stroke(&run, if run_ok { success } else { failure }, window);
}

fn stroke(points: &[Point<Pixels>], color: Hsla, window: &mut Window) {
    let Some((first, rest)) = points.split_first() else { return };
    if rest.is_empty() {
        return;
    }
    let mut path = gpui::PathBuilder::stroke(px(2.0));
    path.move_to(*first);
    for point in rest {
        path.line_to(*point);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn text_run(text: &str, family: &'static str, color: Hsla) -> gpui::TextRun {
    gpui::TextRun { len: text.len(), font: sharex_ui::fonts::font(family), color, background_color: None, underline: None, strikethrough: None }
}

fn paint_text(text: &str, origin: Point<Pixels>, size: f32, color: Hsla, family: &'static str, window: &mut Window, cx: &mut App) {
    let run = text_run(text, family, color);
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None);
    let _ = line.paint(origin, px(size * 1.33), TextAlign::Left, None, window, cx);
}

fn measure_text(text: &str, size: f32, family: &'static str, window: &mut Window) -> f32 {
    let run = text_run(text, family, gpui::black());
    f32::from(window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None).width)
}

/// A `factor*` row of the window's grid: the panels share the height left in that proportion.
fn grow(mut panel: gpui::Div, factor: f32) -> gpui::Div {
    panel.style().flex_grow = Some(factor);
    panel.style().flex_basis = Some(gpui::Length::Definite(px(0.0).into()));
    panel
}

impl Render for NetworkMonitorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        div()
            .id("network-monitor-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .capture_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(line(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(
                // Margin 16; rows Auto, Auto, * and 1.15*, 12 apart.
                div()
                    .size_full()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(self.header(&p, window, cx))
                    .child(self.cards(&p))
                    .child(self.history(&p, window, cx))
                    .child(self.events(&p, cx)),
            )
    }
}

/// What a connection event reports to screen readers: an option named after its time, with its status read after it.
/// The C# items are named after their type (`NetworkMonitorEvent`), which tells nothing. No event
/// claims the focus: the list has no keyboard focus.
fn event_a11y(time: &str, connected: bool, index: usize, selected: bool) -> sharex_ui::a11y::OptionA11y {
    let status = tr(if connected { t::NetworkMonitorViewModel_Connected } else { t::NetworkMonitorViewModel_Disconnected });
    sharex_ui::a11y::OptionA11y::new(time.to_string(), index, selected, false).description(status)
}

#[cfg(test)]
mod tests {
    use super::{event_a11y, ping_opacity};

    #[test]
    fn an_event_is_named_after_its_time_with_its_status_after_it() {
        let a11y = event_a11y("26/11/2026 12:47:00", true, 3, true);
        assert_eq!(a11y.name.as_ref(), "26/11/2026 12:47:00");
        assert!(a11y.description.is_some());
        assert_ne!(a11y.description, event_a11y("26/11/2026 12:47:00", false, 3, true).description);
        assert_eq!((a11y.index, a11y.selected, a11y.focused), (3, true, false));
    }

    #[test]
    fn fades_the_dot_like_the_keyframes() {
        assert_eq!(ping_opacity(0.0), 1.0);
        assert!((ping_opacity(0.35) - 0.2).abs() < 1e-6);
        assert!((ping_opacity(0.525) - 0.6).abs() < 1e-6);
        assert_eq!(ping_opacity(0.7), 1.0);
        assert_eq!(ping_opacity(0.9), 1.0);
    }
}
