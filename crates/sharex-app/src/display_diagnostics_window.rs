//! The Display diagnostics window (`ShareX/Presentation/DisplayDiagnostics/DisplayDiagnosticsWindow.axaml`): the
//! monitors drawn where the system places them, and the plain text report to copy, save or refresh.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::display_diagnostics::{self as dd, GpuiDisplay, LayoutMonitor, LogicalRect, OtherMonitor, Rect, Report};
use crate::state::AppState;
use gpui::component::input::{Position, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Global, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, WindowHandle,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::path::PathBuf;
use std::time::Duration;

/// `StatusDuration`.
const STATUS_DURATION: Duration = Duration::from_secs(4);

/// The single open window (`DisplayDiagnosticsWindowIntegration._window`).
#[derive(Default)]
struct OpenWindow(Option<WindowHandle<DisplayDiagnosticsWindow>>);
impl Global for OpenWindow {}

/// `DisplayDiagnosticsWindowIntegration.Show`: opens the window, or brings the open one to the front.
pub fn show(cx: &mut App) {
    cx.default_global::<OpenWindow>();
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("display diagnostics", cx) else { return };
    // 900x740, MinWidth 640, MinHeight 540, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(900.0), px(740.0)), cx);
    let title = SharedString::from(tr(m::DisplayDiagnosticsWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(640.0), px(540.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        // Kept as the window opens, so that a second request finds it open.
        cx.global_mut::<OpenWindow>().0 = window.window_handle().downcast();
        window.set_window_title(&title);
        cx.new(|cx| DisplayDiagnosticsWindow::new(window, cx))
    });
    opening.detached(opened, "display diagnostics window", cx);
}

pub struct DisplayDiagnosticsWindow {
    report: Report,
    text: Entity<TextareaState>,
    status: SharedString,
    status_visible: bool,
    _status_timer: Option<Task<()>>,
    focus: FocusHandle,
}

impl DisplayDiagnosticsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false)));
        let this = Self {
            report: Report::default(),
            text,
            status: SharedString::default(),
            status_visible: false,
            _status_timer: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
        };
        // `Opened += RefreshReport`: after the window has its handle and scale.
        cx.defer_in(window, |this: &mut Self, window, cx| this.refresh(window, cx));
        this
    }

    /// `RefreshReport`.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, inputs) = gather(window, cx);
        let generated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z").to_string();
        let built = sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let system = crate::sys::display::collect(inputs);
            dd::build(&dd::Snapshot { generated, app, system })
        }));
        self.report = built.unwrap_or_else(|e| {
            let message = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            log::error!("display diagnostics failed: {message}");
            dd::failed(&message)
        });
        let report = self.report.text.clone();
        // `CaretIndex = 0`.
        self.text.set_text(report, window, cx);
        self.text.update(cx, |state, cx| state.set_cursor_position(Position::new(0, 0), window, cx));
        cx.notify();
    }

    /// `OnCopyClick`.
    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.report.text.is_empty() {
            return;
        }
        // `Clipboard.SetTextAsync`: GPUI's clipboard, which the app keeps owning on X11 and Wayland.
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.report.text.clone()));
        self.show_status(tr(m::DisplayDiagnosticsWindow_Copied).into(), cx);
    }

    /// `OnSaveClick`: saves the report where the user picks, as UTF-8 text.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.report.text.is_empty() {
            return;
        }
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
        let name = dd::suggested_file_name(&chrono::Local::now());
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &[sharex_ui::save_dialog::FileType::new(tr(m::DisplayDiagnosticsWindow_TextFile), &["txt"])], cx);
        let text = self.report.text.clone();
        cx.spawn_in(window, async move |this, cx| {
            let path: PathBuf = match receiver.await {
                Ok(Ok(Some(path))) => path,
                Ok(Err(e)) => {
                    let _ = this.update_in(cx, |_, window, cx| save_failed(&e.to_string(), window, cx));
                    return;
                }
                _ => return,
            };
            let result = sharex_ui::large_stack::spawn_fallible("diagnostics-save", move || write_report(path, &text)).await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(path) => {
                    let message = tr(m::DisplayDiagnosticsWindow_Saved0).replace("{0}", &path.to_string_lossy());
                    this.show_status(message.into(), cx);
                }
                Err(e) => save_failed(&e.to_string(), window, cx),
            });
        })
        .detach();
    }

    /// `ShowStatus`: shown for four seconds, restarted by every new message.
    fn show_status(&mut self, message: SharedString, cx: &mut Context<Self>) {
        self.status = message;
        self.status_visible = true;
        cx.notify();
        self._status_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_DURATION).await;
            let _ = this.update(cx, |this, cx| {
                this.status_visible = false;
                cx.notify();
            });
        }));
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A scroll bar's open menu closes on Escape itself.
        if e.keystroke.key == "escape" && !sharex_ui::flyout::has_focus(window) {
            window.remove_window();
            cx.stop_propagation();
        }
    }

    /// `Border.tool-panel.docked-top-toolbar`: Copy to clipboard and Save as on the left, Refresh on the right.
    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = crate::debug_log_window::compact_button;
        div()
            .docked_top_toolbar(p)
            .flex()
            .gap(px(6.0))
            .child(
                button("copy", i::CLIPBOARD_COPY, tr(m::DisplayDiagnosticsWindow_CopyToClipboard), true, p)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                button("save-as", i::SAVE_AS, tr(m::DisplayDiagnosticsWindow_SaveAs), true, p)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(div().flex_1())
            .child(
                button("refresh", i::REFRESH, tr(m::DisplayDiagnosticsWindow_Refresh), true, p)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
    }

    /// The `tool-panel` with the heading, the layout view and its legend (padding 16,14, rows 10 apart).
    fn layout_panel(&self, width: f32, theme: &Theme, window: &mut Window) -> impl IntoElement + use<> {
        let p = &theme.palette;
        div()
            .px(px(16.0))
            .py(px(14.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(div().mt(px(1.0)).child(icon(i::MONITOR, 20.0, p.accent_icon)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            // `TextBlock.section-heading`. Avalonia rounds the lines up to whole pixels: 15px to 20, 13px to 18.
                            .child(div().text_size(px(15.0)).line_height(px(20.0)).text_color(hsla(p.text)).child(tr(m::DisplayDiagnosticsWindow_DisplayLayout)))
                            .child(div().line_height(px(18.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::DisplayDiagnosticsWindow_Description)))),
                    ),
            )
            .child(layout_view(&self.report.monitors, self.report.cursor, width, theme, window))
            .child(legend(p))
    }
}

/// `File.WriteAllTextAsync` on the picked path, with `DefaultExtension = "txt"` added to a new file without one. The
/// `.txt` file, and a picked file that did not exist, are only ever created, never replaced, as the dialog did not ask
/// about them.
fn write_report(path: PathBuf, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write as _;
    let create = |path: PathBuf| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        file.write_all(text.as_bytes()).map(|()| path)
    };
    if path.extension().is_none() && !path.exists() {
        return match create(path.with_extension("txt")) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => create(path),
            result => result,
        };
    }
    std::fs::write(&path, text).map(|()| path)
}

/// The error message box when saving fails (`MessageBox.Show(this, ex.Message, Title, OK, Error)`).
fn save_failed(message: &str, window: &mut Window, cx: &mut App) {
    log::warn!("saving the display diagnostics report failed: {message}");
    crate::message_box::show(save_failed_box(message), Some(window), |_, _, _| {}, cx);
}

fn save_failed_box(message: &str) -> crate::message_box::MessageBox {
    use crate::message_box::{Buttons, Icon, MessageBox};
    MessageBox::new(message, tr(m::DisplayDiagnosticsWindow_Title), Buttons::Ok).icon(Icon::Error)
}

/// What the report needs from the app and GPUI.
fn gather(window: &Window, cx: &App) -> (dd::AppInfo, crate::sys::display::Inputs) {
    let state = AppState::get(cx);
    let task = state.default_task_settings();
    let app = dd::AppInfo {
        version: dd::version_text(&crate::main_window::title_for(state.paths.portable)),
        build: crate::main_window::build_name().into(),
        elevated: crate::sys::display::is_elevated(),
        gpui_kit: dd::GPUI_KIT_VERSION.into(),
        process_architecture: dd::architecture_name(std::env::consts::ARCH),
        language: crate::language_code(state.config.language),
    };

    let displays = cx.displays();
    let primary = cx.primary_display().map(|d| d.id());
    let logical = |b: gpui::Bounds<Pixels>| LogicalRect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
    };
    let gpui_displays: Vec<GpuiDisplay> =
        displays.iter().map(|d| GpuiDisplay { id: u64::from(d.id()), bounds: logical(d.bounds()), working_area: logical(d.visible_bounds()) }).collect();
    let gpui_primary = displays.iter().position(|d| Some(d.id()) == primary);

    let captured = sharex_capture::monitors().unwrap_or_else(|e| {
        log::warn!("listing monitors for display diagnostics failed: {e:#}");
        Vec::new()
    });
    let capture_bounds = dd::combine(captured.iter().map(|m| Rect::new(m.bounds.x, m.bounds.y, m.bounds.width as i32, m.bounds.height as i32)));
    let capture_monitors = other_monitors(&captured, &gpui_displays);

    let capture = task.capture();
    let general = task.general();
    let settings = dd::CaptureSettings {
        show_cursor: capture.show_cursor,
        capture_transparent: capture.capture_transparent,
        hdr_color_correction: capture.hdr_screenshot_color_correction,
        active_monitor_mode: capture.region_capture_options.active_monitor_mode,
        detect_windows: capture.region_capture_options.detect_windows,
        detect_controls: capture.region_capture_options.detect_controls,
        show_magnifier: capture.region_capture_options.show_magnifier,
        screen_record_use_native: capture.screen_record_use_native,
        // The source a recording uses here: the default config's gdigrab is x11grab on X11, for example.
        ffmpeg_video_source: sharex_record::ffmpeg::effective_video_source(
            sharex_record::ffmpeg::CapturePlatform::current(),
            &capture.ffmpeg_options.video_source,
        )
        .to_string(),
        toast_monitor: general.toast_window_monitor.name().to_string(),
        toast_monitor_device_name: general.toast_window_monitor_device_name,
    };

    let inputs = crate::sys::display::Inputs {
        window: crate::platform::native_handle(window),
        scale_factor: window.scale_factor(),
        gpui_displays,
        gpui_primary,
        capture_monitors,
        capture_bounds,
        capture: Some(settings),
    };
    (app, inputs)
}

/// The monitors ShareX captures, with the working area of the GPUI display each one is, in capture pixels.
pub fn other_monitors(monitors: &[sharex_capture::MonitorInfo], displays: &[GpuiDisplay]) -> Vec<OtherMonitor> {
    let bounds: Vec<gpui::Bounds<Pixels>> = displays
        .iter()
        .map(|d| gpui::Bounds::new(gpui::point(px(d.bounds.x), px(d.bounds.y)), gpui::size(px(d.bounds.width), px(d.bounds.height))))
        .collect();
    monitors
        .iter()
        .map(|m| {
            let rect = Rect::new(m.bounds.x, m.bounds.y, m.bounds.width as i32, m.bounds.height as i32);
            let ids: Vec<u64> = displays.iter().map(|d| d.id).collect();
            let working_area = crate::notification::display_by_id(m.id, &ids, crate::sys::DISPLAY_IDS_ARE_CAPTURE_IDS)
                .or_else(|| crate::notification::match_display(m.logical, &bounds))
                .map(|i| &displays[i])
                .filter(|d| d.bounds.width > 0.0 && d.bounds.height > 0.0)
                .map_or(rect, |d| {
                    let (kx, ky) = (rect.width as f32 / d.bounds.width, rect.height as f32 / d.bounds.height);
                    let w = &d.working_area;
                    Rect::new(
                        rect.x + ((w.x - d.bounds.x) * kx).round() as i32,
                        rect.y + ((w.y - d.bounds.y) * ky).round() as i32,
                        (w.width * kx).round() as i32,
                        (w.height * ky).round() as i32,
                    )
                });
            OtherMonitor {
                name: m.name.clone(),
                primary: m.primary,
                bounds: rect,
                working_area,
                scale_percent: (m.scale_factor * 100.0).round() as i32,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The layout view (`MonitorLayoutView`)

const LAYOUT_HEIGHT: f32 = 200.0;
const LAYOUT_PADDING: f32 = 8.0;
const MONITOR_GAP: f32 = 3.0;
const CORNER_RADIUS: f32 = 6.0;
const MINIMUM_STRIP: f32 = 4.0;

/// A rectangle in view pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ViewRect {
    fn deflate(&self, by: f32) -> ViewRect {
        ViewRect { x: self.x + by, y: self.y + by, width: self.width - 2.0 * by, height: self.height - 2.0 * by }
    }

    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// Which edge of a monitor a reserved strip is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Top,
    Right,
    Bottom,
}

/// A monitor placed in the view.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedMonitor {
    /// The monitor's index in the list placed.
    pub index: usize,
    pub area: ViewRect,
    pub radius: f32,
    pub strips: Vec<(Edge, ViewRect)>,
}

/// `Render`: places the monitors where the system has them, scaled to fit the view with its padding, and the
/// cursor when it is on the desktop.
pub fn place(monitors: &[LayoutMonitor], cursor: Option<(i32, i32)>, width: f32, height: f32) -> (Vec<PlacedMonitor>, Option<(f32, f32)>) {
    if monitors.is_empty() || width <= 2.0 * LAYOUT_PADDING || height <= 2.0 * LAYOUT_PADDING {
        return (Vec::new(), None);
    }
    let desktop = dd::combine(monitors.iter().map(|m| m.bounds));
    if desktop.width <= 0 || desktop.height <= 0 {
        return (Vec::new(), None);
    }
    let scale = ((width - 2.0 * LAYOUT_PADDING) / desktop.width as f32).min((height - 2.0 * LAYOUT_PADDING) / desktop.height as f32);
    let offset_x = (width - desktop.width as f32 * scale) / 2.0;
    let offset_y = (height - desktop.height as f32 * scale) / 2.0;
    let to_view = |r: &Rect| ViewRect {
        x: offset_x + (r.x - desktop.x) as f32 * scale,
        y: offset_y + (r.y - desktop.y) as f32 * scale,
        width: r.width as f32 * scale,
        height: r.height as f32 * scale,
    };

    let placed = monitors
        .iter()
        .enumerate()
        .filter_map(|(index, m)| {
            let area = to_view(&m.bounds).deflate(MONITOR_GAP / 2.0);
            if area.width <= 0.0 || area.height <= 0.0 {
                return None;
            }
            let radius = CORNER_RADIUS.min(area.width.min(area.height) / 4.0);
            Some(PlacedMonitor { index, area, radius, strips: reserved_strips(&area, &to_view(&m.working_area)) })
        })
        .collect();
    let cursor = cursor
        .filter(|(x, y)| desktop.contains(*x, *y))
        .map(|(x, y)| (offset_x + (x - desktop.x) as f32 * scale, offset_y + (y - desktop.y) as f32 * scale));
    (placed, cursor)
}

/// `GetReservedStrips`: the parts outside the working area, at least `MinimumStrip` thick to stay visible.
fn reserved_strips(area: &ViewRect, work: &ViewRect) -> Vec<(Edge, ViewRect)> {
    let thickness = |size: f32| size.max(MINIMUM_STRIP);
    let mut strips = Vec::new();
    if work.x > area.x {
        strips.push((Edge::Left, ViewRect { width: thickness(work.x - area.x), ..*area }));
    }
    if work.y > area.y {
        strips.push((Edge::Top, ViewRect { height: thickness(work.y - area.y), ..*area }));
    }
    if work.right() < area.right() {
        let size = thickness(area.right() - work.right());
        strips.push((Edge::Right, ViewRect { x: area.right() - size, width: size, ..*area }));
    }
    if work.bottom() < area.bottom() {
        let size = thickness(area.bottom() - work.bottom());
        strips.push((Edge::Bottom, ViewRect { y: area.bottom() - size, height: size, ..*area }));
    }
    strips
}

fn with_alpha(color: Hsla, opacity: f32) -> Hsla {
    Hsla { a: color.a * opacity, ..color }
}

fn absolute(r: &ViewRect) -> gpui::Div {
    div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.width)).h(px(r.height))
}

/// A reserved strip inside a monitor whose corners are rounded by `radius`: it takes the rounding of the corners it
/// touches.
fn strip(edge: Edge, r: &ViewRect, radius: f32, color: Hsla) -> gpui::Div {
    let d = absolute(r).bg(color);
    match edge {
        Edge::Left => d.rounded_tl(px(radius)).rounded_bl(px(radius)),
        Edge::Top => d.rounded_tl(px(radius)).rounded_tr(px(radius)),
        Edge::Right => d.rounded_tr(px(radius)).rounded_br(px(radius)),
        Edge::Bottom => d.rounded_bl(px(radius)).rounded_br(px(radius)),
    }
}

fn layout_view(monitors: &[LayoutMonitor], cursor: Option<(i32, i32)>, width: f32, theme: &Theme, window: &mut Window) -> AnyElement {
    let p = &theme.palette;
    let (placed, cursor_at) = place(monitors, cursor, width, LAYOUT_HEIGHT);
    // The theme's panel and control colours are close together, so monitors are drawn in the hover shade and their
    // outlines and reserved strips are tints of the text colour.
    let background = hsla(p.control_background_hover);
    let border = with_alpha(hsla(p.text), 0.28);
    let reserved = with_alpha(hsla(p.text), 0.3);

    let mut view = div().relative().w_full().h(px(LAYOUT_HEIGHT));
    for place in &placed {
        let monitor = &monitors[place.index];
        let area = place.area;
        let local = ViewRect { x: 0.0, y: 0.0, ..area };
        let shape = if monitor.primary {
            // The 2px accent outline: the gradient behind the monitor's fill, inset by the outline's width.
            let inner = local.deflate(2.0);
            let radius = (place.radius - 2.0).max(0.0);
            let mut fill = absolute(&inner).rounded(px(radius)).bg(background);
            // The outline is drawn over the strips in ShareX, so only their part inside it shows.
            for (edge, s) in &place.strips {
                let (l, t) = ((s.x - area.x).max(2.0), (s.y - area.y).max(2.0));
                let (r, b) = ((s.right() - area.x).min(area.width - 2.0), (s.bottom() - area.y).min(area.height - 2.0));
                if r > l && b > t {
                    let s = ViewRect { x: l - 2.0, y: t - 2.0, width: r - l, height: b - t };
                    fill = fill.child(strip(*edge, &s, radius, reserved));
                }
            }
            absolute(&area).rounded(px(place.radius)).bg(accent_gradient(p)).child(fill)
        } else {
            let mut shape = absolute(&area).rounded(px(place.radius)).bg(background);
            for (edge, s) in &place.strips {
                let s = ViewRect { x: s.x - area.x, y: s.y - area.y, ..*s };
                shape = shape.child(strip(*edge, &s, place.radius, reserved));
            }
            shape.child(absolute(&local).rounded(px(place.radius)).scaled_border(1.0).border_color(border))
        };
        view = view.child(shape.children(labels(monitor, &area, theme, window)));
    }
    if let Some((x, y)) = cursor_at {
        // `DrawEllipse(accent, Pen(panel, 2), center, 4, 4)`.
        view = view.child(
            div()
                .absolute()
                .left(px(x - 5.0))
                .top(px(y - 5.0))
                .size(px(10.0))
                .rounded_full()
                .bg(hsla(p.background_panel))
                .child(div().absolute().left(px(2.0)).top(px(2.0)).size(px(6.0)).rounded_full().bg(accent_gradient(p))),
        );
    }
    view.into_any_element()
}

/// `DrawLabels`: the monitor's number, and its resolution and scale below it when they fit.
fn labels(monitor: &LayoutMonitor, area: &ViewRect, theme: &Theme, window: &mut Window) -> Vec<AnyElement> {
    let p = &theme.palette;
    let number_size = (area.width.min(area.height) * 0.28).clamp(11.0, 30.0);
    let number = monitor.number.to_string();
    let caption = format!("{} × {}  ·  {}%", monitor.bounds.width, monitor.bounds.height, monitor.scale_percent);
    let measure = |text: &str, size: f32, weight: FontWeight| {
        let font = gpui::Font { weight, ..sharex_ui::fonts::font(theme.font_family) };
        let run = gpui::TextRun { len: text.len(), font, color: hsla(p.text), background_color: None, underline: None, strikethrough: None };
        let width = f32::from(window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None).width);
        (width, size * theme.line_height)
    };
    let (number_w, number_h) = measure(&number, number_size, FontWeight::SEMIBOLD);
    let (caption_w, caption_h) = measure(&caption, 11.0, FontWeight::NORMAL);
    let show_caption = caption_w + 12.0 <= area.width && number_h + caption_h + 8.0 <= area.height;
    let total = number_h + if show_caption { caption_h + 2.0 } else { 0.0 };
    let top = area.height / 2.0 - total / 2.0;

    let mut out = Vec::new();
    let text = |content: String, x: f32, y: f32, w: f32, h: f32, size: f32, weight: FontWeight, color| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w + 1.0))
            .h(px(h))
            .whitespace_nowrap()
            .text_size(px(size))
            .line_height(px(h))
            .font_weight(weight)
            .text_color(hsla(color))
            .child(content)
            .into_any_element()
    };
    if number_w <= area.width && number_h <= area.height {
        out.push(text(number, area.width / 2.0 - number_w / 2.0, top, number_w, number_h, number_size, FontWeight::SEMIBOLD, p.text));
    }
    if show_caption {
        out.push(text(caption, area.width / 2.0 - caption_w / 2.0, top + number_h + 2.0, caption_w, caption_h, 11.0, FontWeight::NORMAL, p.text_secondary));
    }
    out
}

/// The legend below the layout view: primary monitor, taskbar or app bar, mouse cursor (18 apart, centred).
fn legend(p: &Palette) -> impl IntoElement + use<> {
    // `TextBlock.legend`: normal weight, 12px, the secondary colour.
    let item = |swatch: AnyElement, label: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(swatch)
            .child(div().font_weight(FontWeight::NORMAL).text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(label))
    };
    let background = hsla(p.control_background_hover);
    let primary = div()
        .w(px(16.0))
        .h(px(11.0))
        .rounded(px(2.0))
        .bg(accent_gradient(p))
        .p(px(2.0))
        .child(div().size_full().bg(background))
        .into_any_element();
    let reserved = div()
        .relative()
        .w(px(16.0))
        .h(px(11.0))
        .rounded(px(2.0))
        .bg(background)
        .child(div().absolute().left_0().bottom_0().w_full().h(px(3.0)).rounded_bl(px(2.0)).rounded_br(px(2.0)).bg(with_alpha(hsla(p.text), 0.3)))
        .child(div().absolute().inset_0().rounded(px(2.0)).scaled_border(1.0).border_color(with_alpha(hsla(p.text), 0.28)))
        .into_any_element();
    let cursor = div().size(px(8.0)).rounded_full().bg(accent_gradient(p)).into_any_element();
    div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap_x(px(18.0))
        .gap_y(px(4.0))
        .child(item(primary, tr(m::DisplayDiagnosticsWindow_PrimaryMonitor)))
        .child(item(reserved, tr(m::DisplayDiagnosticsWindow_ReservedArea)))
        .child(item(cursor, tr(m::DisplayDiagnosticsWindow_MouseCursor)))
}

impl Render for DisplayDiagnosticsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        // The layout view spans the window less its margins (12 each side), the panel's border and padding (1 and 16).
        let width = f32::from(window.viewport_size().width) - 24.0 - 2.0 - 32.0;
        div()
            .id("display-diagnostics-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .capture_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(
                // Margin 12,0,12,12; rows 8 apart.
                div()
                    .size_full()
                    .px(px(12.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.toolbar(&p, cx))
                    .child(self.layout_panel(width, &theme, window))
                    .child(
                        // `Border.tool-panel` (padding 1) around the read-only report (padding 9, no border).
                        div()
                            .id("display-diagnostics-report")
                            .flex_1()
                            .min_h_0()
                            .p(px(1.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .child(
                                // The extra-small textarea pads its text 4 left and right, so 5 more makes ShareX's 9.
                                div()
                                    .size_full()
                                    .px(px(5.0))
                                    .py(px(9.0))
                                    .bg(hsla(p.control_background))
                                    .rounded(px(3.0))
                                    .text_font(crate::main_window::monospace_font())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text))
                                    .child(sharex_ui::text_menu::frame(true))
                                    .child(
                                        // Cascadia Mono 12 lines are 14 apart in ShareX.
                                        sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&self.text)
                                            .appearance(false)
                                            .readonly(true)
                                            .with_size(gpui::component::Size::XSmall)
                                            .text_size(px(12.0))
                                            .line_height(px(14.0))
                                            .h_full(), &self.text)),
                                    ),
                            ),
                    )
                    .child(
                        // `StatusPanel`: hidden (opacity 0) until there is something to say, keeping its row.
                        div()
                            .flex()
                            .items_center()
                            .line_height(px(sharex_ui::form::text_block_line_scaled(13.0)))
                            .when(!self.status_visible, |d| d.opacity(0.0))
                            // `ColumnDefinitions="Auto,*" ColumnSpacing="7"`: the icon's box and the spacing as a
                            // `StackPanel` lays them out. The icon sits in a `Grid` under the `Window`, not in a
                            // `Button`, so it takes the window's 14px font size (Fluent's `Window` style).
                            .child(sharex_ui::fields::icon_slot(14.0, sharex_ui::form::text_block_line_scaled(13.0), |size| icon(i::CIRCLE_CHECK, size, p.status_success)))
                            .child(div().flex_none().w(px(sharex_ui::fields::icon_spacing(14.0, 7.0))))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text_secondary))
                                    .child(if self.status.is_empty() { SharedString::from(" ") } else { self.status.clone() }),
                            ),
                    ),
            )
            // A message box over the window, where the system does not disable it: the window takes no clicks.
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_save_is_an_error_box_captioned_with_the_window_title() {
        use crate::message_box::{Buttons, Icon};
        let mb = save_failed_box("Access is denied.");
        assert_eq!((mb.text.as_str(), mb.caption.as_str(), mb.buttons, mb.icon), ("Access is denied.", tr(m::DisplayDiagnosticsWindow_Title), Buttons::Ok, Icon::Error));
    }

    fn monitor(number: i32, primary: bool, bounds: Rect, work: Rect) -> LayoutMonitor {
        LayoutMonitor { number, name: String::new(), primary, bounds, working_area: work, scale_percent: 100 }
    }

    #[test]
    fn monitors_are_scaled_to_fit_and_centred() {
        let monitors = [
            monitor(1, true, Rect::new(0, 0, 1920, 1080), Rect::new(0, 0, 1920, 1032)),
            monitor(2, false, Rect::new(1920, 0, 1920, 1080), Rect::new(1920, 0, 1920, 1080)),
        ];
        let (placed, cursor) = place(&monitors, Some((1920, 540)), 400.0, 200.0);
        // Desktop 3840x1080 in 384x184 (less 8 padding each side): limited by the width, scale 0.1, centred.
        assert_eq!(placed.len(), 2);
        let a = placed[0].area;
        assert!((a.x - 9.5).abs() < 1e-3 && (a.y - 47.5).abs() < 1e-3, "{a:?}");
        assert!((a.width - 189.0).abs() < 1e-3 && (a.height - 105.0).abs() < 1e-3, "{a:?}");
        assert_eq!(placed[0].radius, 6.0);
        assert!((placed[1].area.x - 201.5).abs() < 1e-3);
        // The 48px taskbar is 4.8px at this scale, 3.3px past the gap: drawn at the 4px minimum.
        assert_eq!(placed[0].strips.len(), 1);
        let (edge, s) = placed[0].strips[0];
        assert_eq!(edge, Edge::Bottom);
        assert_eq!(s.height, MINIMUM_STRIP);
        assert!((s.bottom() - a.bottom()).abs() < 1e-3);
        assert!(placed[1].strips.is_empty());
        let (cx, cy) = cursor.unwrap();
        assert!((cx - 200.0).abs() < 1e-3 && (cy - 100.0).abs() < 1e-3);
    }

    #[test]
    fn thin_strips_stay_visible_and_the_cursor_off_the_desktop_is_not_drawn() {
        let monitors = [monitor(1, true, Rect::new(0, 0, 3840, 2160), Rect::new(0, 4, 3840, 2156))];
        let (placed, cursor) = place(&monitors, Some((5000, 0)), 400.0, 200.0);
        assert_eq!(placed[0].strips.len(), 0, "a 4px inset is under the 1.5px gap at this scale");
        let monitors = [monitor(1, true, Rect::new(0, 0, 3840, 2160), Rect::new(0, 40, 3840, 2120))];
        let (placed, _) = place(&monitors, None, 400.0, 200.0);
        assert_eq!(placed[0].strips[0].0, Edge::Top);
        assert_eq!(placed[0].strips[0].1.height, MINIMUM_STRIP);
        assert!(cursor.is_none());
        assert_eq!(place(&[], None, 400.0, 200.0).0, Vec::new());
        assert_eq!(place(&monitors, None, 10.0, 200.0).0, Vec::new());
    }

    #[test]
    fn saving_adds_txt_only_to_a_new_file_and_never_replaces_one() {
        let dir = std::env::temp_dir().join(format!("sharex-dd-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(write_report(dir.join("a"), "1").unwrap(), dir.join("a.txt"));
        // `b.txt` exists and was not picked: the name is kept as picked.
        std::fs::write(dir.join("b.txt"), "keep").unwrap();
        assert_eq!(write_report(dir.join("b"), "2").unwrap(), dir.join("b"));
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "keep");
        // An existing file picked and confirmed is replaced.
        std::fs::write(dir.join("c"), "old").unwrap();
        assert_eq!(write_report(dir.join("c"), "3").unwrap(), dir.join("c"));
        assert_eq!(std::fs::read_to_string(dir.join("c")).unwrap(), "3");
        assert!(!dir.join("c.txt").exists());
        assert_eq!(write_report(dir.join("d.log"), "4").unwrap(), dir.join("d.log"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_monitor_too_small_to_draw_keeps_the_others_matched_to_their_monitors() {
        let monitors = [
            monitor(1, false, Rect::new(0, 0, 10, 10), Rect::new(0, 0, 10, 10)),
            monitor(2, true, Rect::new(10, 0, 3840, 2160), Rect::new(10, 0, 3840, 2160)),
        ];
        let (placed, _) = place(&monitors, None, 400.0, 200.0);
        assert_eq!(placed.iter().map(|p| p.index).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn captured_monitors_take_the_working_area_of_their_display() {
        let info = |x: i32, w: u32, scale: f32| sharex_capture::MonitorInfo { id: 0,
            name: format!("M{x}"),
            primary: x == 0,
            bounds: sharex_capture::PixelRect { x, y: 0, width: w, height: 1440 },
            scale_factor: scale,
            logical: (x as f32 / scale, 0.0, w as f32 / scale, 1440.0 / scale),
        };
        let display = |x: f32, w: f32, h: f32, top: f32| GpuiDisplay { id: 0,
            bounds: LogicalRect { x, y: 0.0, width: w, height: h },
            working_area: LogicalRect { x, y: top, width: w, height: h - top },
        };
        let monitors = other_monitors(&[info(0, 2560, 2.0), info(2560, 2560, 1.0)], &[display(0.0, 1280.0, 720.0, 16.0), display(2560.0, 2560.0, 1440.0, 0.0)]);
        assert_eq!(monitors[0].working_area, Rect::new(0, 32, 2560, 1408));
        assert_eq!(monitors[0].scale_percent, 200);
        assert!(monitors[0].primary);
        assert_eq!(monitors[1].working_area, Rect::new(2560, 0, 2560, 1440));
        // No matching display: the working area is the monitor.
        let alone = other_monitors(&[info(0, 1920, 1.0)], &[]);
        assert_eq!(alone[0].working_area, alone[0].bounds);
    }
}
