//! Ruler (`ShareX.Tools/Tools/Ruler/RulerWindow`, `RulerOverlayControl`): a transparent window over each monitor
//! that measures a frozen copy of the screen. The measuring itself is [`sharex_tools::ruler`]; this draws it and
//! passes it the mouse and keys.
//!
//! Hover measures the run of similar pixels through the pointer, a click keeps it, a drag keeps a rectangle snapped
//! to its content. The wheel changes the color tolerance, the middle button, Space, H and V the axis. Arrow keys move
//! the last measurement (Shift: 10 pixels), Delete clears, Ctrl+C copies the last measurement, a right click removes
//! the measurement under it or closes the ruler, as Escape does.

use gpui::{
    canvas, div, point, px, size, AnyWindowHandle, App, AppContext, BorderStyle, Bounds, ClipboardItem, Context,
    DispatchPhase, Entity, FocusHandle, FontWeight, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Render, ScrollDelta, ScrollEvent, SharedString, Styled, TextAlign, Window,
    WindowBackgroundAppearance, WindowHandle, WindowId,
};
use sharex_capture::MonitorInfo;
use sharex_region::overlay::{displays_are_x_screens, image_scale, layer_shell_unsupported, match_monitors, monitors_in_gpui_units, overlay_bounds, overlay_open_order, overlay_style, overlay_takes_keys, overlay_window_options, on_wayland, OverlayStyle};
use sharex_l10n::{tools as t, tr};
use sharex_theme::accent::{self, contrast_ratio};
use sharex_theme::Rgba8;
use sharex_tools::ruler::layout::{self, RectF};
use sharex_tools::ruler::{Axis, Measurement, MeasurementKind, Point, Rect, Ruler, ScreenPixels};
use sharex_ui::{hsla, Theme};
use std::collections::HashMap;
use std::time::Duration;

/// How long the tolerance label stays after the wheel stops (`_statusTimer`).
const STATUS_DURATION: Duration = Duration::from_millis(1400);
/// Pen widths, in device independent pixels.
const ACCENT_PEN: f32 = 2.0;
const SHADOW_PEN: f32 = 4.0;

struct RulerOverlay {
    ruler: Ruler,
    monitors: Vec<MonitorInfo>,
    geometry: Geometry,
    /// Which monitor each window covers.
    slots: HashMap<WindowId, (usize, AnyWindowHandle)>,
    focus: FocusHandle,
    status: Option<String>,
    status_generation: u64,
    closing: bool,
    /// Closes every window when the compositor closes one.
    close_watch: Option<gpui::Subscription>,
    /// A Wayland layer surface is in use: window points map to capture pixels through the window's real size.
    layer: bool,
    /// The keyboard the focused window took on X11, given back as the ruler closes.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
}

/// The colors a frame is drawn with.
#[derive(Clone, Copy)]
struct Colors {
    accent: Rgba8,
    /// `_shadowPen`: black or white, whichever contrasts more with the accent, at about half opacity.
    shadow: Rgba8,
    /// Label text: white or near black, whichever reads better on the accent.
    text: Rgba8,
}

impl Colors {
    fn new(accent: Rgba8) -> Self {
        let accent = Rgba8 { a: 255, ..accent };
        let halo = if contrast_ratio(accent, Rgba8::BLACK) >= contrast_ratio(accent, Rgba8::WHITE) { Rgba8::BLACK } else { Rgba8::WHITE };
        let (light, dark) = (accent::LIGHT_TEXT, accent::DARK_TEXT);
        let text = if contrast_ratio(light, accent) >= contrast_ratio(dark, accent) { light } else { dark };
        Self { accent, shadow: Rgba8 { a: 125, ..halo }, text }
    }
}

/// A label's text, shaped, and its capsule size in device independent pixels (`MeasureLabel`).
struct Label {
    line: gpui::ShapedLine,
    text_width: f32,
    text_height: f32,
    width: f32,
    height: f32,
}

fn shape_label(text: &str, color: Rgba8, window: &Window, theme: &Theme) -> Label {
    let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(theme.font_family) };
    let text = SharedString::from(text.to_string());
    let run = gpui::TextRun { len: text.len(), font, color: hsla(color), background_color: None, underline: None, strikethrough: None };
    let size = layout::LABEL_FONT_SIZE as f32;
    let line = window.text_system().shape_line(text, px(size), &[run], None);
    let text_width = f32::from(line.width);
    let text_height = size * theme.line_height;
    Label {
        line,
        text_width,
        text_height,
        width: text_width + 2.0 * layout::LABEL_HORIZONTAL_PADDING as f32,
        height: text_height + 2.0 * layout::LABEL_VERTICAL_PADDING as f32,
    }
}

/// Where things go on the desktop: the screen and each monitor's scale.
#[derive(Clone, Debug)]
struct Geometry {
    screen: RectF,
    monitors: Vec<(sharex_capture::PixelRect, f64)>,
}

impl Geometry {
    fn new(screen: Rect, monitors: &[MonitorInfo]) -> Self {
        Self { screen: RectF::from(screen), monitors: monitors.iter().map(|m| (m.bounds, m.pixels_per_point() as f64)).collect() }
    }

    /// The scale of the monitor a desktop point is on, for the sizes of what is drawn around it.
    fn scale_at(&self, x: f64, y: f64) -> f64 {
        let m = self.monitors.iter().find(|(b, _)| b.contains(x.floor() as i32, y.floor() as i32)).or(self.monitors.first());
        m.map_or(1.0, |(_, s)| *s)
    }

    fn measurement_scale(&self, m: &Measurement) -> f64 {
        let b = RectF::from(m.bounds);
        self.scale_at(b.x + b.width / 2.0, b.y + b.height / 2.0)
    }

    /// The label capsule of a measurement, in desktop pixels.
    fn label_bounds(&self, m: &Measurement, label: &Label) -> RectF {
        let scale = self.measurement_scale(m);
        let size = (label.width as f64 * scale, label.height as f64 * scale);
        layout::measurement_label_bounds(m, size, self.screen, scale)
    }
}

impl RulerOverlay {

    /// Capture pixels per window point in `window`, which covers `monitor`. A layer surface is sized by the compositor,
    /// so it is the real viewport that counts, as in Region Capture; elsewhere the monitor's own scale.
    fn window_scale(&self, window: &Window, monitor: usize) -> f32 {
        if self.layer { image_scale(window, self.monitors[monitor].bounds.width) } else { self.monitors[monitor].pixels_per_point() }
    }

    /// `ToScreen`: the desktop pixel under a window point.
    fn to_screen(&self, window: &Window, p: gpui::Point<Pixels>) -> Option<Point> {
        let (monitor, _) = self.slots.get(&window.window_handle().window_id())?;
        let m = self.monitors[*monitor].bounds;
        let s = self.window_scale(window, *monitor);
        Some(Point::new(m.x + (f32::from(p.x) * s + 0.001).floor() as i32, m.y + (f32::from(p.y) * s + 0.001).floor() as i32))
    }

    /// `HitTestMeasurement`: the newest measurement whose shape or label is under `p`.
    fn hit_test(&self, p: Point, window: &Window, cx: &App) -> Option<usize> {
        let theme = Theme::get(cx);
        self.ruler.measurements().iter().enumerate().rev().find_map(|(i, m)| {
            let label = shape_label(&m.text(), Rgba8::WHITE, window, theme);
            let g = &self.geometry;
            let bounds = layout::hit_bounds(m, g.label_bounds(m, &label), g.measurement_scale(m));
            bounds.contains(p.x as f64, p.y as f64).then_some(i)
        })
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        // Nothing left to watch: drop the subscription.
        self.close_watch.take();
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|(_, h)| *h).collect();
        let keyboard = self.keyboard.take();
        cx.defer(move |cx| {
            for h in handles {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            }
            if let Some(keyboard) = keyboard {
                keyboard.give_back();
            }
        });
    }

    fn show_status(&mut self, cx: &mut Context<Self>) {
        self.status = Some(tr(t::RulerOverlayControl_Tolerance).replace("{0}", &self.ruler.tolerance_percentage().to_string()));
        self.status_generation += 1;
        let generation = self.status_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_DURATION).await;
            let _ = this.update(cx, |this: &mut Self, cx| {
                if this.status_generation == generation {
                    this.status = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.to_screen(window, e.position) else { return };
        match e.button {
            MouseButton::Middle => self.ruler.middle_down(p),
            MouseButton::Left => {
                window.focus(&self.focus, cx);
                self.ruler.left_down(p);
            }
            _ => return,
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A press the system took away (`OnPointerCaptureLost`) ends without a release.
        if e.pressed_button != Some(MouseButton::Left) {
            self.ruler.cancel_press();
        }
        // With several monitors only the pointer's window should take the keys (OnDemand focus follows a click).
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if let Some(p) = self.to_screen(window, e.position) {
            if self.ruler.pointer_moved(p) || self.status.is_some() {
                cx.notify();
            }
        }
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.to_screen(window, e.position) else { return };
        match e.button {
            // On a measurement it goes, anywhere else the ruler closes (`OnWindowPointerReleased`).
            MouseButton::Right => match self.hit_test(p, window, cx) {
                Some(index) => self.ruler.remove(index),
                None => return self.close(cx),
            },
            MouseButton::Left => self.ruler.left_up(p),
            _ => return,
        }
        cx.notify();
    }

    fn on_scroll(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dy = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(l) | ScrollDelta::Pages(l) => l.y,
        };
        let Some(p) = self.to_screen(window, e.position) else { return };
        if dy == 0.0 {
            return;
        }
        self.ruler.wheel(p, if dy > 0.0 { 1 } else { -1 });
        self.show_status(cx);
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let amount = if k.modifiers.shift { 10 } else { 1 };
        match k.key.as_str() {
            "left" => self.ruler.nudge(-amount, 0),
            "right" => self.ruler.nudge(amount, 0),
            "up" => self.ruler.nudge(0, -amount),
            "down" => self.ruler.nudge(0, amount),
            "h" => self.ruler.set_axis(Axis::Horizontal),
            "v" => self.ruler.set_axis(Axis::Vertical),
            "space" => self.ruler.toggle_axis(),
            "delete" => self.ruler.clear(),
            "c" if sharex_ui::keys::ctrl_held(&k.modifiers) => {
                if let Some(text) = self.ruler.measurement_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            "escape" => return self.close(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// What one window draws in a frame.
struct Frame {
    measurements: Vec<Measurement>,
    hover: Option<Measurement>,
    drag: Option<Rect>,
    status: Option<(String, Point)>,
    /// The window's monitor, in desktop pixels, and the window's scale.
    monitor: sharex_capture::PixelRect,
    scale: f32,
    colors: Colors,
    geometry: Geometry,
}

impl Frame {
    /// A desktop position in window pixels.
    fn map(&self, x: f64, y: f64) -> gpui::Point<Pixels> {
        point(px(((x - self.monitor.x as f64) as f32) / self.scale), px(((y - self.monitor.y as f64) as f32) / self.scale))
    }

    fn map_rect(&self, r: RectF) -> Bounds<Pixels> {
        let a = self.map(r.x, r.y);
        let b = self.map(r.right(), r.bottom());
        Bounds::new(a, size(b.x - a.x, b.y - a.y))
    }
}

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// A horizontal or vertical line from `a` to `b`, `width` thick, with flat ends.
fn paint_line(a: gpui::Point<Pixels>, b: gpui::Point<Pixels>, width: f32, color: Rgba8, window: &mut Window) {
    let (ax, ay, bx, by) = (f32::from(a.x), f32::from(a.y), f32::from(b.x), f32::from(b.y));
    let r = if (ay - by).abs() < f32::EPSILON {
        bounds(ax.min(bx), ay - width / 2.0, (bx - ax).abs(), width)
    } else {
        bounds(ax - width / 2.0, ay.min(by), width, (by - ay).abs())
    };
    window.paint_quad(gpui::fill(r, hsla(color)));
}

/// A rectangle's outline, `width` thick, centered on its edges as an Avalonia pen is.
fn paint_stroke(r: Bounds<Pixels>, width: f32, color: Rgba8, window: &mut Window) {
    let half = px(width / 2.0);
    let r = Bounds::new(point(r.origin.x - half, r.origin.y - half), size(r.size.width + half * 2.0, r.size.height + half * 2.0));
    window.paint_quad(gpui::quad(r, px(0.0), gpui::transparent_black(), px(width), hsla(color), BorderStyle::Solid));
}

/// A one pixel dashed outline (`DragDashStyle`: 5 on, 4 off).
fn paint_dashed(r: Bounds<Pixels>, color: Rgba8, window: &mut Window) {
    let (l, t) = (f32::from(r.origin.x) - 0.5, f32::from(r.origin.y) - 0.5);
    let (w, h) = (f32::from(r.size.width), f32::from(r.size.height));
    let color = hsla(color);
    let mut dashes = |x: f32, y: f32, length: f32, horizontal: bool| {
        let mut d = 0.0;
        while d < length {
            let len = 5.0f32.min(length - d);
            let q = if horizontal { bounds(x + d, y, len, 1.0) } else { bounds(x, y + d, 1.0, len) };
            window.paint_quad(gpui::fill(q, color));
            d += 9.0;
        }
    };
    dashes(l, t, w, true);
    dashes(l + w, t, h, false);
    dashes(l, t + h, w, true);
    dashes(l, t, h, false);
}

fn paint_label(label: &Label, capsule: Bounds<Pixels>, colors: Colors, window: &mut Window, cx: &mut App) {
    let radius = capsule.size.height / 2.0;
    window.paint_quad(gpui::quad(capsule, radius, hsla(colors.accent), px(0.0), gpui::transparent_black(), BorderStyle::Solid));
    let origin = point(
        capsule.origin.x + (capsule.size.width - px(label.text_width)) / 2.0,
        capsule.origin.y + (capsule.size.height - px(label.text_height)) / 2.0,
    );
    let _ = label.line.paint(origin, px(label.text_height), TextAlign::Left, None, window, cx);
}

impl Frame {
    fn paint_measurement(&self, m: &Measurement, window: &mut Window, cx: &mut App) {
        let f = self;
        let theme = Theme::get(cx).clone();
        let c = f.colors;
        match m.kind {
            MeasurementKind::Line => {
                let ((sx, sy), (ex, ey)) = m.line_endpoints();
                let (a, b) = (f.map(sx as f64, sy as f64), f.map(ex as f64, ey as f64));
                paint_line(a, b, SHADOW_PEN, c.shadow, window);
                paint_line(a, b, ACCENT_PEN, c.accent, window);
                let half = px(layout::END_CAP_SIZE as f32 / 2.0);
                for p in [a, b] {
                    let (from, to) = match m.axis {
                        Axis::Horizontal => (point(p.x, p.y - half), point(p.x, p.y + half)),
                        Axis::Vertical => (point(p.x - half, p.y), point(p.x + half, p.y)),
                    };
                    paint_line(from, to, ACCENT_PEN, c.accent, window);
                }
            }
            MeasurementKind::Rectangle => {
                let r = f.map_rect(RectF::from(m.bounds));
                window.paint_quad(gpui::fill(r, hsla(Rgba8 { a: 28, ..c.accent })));
                paint_stroke(r, SHADOW_PEN, c.shadow, window);
                paint_stroke(r, ACCENT_PEN, c.accent, window);
                let center = r.center();
                let half = px(layout::RECTANGLE_CROSS_SIZE as f32 / 2.0);
                paint_line(point(center.x - half, center.y), point(center.x + half, center.y), ACCENT_PEN, c.accent, window);
                paint_line(point(center.x, center.y - half), point(center.x, center.y + half), ACCENT_PEN, c.accent, window);
            }
        }
        let label = shape_label(&m.text(), c.text, window, &theme);
        let capsule = f.map_rect(f.geometry.label_bounds(m, &label));
        paint_label(&label, capsule, c, window, cx);
    }

    fn paint_frame(&self, window: &mut Window, cx: &mut App) {
        let f = self;
        let c = f.colors;
        for m in &f.measurements {
            self.paint_measurement(m, window, cx);
        }
        if let Some(drag) = f.drag {
            let r = f.map_rect(RectF::from(drag));
            window.paint_quad(gpui::fill(r, hsla(Rgba8 { a: 22, ..c.accent })));
            paint_stroke(r, SHADOW_PEN, c.shadow, window);
            paint_dashed(r, c.accent, window);
        } else if let Some(hover) = &f.hover {
            self.paint_measurement(hover, window, cx);
        }
        if let Some((text, pointer)) = &f.status {
            let theme = Theme::get(cx).clone();
            let label = shape_label(text, c.text, window, &theme);
            let scale = f.geometry.scale_at(pointer.x as f64, pointer.y as f64);
            let size = (label.width as f64 * scale, label.height as f64 * scale);
            let center = layout::status_label_center((pointer.x as f64, pointer.y as f64), size, f.geometry.screen, scale);
            let capsule = layout::label_bounds(size, center, f.geometry.screen, scale);
            paint_label(&label, f.map_rect(capsule), c, window, cx);
        }
    }
}

impl Render for RulerOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let entity: Entity<Self> = cx.entity();
        let frame = self.slots.get(&window.window_handle().window_id()).map(|(monitor, _)| Frame {
            measurements: self.ruler.measurements().to_vec(),
            hover: self.ruler.hover(),
            drag: self.ruler.drag_selection(),
            status: self.status.clone().zip(self.ruler.pointer()),
            monitor: self.monitors[*monitor].bounds,
            scale: self.window_scale(window, *monitor),
            colors: Colors::new(Theme::get(cx).palette.accent_start),
            geometry: self.geometry.clone(),
        });
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox: Hitbox, window, cx| {
                // Fully transparent pixels let clicks through to the windows below, so keep an invisible alpha of 1.
                window.paint_quad(gpui::fill(bounds, hsla(Rgba8::BLACK.with_alpha(1))));
                if let Some(frame) = &frame {
                    frame.paint_frame(window, cx);
                }
                // `StandardCursorType.Cross`: the Ruler keeps the system crosshair.
                window.set_cursor_style(sharex_ui::cursor::system_crosshair(), &hitbox);
                let v = entity.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_mouse_down(e, window, cx));
                    }
                });
                let v = entity.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_move(e, window, cx));
                    }
                });
                let v = entity.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_up(e, window, cx));
                    }
                });
                let v = entity.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_scroll(e, window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div().id("ruler").track_focus(&self.focus).on_key_down(cx.listener(Self::on_key_down)).size_full().relative().child(surface)
    }
}

/// Opens the ruler over every monitor (`ToolsIntegration.ShowRulerWindow`), measuring the screen as it is now.
pub fn open(cx: &mut App) {
    // Picked in the tray menu, the screen it measures is read without the menu.
    crate::tray_menu::after_menu_gone(cx, |cx| {
        if let Err(e) = try_open(cx) {
            log::error!("ruler: {e:#}");
            crate::main_window::show_message(&format!("{}: {e:#}", tr(t::RulerWindow_ShareX_Ruler)), cx);
        }
    });
}

fn try_open(cx: &mut App) -> anyhow::Result<()> {
    let screenshot = sharex_capture::capture_all()?;
    let (w, h) = screenshot.image.dimensions();
    let screen = ScreenPixels::from_rgba(Point::new(screenshot.origin.0, screenshot.origin.1), w, h, screenshot.image.as_raw());
    let mut monitors = screenshot.monitors;
    monitors_in_gpui_units(&mut monitors, cx);
    let pointer = sharex_capture::cursor_position();
    let focused = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    let wayland = on_wayland();
    let mut style = overlay_style(std::env::consts::OS, wayland);
    let x_screens = displays_are_x_screens(std::env::consts::OS, wayland);
    let state = cx.new(|cx| {
        let mut ruler = Ruler::new(screen);
        // Measure under the pointer straight away, as the first mouse move would.
        if let Some((x, y)) = pointer {
            ruler.pointer_moved(Point::new(x, y));
        }
        let geometry = Geometry::new(ruler.screen().bounds(), &monitors);
        RulerOverlay { ruler, monitors: monitors.clone(), geometry, slots: HashMap::new(), focus: cx.focus_handle(), status: None, status_generation: 0, closing: false, close_watch: None, layer: style == OverlayStyle::LayerShell, keyboard: None }
    });
    let displays = cx.displays();
    let matched = match_monitors(&monitors, &displays);
    let title = tr(t::RulerWindow_ShareX_Ruler);
    // Each overlay: its monitor, the bounds of a window and of a layer surface, its display and whether it is the one
    // under the pointer, which takes the keyboard.
    let overlays: Vec<Overlay> = overlay_open_order(style, monitors.len(), focused)
        .into_iter()
        .map(|index| {
            let monitor = &monitors[index];
            let display = matched[index].map(|i| &displays[i]);
            let bounds = overlay_bounds(monitor.logical, display.map(|d| d.bounds()), x_screens);
            Overlay { index, bounds, layer_bounds: layer_bounds(monitor), display_id: display.map(|d| d.id()), focus: index == focused }
        })
        .collect();
    let open = move |style: OverlayStyle, o: &Overlay, state: &Entity<RulerOverlay>, cx: &mut App| -> gpui::Task<anyhow::Result<WindowHandle<RulerOverlay>>> {
        let mut options = overlay_window_options(style, if style == OverlayStyle::LayerShell { o.layer_bounds } else { o.bounds }, o.display_id, o.focus);
        options.window_background = WindowBackgroundAppearance::Transparent;
        let s = state.clone();
        let (focus, index) = (o.focus, o.index);
        cx.open_window(options, move |window, cx| {
            // The slot before the window's first frame, which GPUI draws as it opens: without it that frame has no
            // measurement and nothing asks for the next.
            let any = window.window_handle();
            s.update(cx, |st, _| {
                st.slots.insert(any.window_id(), (index, any));
            });
            // macOS: the whole display, menu bar included, not the part below it (#1505).
            sharex_ui::native::cover_screen(window, cx);
            window.set_window_title(title);
            if overlay_takes_keys(style, focus) {
                let handle = s.read(cx).focus.clone();
                window.focus(&handle, cx);
            }
            if focus {
                let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
                s.update(cx, |st, _| st.keyboard = keyboard);
            }
            s.clone()
        })
    };
    // An overlay joined the ruler as it opened; one that opened after the ruler closed (Escape on an overlay already
    // open, or a failed open) closes again, with the keyboard it may have taken. A failed open closes the ruler and
    // says why. False once it is closing.
    let add = |opened: anyhow::Result<WindowHandle<RulerOverlay>>, state: &Entity<RulerOverlay>, cx: &mut App| -> bool {
        match opened {
            Ok(handle) if state.read(cx).closing => {
                let keyboard = state.update(cx, |st, _| {
                    st.slots.remove(&handle.window_id());
                    st.keyboard.take()
                });
                if let Some(keyboard) = keyboard {
                    keyboard.give_back();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                false
            }
            Ok(_) => true,
            Err(e) => {
                log::error!("ruler: {e:#}");
                crate::main_window::show_message(&format!("{}: {e:#}", tr(t::RulerWindow_ShareX_Ruler)), cx);
                state.update(cx, |st, cx| st.close(cx));
                false
            }
        }
    };
    // GPUI opens a window asynchronously. The first overlay opens alone, as it shows whether layer surfaces work here;
    // the others then open together.
    cx.spawn(async move |cx| {
        let mut overlays = overlays.into_iter();
        let Some(first) = overlays.next() else { return };
        let mut opened = cx.update(|cx| open(style, &first, &state, cx)).await;
        if let Err(e) = &opened
            && style == OverlayStyle::LayerShell
            && layer_shell_unsupported(e)
        {
            // A compositor without wlr-layer-shell (GNOME): normal windows over each monitor, as before.
            log::warn!("ruler: layer-shell overlay unavailable ({e}); falling back to normal windows");
            style = OverlayStyle::Windowed;
            opened = cx.update(|cx| {
                state.update(cx, |st, _| st.layer = false);
                open(style, &first, &state, cx)
            })
            .await;
        }
        if !cx.update(|cx| add(opened, &state, cx)) {
            return;
        }
        let rest: Vec<_> = cx.update(|cx| overlays.map(|o| open(style, &o, &state, cx)).collect());
        // Every task is awaited, so that a window that opened after the ruler closed is closed too.
        for task in rest {
            let opened = task.await;
            cx.update(|cx| add(opened, &state, cx));
        }
        cx.update(|cx| {
            // A compositor can close one layer surface by itself (monitor unplugged, session locked); the other windows
            // would be left stranded, so the whole ruler closes. `close` sets `closing` first, so its own closes are
            // ignored.
            let watched = state.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |st, cx| {
                    if !st.closing && st.slots.contains_key(&id) {
                        st.close(cx);
                    }
                });
            });
            state.update(cx, |st, _| st.close_watch = Some(subscription));
        });
    })
    .detach();
    Ok(())
}

/// Where one of the ruler's overlays opens.
struct Overlay {
    index: usize,
    bounds: Bounds<Pixels>,
    layer_bounds: Bounds<Pixels>,
    display_id: Option<gpui::DisplayId>,
    focus: bool,
}

/// The size a layer surface asks for: the monitor's logical rectangle (never 0x0).
pub(crate) fn layer_bounds(m: &MonitorInfo) -> Bounds<Pixels> {
    let (x, y, w, h) = m.logical;
    Bounds::new(point(px(x), px(y)), size(px(w.max(1.0)), px(h.max(1.0))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_follow_the_accent() {
        let white = Rgba8 { r: 0xFF, g: 0xFF, b: 0xFF, a: 255 };
        let dark = Rgba8 { r: 0x11, g: 0x11, b: 0x11, a: 255 };
        // The control's default blue: near-black text reads better on it (5.2:1) than white (3.7:1).
        let c = Colors::new(Rgba8 { r: 0x3E, g: 0x83, b: 0xF2, a: 255 });
        assert_eq!((c.shadow, c.text), (Rgba8 { a: 125, ..Rgba8::BLACK }, dark));
        // A dark accent: white halo and white text.
        let c = Colors::new(Rgba8 { r: 0x20, g: 0x10, b: 0x40, a: 255 });
        assert_eq!((c.shadow, c.text), (Rgba8 { a: 125, ..Rgba8::WHITE }, white));
    }

    #[test]
    fn pixels_per_point_follows_the_capture() {
        let monitor = |width: u32, logical_width: f32, scale_factor: f32| MonitorInfo { id: 0,
            name: String::new(),
            primary: false,
            bounds: sharex_capture::PixelRect { x: 0, y: 0, width, height: 100 },
            scale_factor,
            logical: (0.0, 0.0, logical_width, 100.0),
        };
        assert_eq!(monitor(3000, 2000.0, 1.5).pixels_per_point(), 1.5);
        // macOS captures a 1x display next to a Retina one at 2x.
        assert_eq!(monitor(3840, 1920.0, 1.0).pixels_per_point(), 2.0);
    }

    #[test]
    fn layer_bounds_use_logical_size_and_never_empty() {
        let m = MonitorInfo { id: 0, name: String::new(), primary: true, bounds: sharex_capture::PixelRect { x: 0, y: 0, width: 3840, height: 2160 }, scale_factor: 1.25, logical: (0.0, 0.0, 3072.0, 1728.0) };
        assert_eq!(m.pixels_per_point(), 1.25);
        let b = layer_bounds(&m);
        assert_eq!((f32::from(b.size.width), f32::from(b.size.height)), (3072.0, 1728.0));
        let empty = MonitorInfo { id: 0, logical: (0.0, 0.0, 0.0, 0.0), ..m };
        let b = layer_bounds(&empty);
        assert_eq!((f32::from(b.size.width), f32::from(b.size.height)), (1.0, 1.0));
    }
}
