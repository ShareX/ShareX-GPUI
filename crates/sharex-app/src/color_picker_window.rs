//! The Color picker window (`ShareX.HelpersLib.ColorPickerWindow`, `AdvancedColorPickerControl`), opened by Tools >
//! Color picker and its hotkey (`TaskHelpers.ShowColorPickerDialog`): the color box and slider in six modes with the
//! recent or standard colors under them, and beside them the current and previous colors, the alpha, the shades of
//! the color, and the color as hex, RGB, HSB, HSL, CMYK and decimal, each with a button that copies it.
//! Colors are also picked from the screen or the clipboard. The logic is `sharex_tools::color_picker` and
//! `sharex_imaging::color_convert`.
//!
//! The layout is ShareX's own, in the look of the Video and Audio editors (`sharex_media_ui`), dark whatever ShareX's
//! theme is.

use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState};
use gpui::component::{Sizable as _, Size as InputSize};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, BorderStyle, Bounds, Context, Corners, DispatchPhase, Edges, Entity,
    FocusHandle, Focusable as _, FontWeight, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Render, RenderImage, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_core::settings::{ScreenColorPickerOptions, TaskSettings};
use sharex_icons::app as i;
use sharex_imaging::color::color_name;
use sharex_imaging::color_convert::{self as cc, Cmyk, ColorFormat, Hsb, Hsl};
use sharex_l10n::{helpers as h, tr};
use sharex_media_ui::controls::{palette, tool_button, STRIP, STRIP_HEIGHT};
use sharex_media_ui::frame;
use sharex_photo_editor_ui::{chrome as pe, controls};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::color_picker::{self as model, DrawStyle};
use sharex_ui::border::ScaledBorder;
use sharex_ui::color_picker::RecentColors;
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon, own_frame, Theme};
use std::sync::Arc;

/// The color box and the slider beside it ([`model::regions`]).
const AREA_WIDTH: f32 = 366.0;
const AREA_HEIGHT: f32 = 300.0;

/// Around what is in a panel, as wide as the space beside the name in a tab.
const PADDING: f32 = 10.0;
/// Between the panels.
const GUTTER: f32 = 4.0;
/// The height of the boxes and the buttons beside them.
const FIELD_HEIGHT: f32 = 26.0;
/// Between the color area and what is under it.
const AREA_GAP: f32 = 12.0;
const PREVIEW_HEIGHT: f32 = 116.0;
/// The names in front of the values.
const LABEL_WIDTH: f32 = 60.0;
/// The alpha's strip, and the height of the other strips of colors too.
const ALPHA_WIDTH: f32 = 244.0;
const COLORS_HEIGHT: f32 = 16.0;
/// A color of the palettes, which have two rows of 16: as wide as the color area.
const SWATCH: f32 = 21.0;
const SWATCH_GAP: f32 = 2.0;
const SWATCHES_IN_ROW: usize = 16;
/// The line under the title bar.
const LINE: f32 = 1.0;

const TOP_HEIGHT: f32 = AREA_HEIGHT + AREA_GAP + FIELD_HEIGHT + 2.0 * PADDING;
const PALETTE_HEIGHT: f32 = STRIP_HEIGHT + 2.0 * SWATCH + SWATCH_GAP + 2.0 * PADDING;
/// The panels on the left, and the one on the right.
const PANEL_WIDTH: f32 = AREA_WIDTH + 2.0 * PADDING;
/// The window, which keeps its size.
const WIDTH: f32 = 2.0 * PANEL_WIDTH + GUTTER;
const HEIGHT: f32 = m::TITLE_BAR_HEIGHT + LINE + TOP_HEIGHT + GUTTER + PALETTE_HEIGHT;

/// How long a copy button shows that it copied.
const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1200);

/// `TaskHelpers.ShowColorPickerDialog`: a new Color picker window with the task's options.
pub fn show(task: &TaskSettings, cx: &mut App) {
    let tools = task.tools();
    let task = task.clone();
    let recent_selected = tools.color_picker_options.recent_colors_selected;
    let screen_options = tools.screen_color_picker_options;
    let title = tr(h::ColorPickerWindow_Title);
    let wanted = size(px(WIDTH), px(HEIGHT));
    let options = gpui::WindowOptions { is_resizable: false, ..frame::window_options(None, title, wanted, wanted, cx) };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(title);
        // The text boxes' own menus have the look of the others.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, pe::text_box_flyout_look);
        let view = cx.new(|cx| ColorPickerWindow::new(task, recent_selected, screen_options, window, cx));
        // `OnOpened`: a color on the clipboard becomes the current one, red the previous one.
        view.update(cx, |this, cx| this.pick_from_clipboard(window, cx));
        view
    });
    sharex_ui::open_detached(opened, "color picker", cx);
}

/// The text boxes, in the order `SetColor` fills them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Hex,
    Decimal,
    Red,
    Green,
    Blue,
    Alpha,
    Cyan,
    Magenta,
    Yellow,
    Key,
    Hue,
    Saturation,
    Brightness,
    HslHue,
    HslSaturation,
    Lightness,
}

impl Field {
    const ALL: [Field; 16] = [
        Field::Hex,
        Field::Decimal,
        Field::Red,
        Field::Green,
        Field::Blue,
        Field::Alpha,
        Field::Cyan,
        Field::Magenta,
        Field::Yellow,
        Field::Key,
        Field::Hue,
        Field::Saturation,
        Field::Brightness,
        Field::HslHue,
        Field::HslSaturation,
        Field::Lightness,
    ];

    /// A `NumericUpDown`'s `Maximum` (all have `Minimum="0"`); `None` for the text box.
    fn maximum(self) -> Option<i64> {
        match self {
            Field::Hex => None,
            Field::Decimal => Some(16_777_215),
            Field::Red | Field::Green | Field::Blue | Field::Alpha => Some(255),
            Field::Hue | Field::HslHue => Some(360),
            _ => Some(100),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::Hex => tr(h::ColorPickerWindow_Hex),
            Field::Decimal => tr(h::ColorPickerWindow_Decimal),
            Field::Red => tr(h::ColorPickerWindow_Red),
            Field::Green => tr(h::ColorPickerWindow_Green),
            Field::Blue => tr(h::ColorPickerWindow_Blue),
            Field::Alpha => tr(h::ColorPickerWindow_Alpha),
            Field::Cyan => tr(h::ColorPickerWindow_Cyan_percent),
            Field::Magenta => tr(h::ColorPickerWindow_Magenta_percent),
            Field::Yellow => tr(h::ColorPickerWindow_Yellow_percent),
            Field::Key => tr(h::ColorPickerWindow_Key_percent),
            Field::Hue | Field::HslHue => tr(h::ColorPickerWindow_Hue_degrees),
            Field::Saturation | Field::HslSaturation => tr(h::ColorPickerWindow_Saturation_percent),
            Field::Brightness => tr(h::ColorPickerWindow_Brightness_percent),
            Field::Lightness => tr(h::ColorPickerWindow_Lightness_percent),
        }
    }
}

/// What each box shows for a color (`SetColor`): rounded with .NET's `Math.Round`.
fn field_text(field: Field, c: [u8; 4]) -> String {
    let hsb = Hsb::from_rgba(c);
    let hsl = Hsl::from_rgba(c);
    let cmyk = Cmyk::from_rgba(c).percent();
    let round = |v: f64| (v.round_ties_even() as i64).to_string();
    match field {
        Field::Hex => format!("#{}", cc::to_hex(c, ColorFormat::Rgb)),
        Field::Decimal => cc::to_decimal(c, ColorFormat::Rgb).to_string(),
        Field::Red => c[0].to_string(),
        Field::Green => c[1].to_string(),
        Field::Blue => c[2].to_string(),
        Field::Alpha => c[3].to_string(),
        Field::Cyan => round(cmyk[0]),
        Field::Magenta => round(cmyk[1]),
        Field::Yellow => round(cmyk[2]),
        Field::Key => round(cmyk[3]),
        Field::Hue => round(hsb.hue360()),
        Field::Saturation => round(hsb.saturation100()),
        Field::Brightness => round(hsb.brightness100()),
        Field::HslHue => round(hsl.hue360()),
        Field::HslSaturation => round(hsl.saturation100()),
        Field::Lightness => round(hsl.lightness100()),
    }
}

/// A `NumericUpDown`'s value from its text: a whole number, kept inside 0..`maximum`; `None` while it is not a number.
pub(crate) fn parse_number(text: &str, maximum: i64) -> Option<i64> {
    let t = text.trim();
    let v = t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.round_ties_even() as i64))?;
    Some(v.clamp(0, maximum))
}

/// The hex box (`OnHexTextChanged`): eight digits as RGBA, otherwise RGB.
pub(crate) fn parse_hex_box(text: &str) -> Option<[u8; 4]> {
    let t = text.trim();
    let format = if t.trim_start_matches('#').len() == 8 { ColorFormat::Rgba } else { ColorFormat::Rgb };
    cc::from_hex(t, format)
}

/// The color the boxes give after `changed` was edited, from the boxes' values (`OnRgbValueChanged`,
/// `OnHsbValueChanged`, `OnCmykValueChanged`, `OnDecimalValueChanged`, `OnHexTextChanged`).
fn color_from_fields(changed: Field, value: impl Fn(Field) -> i64, hex: &str) -> Option<[u8; 4]> {
    let byte = |f: Field| value(f).clamp(0, 255) as u8;
    let int = |f: Field| value(f) as i32;
    match changed {
        Field::Hex => parse_hex_box(hex),
        Field::Decimal => Some(cc::from_decimal(int(Field::Decimal))),
        Field::Red | Field::Green | Field::Blue | Field::Alpha => Some([byte(Field::Red), byte(Field::Green), byte(Field::Blue), byte(Field::Alpha)]),
        Field::Hue | Field::Saturation | Field::Brightness => {
            Some(Hsb::from_degrees(int(Field::Hue), int(Field::Saturation), int(Field::Brightness), byte(Field::Alpha)).to_rgba())
        }
        Field::HslHue | Field::HslSaturation | Field::Lightness => {
            Some(Hsl::from_degrees(int(Field::HslHue), int(Field::HslSaturation), int(Field::Lightness), byte(Field::Alpha)).to_rgba())
        }
        Field::Cyan | Field::Magenta | Field::Yellow | Field::Key => {
            Some(Cmyk::from_percent(int(Field::Cyan), int(Field::Magenta), int(Field::Yellow), int(Field::Key), byte(Field::Alpha)).to_rgba())
        }
    }
}

/// `Copy`'s menu items: their label and the text they copy.
fn copy_text(item: usize, c: [u8; 4]) -> String {
    let hsb = Hsb::from_rgba(c);
    let hsl = Hsl::from_rgba(c);
    let cmyk = Cmyk::from_rgba(c).percent();
    let d = cc::one_decimal;
    match item {
        0 => cc::all_details(c),
        1 => format!("{}, {}, {}", c[0], c[1], c[2]),
        2 => format!("#{}", cc::to_hex(c, ColorFormat::Rgb)),
        3 => format!("{}°, {}%, {}%", d(hsb.hue360()), d(hsb.saturation100()), d(hsb.brightness100())),
        4 => format!("{}%, {}%, {}%, {}%", d(cmyk[0]), d(cmyk[1]), d(cmyk[2]), d(cmyk[3])),
        5 => cc::to_decimal(c, ColorFormat::Rgb).to_string(),
        _ => format!("{}°, {}%, {}%", d(hsl.hue360()), d(hsl.saturation100()), d(hsl.lightness100())),
    }
}

/// What a press can drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Box,
    Slider,
    Alpha,
}

/// The part at `p`, in the area's coordinates.
fn part_at(p: (f64, f64)) -> Option<Part> {
    let ((bx, bw), (sx, sw)) = model::regions(f64::from(AREA_WIDTH));
    let within = |x: f64, width: f64| p.0 >= x && p.0 < x + width;
    if !(0.0..f64::from(AREA_HEIGHT)).contains(&p.1) {
        None
    } else if within(bx, bw) {
        Some(Part::Box)
    } else {
        within(sx, sw).then_some(Part::Slider)
    }
}

/// The alpha at `x` of its strip: opaque at the right end.
fn alpha_at(x: f64) -> u8 {
    ((x / f64::from(ALPHA_WIDTH - 1.0)).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The marker of a strip: a white frame that a dark line sets off.
fn paint_marker(frame: Bounds<Pixels>, window: &mut Window) {
    let outline = |b: Bounds<Pixels>, radius: f32, width: f32, color: Rgba8, window: &mut Window| {
        window.paint_quad(gpui::quad(b, px(radius), gpui::transparent_black(), Edges::all(px(width)), hsla(color), BorderStyle::Solid));
    };
    outline(frame.dilate(px(1.0)), 4.0, 4.0, Rgba8::BLACK.with_alpha(0xA0), window);
    outline(frame, 3.0, 2.0, Rgba8::WHITE, window);
}

/// The dark line around what a color is picked from.
fn paint_outline(b: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(gpui::quad(b.dilate(px(1.0)), px(0.0), gpui::transparent_black(), px(1.0), hsla(c::GUTTER), BorderStyle::Solid));
}

/// Hears the pointer for the parts at `part_at`, in the coordinates of what is drawn at `origin`: a press picks a color,
/// and is captured while it drags (`e.Pointer.Capture(this)`).
fn drags(entity: &Entity<ColorPickerWindow>, hitbox: Hitbox, origin: gpui::Point<Pixels>, part_at: fn((f64, f64)) -> Option<Part>, owns: fn(Part) -> bool, window: &mut Window) {
    let local = move |p: gpui::Point<Pixels>| (f64::from(f32::from(p.x - origin.x)), f64::from(f32::from(p.y - origin.y)));
    let v = entity.clone();
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hitbox.is_hovered(window) {
            return;
        }
        let p = local(e.position);
        let Some(part) = part_at(p) else { return };
        v.update(cx, |this, cx| {
            this.drag = Some(part);
            this.area_pointer(part, p, window, cx);
        });
        cx.stop_propagation();
    });
    let v = entity.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        v.update(cx, |this, cx| {
            if let Some(part) = this.drag.filter(|part| owns(*part)) {
                if e.pressed_button == Some(MouseButton::Left) {
                    this.area_pointer(part, local(e.position), window, cx);
                } else {
                    this.drag = None;
                }
            }
        });
    });
    let v = entity.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
            return;
        }
        v.update(cx, |this, cx| {
            if let Some(part) = this.drag.filter(|part| owns(*part)) {
                this.drag = None;
                this.area_pointer(part, local(e.position), window, cx);
            }
        });
    });
}

/// The color of text over `color` on the dark checkerboard.
fn text_over(color: [u8; 4], p: &Palette) -> Rgba8 {
    let alpha = f32::from(color[3]) / 255.0;
    let light: f32 = [(color[0], p.checker_base.r, 0.299), (color[1], p.checker_base.g, 0.587), (color[2], p.checker_base.b, 0.114)]
        .into_iter()
        .map(|(over, under, share)| (f32::from(over) * alpha + f32::from(under) * (1.0 - alpha)) * share)
        .sum();
    if light > 150.0 { c::GUTTER } else { c::WHITE }
}

/// The dark checkerboard that shows through a transparent color.
fn checkerboard(p: &Palette) -> impl IntoElement + use<> {
    let (base, alt) = (p.checker_base, p.checker_alt);
    canvas(|_, _, _| {}, move |b, _, window, _| paint_checkerboard(b, base, alt, window)).absolute().inset_0()
}

fn paint_checkerboard(b: Bounds<Pixels>, base: Rgba8, alt: Rgba8, window: &mut Window) {
    const CELL: f32 = 6.0;
    window.paint_quad(gpui::fill(b, hsla(base)));
    let cells = |length: Pixels| (f32::from(length) / CELL).ceil() as i32;
    for y in 0..cells(b.size.height) {
        for x in (y % 2..cells(b.size.width)).step_by(2) {
            let cell = Bounds::new(point(b.origin.x + px(x as f32 * CELL), b.origin.y + px(y as f32 * CELL)), size(px(CELL), px(CELL))).intersect(&b);
            window.paint_quad(gpui::fill(cell, hsla(alt)));
        }
    }
}

/// A row of the values, with its name in front.
fn row(name: &'static str) -> gpui::Div {
    let label = div()
        .id(name)
        .flex_none()
        .w(px(LABEL_WIDTH))
        .pr(px(6.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(hsla(c::TEXT_DIM))
        // The whole name, as it may be cut.
        .tip_styled(name, pe::tooltip_style())
        .child(name);
    div().h(px(FIELD_HEIGHT)).flex().items_center().child(label)
}

fn rgba8(c: [u8; 4]) -> Rgba8 {
    Rgba8 { r: c[0], g: c[1], b: c[2], a: c[3] }
}

fn from_rgba8(c: Rgba8) -> [u8; 4] {
    [c.r, c.g, c.b, c.a]
}

/// `HelpersOptions.RecentColors`.
fn recent_colors(cx: &App) -> Vec<[u8; 4]> {
    sharex_ui::color_picker::recent_colors(cx).into_iter().map(from_rgba8).collect()
}

/// `AddRecentColor`.
fn add_recent_color(c: [u8; 4], cx: &mut App) {
    let mut colors = recent_colors(cx);
    model::add_recent_color(&mut colors, c);
    cx.set_global(RecentColors(colors.into_iter().map(rgba8).collect()));
}

/// The box and slider images for one color and draw style.
struct AreaImages {
    key: (DrawStyle, [u8; 4]),
    color_box: Arc<RenderImage>,
    slider: Arc<RenderImage>,
}

fn render_image(width: u32, height: u32, rgba: Vec<u8>) -> Arc<RenderImage> {
    sharex_ui::to_render_image(image::RgbaImage::from_raw(width, height, rgba).unwrap_or_else(|| image::RgbaImage::new(1, 1)))
}

pub struct ColorPickerWindow {
    /// The task it was opened for.
    task: TaskSettings,
    recent_selected: bool,
    color: [u8; 4],
    previous: [u8; 4],
    has_previous: bool,
    style: DrawStyle,
    screen_options: ScreenColorPickerOptions,
    inputs: Vec<(Field, Entity<InputState>)>,
    /// What was copied a moment ago ([`copy_text`]'s number), until the task ends.
    copied: Option<(usize, gpui::Task<()>)>,
    area: Option<AreaImages>,
    /// Area images replaced since the last render, freed from the sprite atlas at the next one: a drag makes a new pair
    /// on every move.
    stale: Vec<Arc<RenderImage>>,
    /// The part being dragged.
    drag: Option<Part>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerWindow {
    fn new(task: TaskSettings, recent_selected: bool, screen_options: ScreenColorPickerOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for field in Field::ALL {
            let state = cx.new(|cx| InputState::new(window, cx));
            // The hex code is a `TextBox`; every other box is a `NumericUpDown`.
            if field != Field::Hex {
                sharex_ui::text_undo::number_box(&state, cx);
            }
            subscriptions.push(cx.subscribe_in(&state, window, move |this: &mut Self, _, e: &InputEvent, window, cx| {
                // `InputState::set_value` emits no Change, so the window's own writes don't come back here
                // (`_updatingControls` in C#).
                if matches!(e, InputEvent::Change) {
                    this.field_changed(field, window, cx);
                }
                // A box shows the color's value again when it loses the focus, as `NumericUpDown` does.
                if matches!(e, InputEvent::Blur) {
                    this.sync_fields(None, window, cx);
                }
            }));
            inputs.push((field, state));
        }
        let mut this = Self {
            task,
            recent_selected,
            color: [255, 0, 0, 255],
            previous: [255, 0, 0, 255],
            has_previous: false,
            style: DrawStyle::Hue,
            screen_options,
            inputs,
            copied: None,
            area: None,
            stale: Vec::new(),
            drag: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subscriptions: subscriptions,
        };
        this.sync_fields(None, window, cx);
        // Closing adds the color to the recent colors (`Closed`).
        let closing = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(this) = closing.upgrade() {
                let c = this.read(cx).color;
                add_recent_color(c, cx);
            }
            true
        });
        this
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        add_recent_color(self.color, cx);
        window.remove_window();
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs.iter().find(|(f, _)| *f == field).expect("every field has a box").1
    }

    fn text(&self, field: Field, cx: &App) -> String {
        self.input(field).read(cx).value().to_string()
    }

    /// `SetColor`: the color, every box and the previews.
    fn set_color(&mut self, color: [u8; 4], window: &mut Window, cx: &mut Context<Self>) {
        self.color = color;
        self.sync_fields(None, window, cx);
        cx.notify();
    }

    /// Shows the color in every box but `except`, the one being typed in.
    fn sync_fields(&mut self, except: Option<Field>, window: &mut Window, cx: &mut Context<Self>) {
        for (field, state) in self.inputs.clone() {
            if Some(field) == except {
                continue;
            }
            let text = field_text(field, self.color);
            state.set_text_if_changed(text, window, cx);
        }
    }

    fn field_changed(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = |f: Field| -> i64 {
            let max = f.maximum().unwrap_or(0);
            parse_number(&self.text(f, cx), max).unwrap_or(0)
        };
        // A box that does not hold a number keeps the color as it is, as `NumericUpDown` keeps its value.
        if let Some(max) = field.maximum()
            && parse_number(&self.text(field, cx), max).is_none()
        {
            return;
        }
        if let Some(c) = color_from_fields(field, value, &self.text(Field::Hex, cx)) {
            self.color = c;
            self.sync_fields(Some(field), window, cx);
            cx.notify();
        }
    }

    /// Up, Down and the wheel in a number box: one more or less, within its range.
    fn step_field(&mut self, field: Field, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(max) = field.maximum() else { return };
        let Some(value) = parse_number(&self.text(field, cx), max) else { return };
        let stepped = (value + delta).clamp(0, max);
        if stepped != value {
            self.input(field).clone().set_text(stepped.to_string(), window, cx);
            self.field_changed(field, window, cx);
        }
    }

    /// A color picked from the palette, the screen or the clipboard: the current one becomes the previous one.
    fn pick(&mut self, color: [u8; 4], window: &mut Window, cx: &mut Context<Self>) {
        self.previous = self.color;
        self.has_previous = true;
        self.set_color(color, window, cx);
    }

    /// `OnPreviousColorPressed`: swaps the current and previous colors.
    fn swap_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_previous {
            return;
        }
        let old = self.color;
        self.set_color(self.previous, window, cx);
        self.previous = old;
    }

    /// `OnClipboardClick`. Another program owns the clipboard and may never hand it over, so the UI thread doesn't wait
    /// for it.
    fn pick_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let text = crate::upload_dialogs::clipboard_text().await;
            if let Some(c) = text.and_then(|t| cc::parse_color(&t)) {
                let _ = this.update_in(cx, |this, window, cx| this.pick(c, window, cx));
            }
        })
        .detach();
    }

    /// `OnPickScreenClick`: the window is minimized while the screen color picker is open, then the color is taken
    /// and added to the recent colors.
    fn pick_from_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.minimize_window();
        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            // `await Task.Delay(250)`.
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                let options = view.upgrade().map(|v| v.read(cx).screen_options.clone()).unwrap_or_default();
                crate::screen_color_picker::pick(options, cx, move |result, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.activate_window();
                        let _ = view.update(cx, |this, cx| {
                            if let Some(r) = result {
                                let [r, g, b] = r.color;
                                this.pick([r, g, b, 255], window, cx);
                                add_recent_color(this.color, cx);
                            }
                        });
                    });
                });
            });
        })
        .detach();
    }

    fn set_palette(&mut self, recent: bool, cx: &mut Context<Self>) {
        self.recent_selected = recent;
        // `_options.RecentColorsSelected`: kept in the Color picker options the task uses (`ToolsSettingsReference`).
        let tools = AppState::get_mut(cx).tools_owner_mut(&self.task).tools_settings.get_or_insert_with(Default::default);
        tools.color_picker_options.recent_colors_selected = recent;
        cx.notify();
    }

    fn copy(&mut self, item: usize, cx: &mut Context<Self>) {
        // `CopyAsync`.
        add_recent_color(self.color, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text(item, self.color)));
        let shown = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((item, shown));
        cx.notify();
    }

    /// The icon of a copy button: a check for a moment after it copied.
    fn copy_icon(&self, item: usize) -> &'static str {
        if self.copied.as_ref().is_some_and(|(copied, _)| *copied == item) { i::CHECK } else { i::COPY }
    }

    /// `UpdateFromPointer`, with the point in the control's coordinates.
    fn area_pointer(&mut self, part: Part, p: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        let [r, g, b, _] = self.color;
        let c = match part {
            Part::Alpha => [r, g, b, alpha_at(p.0)],
            _ => model::color_at(self.style, part == Part::Slider, p, (f64::from(AREA_WIDTH), f64::from(AREA_HEIGHT)), self.color),
        };
        if c != self.color {
            self.set_color(c, window, cx);
        }
    }

    fn area_images(&mut self) -> (Arc<RenderImage>, Arc<RenderImage>) {
        let key = (self.style, self.color);
        if self.area.as_ref().map(|a| a.key) != Some(key) {
            let ((_, bw), (_, sw)) = model::regions(f64::from(AREA_WIDTH));
            let (bw, sw, h) = (bw.round() as u32, sw.round() as u32, AREA_HEIGHT as u32);
            let color_box = render_image(bw, h, model::render(self.style, false, bw, h, self.color));
            let slider = render_image(sw, h, model::render(self.style, true, sw, h, self.color));
            if let Some(old) = self.area.replace(AreaImages { key, color_box, slider }) {
                self.stale.extend([old.color_box, old.slider]);
            }
        }
        let a = self.area.as_ref().expect("just made");
        (a.color_box.clone(), a.slider.clone())
    }

    /// `AdvancedColorPickerControl`.
    fn area(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (color_box, slider_image) = self.area_images();
        let (style, color) = (self.style, self.color);
        let entity = cx.entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                let o = bounds.origin;
                let ((bx, bw), (sx, sw)) = model::regions(f64::from(AREA_WIDTH));
                let h = AREA_HEIGHT;
                let rect = |x: f64, w: f64| Bounds::new(point(o.x + px(x as f32), o.y), size(px(w as f32), px(h)));
                let (box_rect, slider_rect) = (rect(bx, bw), rect(sx, sw));
                for (r, image) in [(box_rect, &color_box), (slider_rect, &slider_image)] {
                    let _ = window.paint_image(r, r, Corners::default(), image.clone(), 0, false);
                    paint_outline(r, window);
                }
                // The box marker: the color itself in a white ring, which a dark line sets off from the box.
                let (mx, my) = model::box_point(style, (f64::from(AREA_WIDTH), f64::from(h)), color);
                let disc = |radius: f32, fill: Rgba8, window: &mut Window| {
                    let b = Bounds::new(point(o.x + px(mx as f32 - radius), o.y + px(my as f32 - radius)), size(px(2.0 * radius), px(2.0 * radius)));
                    window.paint_quad(gpui::fill(b, hsla(fill)).corner_radii(Corners::all(px(radius))));
                };
                disc(8.5, Rgba8::BLACK.with_alpha(0xA0), window);
                disc(7.5, Rgba8::WHITE, window);
                disc(5.5, rgba8(color).with_alpha(255), window);
                let y = model::slider_y(style, f64::from(h), color).round() as f32;
                paint_marker(Bounds::new(point(slider_rect.origin.x - px(3.0), o.y + px(y - 4.0)), size(slider_rect.size.width + px(6.0), px(8.0))), window);
                drags(&entity, hitbox, o, part_at, |part| part != Part::Alpha, window);
            },
        )
        .w(px(AREA_WIDTH))
        .h(px(AREA_HEIGHT))
        .flex_none()
    }

    /// The alpha: its strip and its box.
    fn alpha_row(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let color = self.color;
        let (base, alt) = (p.checker_base, p.checker_alt);
        let entity = cx.entity();
        let strip = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                let strip = Bounds::new(bounds.origin + point(px(0.0), (bounds.size.height - px(COLORS_HEIGHT)) / 2.0), size(bounds.size.width, px(COLORS_HEIGHT)));
                let opaque = rgba8(color).with_alpha(255);
                paint_checkerboard(strip, base, alt, window);
                let fade = gpui::linear_gradient(90.0, gpui::linear_color_stop(hsla(opaque.with_alpha(0)), 0.0), gpui::linear_color_stop(hsla(opaque), 1.0));
                window.paint_quad(gpui::fill(strip, fade));
                paint_outline(strip, window);
                let x = (f32::from(color[3]) / 255.0 * ALPHA_WIDTH).round();
                paint_marker(Bounds::new(strip.origin + point(px(x - 4.0), px(-3.0)), size(px(8.0), strip.size.height + px(6.0))), window);
                drags(&entity, hitbox, bounds.origin, |_| Some(Part::Alpha), |part| part == Part::Alpha, window);
            },
        );
        row(Field::Alpha.label()).child(strip.flex_none().w(px(ALPHA_WIDTH)).h_full()).child(self.field(Field::Alpha, None, window, cx).ml(px(10.0)).flex_1().min_w_0())
    }

    /// What the slider changes, by the letters of the color models: the box shows the other two.
    fn mode_buttons(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names = [
            h::ColorPickerWindow_Hue,
            h::ColorPickerWindow_Saturation,
            h::ColorPickerWindow_Brightness,
            h::ColorPickerWindow_Red,
            h::ColorPickerWindow_Green,
            h::ColorPickerWindow_Blue,
        ];
        let letters = tr(h::ColorPickerWindow_HSB).chars().chain(tr(h::ColorPickerWindow_RGB).chars());
        let buttons = DrawStyle::ALL.into_iter().zip(names).zip(letters).enumerate().map(|(n, ((style, name), letter))| {
            let on = self.style == style;
            let button = sharex_ui::a11y::radio_button(div().id(("color-mode", n)), tr(name), on)
                .w(px(26.0))
                .h_full()
                .rounded(px(3.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .map(|d| if on { d.bg(hsla(c::SELECTED)).text_color(hsla(c::WHITE)) } else { d.text_color(hsla(c::TEXT_DIM)).hover(|s| s.bg(hsla(c::HOVER)).text_color(hsla(c::TEXT))) })
                .child(letter.to_string())
                .tip_styled(tr(name), pe::tooltip_style());
            sharex_ui::focus::tab_stop(button, true, p).on_click(cx.listener(move |this, _, _, cx| {
                this.style = style;
                cx.notify();
            }))
        });
        let mut buttons = buttons.collect::<Vec<_>>().into_iter();
        let group = |buttons: Vec<gpui::Stateful<gpui::Div>>| {
            div().flex_none().h(px(FIELD_HEIGHT)).p(px(1.0)).flex().gap(px(1.0)).rounded(px(4.0)).scaled_border(1.0).border_color(hsla(c::FIELD_BORDER)).bg(hsla(c::FIELD)).children(buttons)
        };
        let hsb = group(buttons.by_ref().take(3).collect());
        div().flex().gap(px(6.0)).child(hsb).child(group(buttons.collect()))
    }

    /// The box of a value, with `letter` in front of it.
    fn field(&self, field: Field, letter: Option<char>, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let state = self.input(field);
        let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::fields::input(state).with_size(InputSize::XSmall), field.label()), state);
        let step = |delta: i64| cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| this.step_field(field, delta, window, cx));
        controls::field(&state.focus_handle(cx), window, cx)
            .h(px(FIELD_HEIGHT))
            .gap(px(4.0))
            // The hex code is a `TextBox`; every other box is a `NumericUpDown`.
            .when(field != Field::Hex, |d| d.spin_keys(state, Some(step(1)), Some(step(-1))))
            .children(letter.map(|letter| {
                div().id(("color-letter", field as usize)).flex_none().w(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(letter.to_string()).tip_styled(field.label(), pe::tooltip_style())
            }))
            .child(div().flex_1().min_w_0().child(input))
    }

    /// The color in one form: its name, its boxes and the button that copies it as [`copy_text`] writes `item`.
    fn value_row(&self, name: &'static str, fields: &[Field], item: usize, copy: &'static str, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        // The boxes of a color model have its letters.
        let mut letters = name.chars();
        let boxes = fields.iter().map(|f| self.field(*f, if fields.len() > 1 { letters.next() } else { None }, window, cx).flex_1().min_w_0());
        let boxes = div().flex_1().min_w_0().flex().gap(px(6.0)).children(boxes.collect::<Vec<_>>());
        row(name)
            .child(boxes)
            .child(div().flex_none().ml(px(4.0)).child(tool_button(("color-copy", item), self.copy_icon(item), copy, true, false, cx.listener(move |this, _, _, cx| this.copy(item, cx))).size(28.0, FIELD_HEIGHT).icon_size(15.0)))
    }

    /// The current color with its name, and the previous one beside it, which a press takes back.
    fn preview(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let half = |id: &'static str, label: &'static str, color: Option<[u8; 4]>| {
            let text = color.map_or(c::TEXT_DISABLED, |color| text_over(color, p));
            div()
                .id(id)
                .relative()
                .h_full()
                .min_w_0()
                .child(checkerboard(p))
                .children(color.map(|color| div().absolute().inset_0().bg(hsla(rgba8(color)))))
                .child(div().absolute().top(px(8.0)).left(px(10.0)).right(px(6.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(m::SMALL_FONT_SIZE)).text_color(hsla(text.with_alpha(0xB0))).child(label))
                .text_color(hsla(text))
        };
        let below = || div().absolute().bottom(px(8.0)).left(px(10.0)).right(px(6.0)).overflow_hidden().whitespace_nowrap().text_ellipsis();
        let [r, g, b, _] = self.color;
        let current = half("color-current", tr(h::ColorPickerWindow_Current), Some(self.color))
            .flex_1()
            .child(below().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(color_name([r, g, b])));
        let previous = self.has_previous.then_some(self.previous);
        let hex = previous.map(|color| below().child(field_text(Field::Hex, color)));
        let previous = half("color-previous", tr(h::ColorPickerWindow_Previous), previous).flex_none().w(px(104.0)).children(hex).when(self.has_previous, |d| {
            let d = sharex_ui::a11y::button(d, tr(h::ColorPickerWindow_Previous)).cursor_pointer();
            sharex_ui::focus::tab_stop(d, true, p).on_click(cx.listener(|this, _, window, cx| this.swap_previous(window, cx)))
        });
        div().flex_none().h(px(PREVIEW_HEIGHT)).scaled_border(1.0).border_color(hsla(c::GUTTER)).flex().child(current).child(previous)
    }

    /// A color to pick.
    fn swatch(&self, id: (&'static str, usize), color: [u8; 4], cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let hex = field_text(Field::Hex, color);
        sharex_ui::a11y::button(div().id(id), hex.clone())
            .cursor_pointer()
            .rounded(px(3.0))
            .scaled_border(1.0)
            .border_color(hsla(if color == self.color { c::WHITE } else { c::GUTTER }))
            .hover(|s| s.border_color(hsla(c::WHITE)))
            .bg(hsla(rgba8(color)))
            .tip_styled(format!("{}\n{hex}", color_name([color[0], color[1], color[2]])), pe::tooltip_style())
            .on_click(cx.listener(move |this, _, window, cx| this.pick(color, window, cx)))
    }

    /// The shades of the current color, side by side in one strip. They keep its alpha but are shown without it.
    fn shades_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let parts = model::shades(self.color).into_iter().enumerate().map(|(n, color)| {
            let shown = rgba8(color).with_alpha(255);
            let edge = if color == self.color { c::WHITE } else { shown };
            self.swatch(("color-shade", n), color, cx).rounded(px(0.0)).bg(hsla(shown)).border_color(hsla(edge)).flex_1().h_full()
        });
        let outline = canvas(|_, _, _| {}, |b, _, window, _| paint_outline(b, window)).absolute().inset_0();
        row(tr(h::ColorPickerWindow_Shades)).child(div().relative().flex_1().min_w_0().h(px(COLORS_HEIGHT)).flex().child(outline).children(parts.collect::<Vec<_>>()))
    }

    /// A tab of the palettes.
    fn palette_tab(&self, id: &'static str, name: &'static str, recent: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = self.recent_selected == recent;
        let tab = sharex_ui::a11y::radio_button(div().id(id), name, on)
            .h_full()
            .px(px(PADDING))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .cursor_pointer()
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| if on { d.bg(hsla(c::CHROME)).text_color(hsla(c::WHITE)) } else { d.text_color(hsla(c::TEXT_DIM)).hover(|s| s.text_color(hsla(c::TEXT))) })
            .child(name);
        sharex_ui::focus::tab_stop(tab, true, p).on_click(cx.listener(move |this, _, _, cx| this.set_palette(recent, cx)))
    }

    /// The panel with the recent or the standard colors.
    fn palettes(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let colors = if self.recent_selected { recent_colors(cx) } else { cc::STANDARD_COLORS.map(|[r, g, b]| [r, g, b, 255]).to_vec() };
        let place = |n: usize| {
            let place = match colors.get(n) {
                Some(color) => self.swatch(("palette-color", n), *color, cx),
                // The places that are still free show where the next colors go.
                None => div().id(("palette-color", n)).rounded(px(3.0)).scaled_border(1.0).border_color(hsla(c::HOVER)),
            };
            place.flex_none().size(px(SWATCH))
        };
        let mut places = (0..model::RECENT_COLORS_MAX).map(place).collect::<Vec<_>>().into_iter();
        let rows = (0..model::RECENT_COLORS_MAX.div_ceil(SWATCHES_IN_ROW)).map(|_| div().flex().gap(px(SWATCH_GAP)).children(places.by_ref().take(SWATCHES_IN_ROW).collect::<Vec<_>>()));
        let rows = div().debug_selector(|| "palette-colors".into()).flex().flex_col().gap(px(SWATCH_GAP)).children(rows.collect::<Vec<_>>());
        let tabs = div()
            .flex_none()
            .h(px(STRIP_HEIGHT))
            .flex()
            .bg(hsla(STRIP))
            .child(self.palette_tab("palette-recent", tr(h::ColorPickerWindow_Recent_colors), true, p, cx))
            .child(self.palette_tab("palette-standard", tr(h::ColorPickerWindow_Standard_colors), false, p, cx));
        div().flex_none().h(px(PALETTE_HEIGHT)).flex().flex_col().bg(hsla(c::CHROME)).child(tabs).child(div().p(px(PADDING)).child(rows))
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // `OnKeyDown`: Escape closes the window.
        if e.keystroke.key == "escape" {
            cx.stop_propagation();
            self.close(window, cx);
        }
    }
}

impl Render for ColorPickerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let theme = Theme::get(cx).clone();
        let p = palette(cx);

        let title_icon: sharex_media_ui::TitleIcon = std::rc::Rc::new(crate::app_icon::render_image);
        let paste = tool_button("pick-clipboard", i::CLIPBOARD_PASTE, tr(h::ColorPickerWindow_Pick_from_clipboard), true, false, cx.listener(|this, _, window, cx| this.pick_from_clipboard(window, cx)));
        let pick = frame::main_button("pick-screen", tr(h::ColorPickerWindow_Pick_from_screen), i::SCREEN_COLOR_PICKER, true, &p).on_click(cx.listener(|this, _, window, cx| this.pick_from_screen(window, cx)));
        let actions = div().flex_none().flex().items_center().gap(px(6.0)).mr(px(10.0)).child(paste).child(pick);
        let title_bar = frame::fixed_title_bar(Some(&title_icon), tr(h::ColorPickerWindow_Title).to_owned(), actions.into_any_element(), Self::close, window, cx);

        let mode = div()
            .h(px(FIELD_HEIGHT))
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_color(hsla(c::TEXT_DIM)).child(tr(h::ColorPickerWindow_Color_mode)))
            .child(self.mode_buttons(&p, cx));
        let area = div()
            .flex_none()
            .h(px(TOP_HEIGHT))
            .p(px(PADDING))
            .flex()
            .flex_col()
            .gap(px(AREA_GAP))
            .bg(hsla(c::CHROME))
            .child(div().debug_selector(|| "color-area".into()).flex_none().child(self.area(cx)))
            .child(mode);
        let left = div().flex_none().w(px(PANEL_WIDTH)).flex().flex_col().gap(px(GUTTER)).child(area).child(self.palettes(&p, cx));

        let rgb = [Field::Red, Field::Green, Field::Blue];
        let hsb = [Field::Hue, Field::Saturation, Field::Brightness];
        let hsl = [Field::HslHue, Field::HslSaturation, Field::Lightness];
        let cmyk = [Field::Cyan, Field::Magenta, Field::Yellow, Field::Key];
        let rows = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(self.alpha_row(&p, window, cx))
            .child(self.shades_row(cx))
            .child(self.value_row(Field::Hex.label(), &[Field::Hex], 2, tr(h::ColorPickerWindow_Copy_hexadecimal), window, cx))
            .child(self.value_row(tr(h::ColorPickerWindow_RGB), &rgb, 1, tr(h::ColorPickerWindow_Copy_RGB), window, cx))
            .child(self.value_row(tr(h::ColorPickerWindow_HSB), &hsb, 3, tr(h::ColorPickerWindow_Copy_HSB), window, cx))
            .child(self.value_row(tr(h::ColorPickerWindow_HSL), &hsl, 6, tr(h::ColorPickerWindow_Copy_HSL), window, cx))
            .child(self.value_row(tr(h::ColorPickerWindow_CMYK), &cmyk, 4, tr(h::ColorPickerWindow_Copy_CMYK), window, cx))
            .child(self.value_row(Field::Decimal.label(), &[Field::Decimal], 5, tr(h::ColorPickerWindow_Copy_decimal), window, cx));
        let copy_all = controls::button_frame("color-copy-all", tr(h::ColorPickerWindow_Copy_all_details), None)
            .debug_selector(|| "color-copy-all".into())
            .h(px(28.0))
            .gap(px(7.0))
            .child(icon(self.copy_icon(0), 15.0, c::TEXT))
            .child(tr(h::ColorPickerWindow_Copy_all_details));
        let copy_all = sharex_ui::focus::tab_stop(copy_all, true, &p).on_click(cx.listener(|this, _, _, cx| this.copy(0, cx)));
        let right = div().flex_1().min_w_0().p(px(PADDING)).flex().flex_col().justify_between().bg(hsla(c::CHROME)).child(self.preview(&p, cx)).child(rows).child(copy_all);

        let root = div().id("color-picker").track_focus(&self.focus).map(sharex_ui::focus::tab_navigation);
        let picker = frame::root(root, &theme)
            .on_key_down(cx.listener(Self::on_key_down))
            .child(title_bar)
            .child(div().flex_1().min_h_0().mt(px(LINE)).flex().gap(px(GUTTER)).child(left).child(right));
        // The frame the window draws itself on Linux.
        own_frame::frame(window, false, picker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_show_the_color_as_set_color_does() {
        let c = [255, 128, 0, 200];
        assert_eq!(field_text(Field::Hex, c), "#FF8000");
        assert_eq!(field_text(Field::Decimal, c), "16744448");
        assert_eq!(field_text(Field::Alpha, c), "200");
        assert_eq!(field_text(Field::Hue, c), "30");
        assert_eq!(field_text(Field::Magenta, c), "50");
    }

    #[test]
    fn number_boxes_clamp_and_skip_text() {
        assert_eq!(parse_number("300", 255), Some(255));
        assert_eq!(parse_number(" 12 ", 255), Some(12));
        assert_eq!(parse_number("-4", 100), Some(0));
        assert_eq!(parse_number("", 100), None);
        assert_eq!(parse_number("abc", 100), None);
    }

    #[test]
    fn the_hex_box_reads_rgb_or_rgba() {
        assert_eq!(parse_hex_box("#FF8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_hex_box("FF800080"), Some([255, 128, 0, 128]));
        assert_eq!(parse_hex_box("#FF80"), None);
    }

    #[test]
    fn edited_boxes_give_the_color() {
        let values = |f: Field| match f {
            Field::Red => 10,
            Field::Green => 20,
            Field::Blue => 30,
            Field::Alpha => 40,
            Field::Hue => 0,
            Field::Saturation => 100,
            Field::Brightness => 100,
            Field::HslHue => 120,
            Field::HslSaturation => 100,
            Field::Lightness => 50,
            Field::Cyan | Field::Magenta | Field::Yellow => 0,
            Field::Key => 100,
            Field::Decimal => 0x010203,
            _ => 0,
        };
        assert_eq!(color_from_fields(Field::Green, values, ""), Some([10, 20, 30, 40]));
        assert_eq!(color_from_fields(Field::Hue, values, ""), Some([255, 0, 0, 40]));
        assert_eq!(color_from_fields(Field::Lightness, values, ""), Some([0, 255, 0, 40]));
        assert_eq!(color_from_fields(Field::Key, values, ""), Some([0, 0, 0, 40]));
        assert_eq!(color_from_fields(Field::Decimal, values, ""), Some([1, 2, 3, 255]));
        assert_eq!(color_from_fields(Field::Hex, values, "#0A141E"), Some([10, 20, 30, 255]));
    }

    #[gpui::test]
    fn everything_fits_the_window(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui::component::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Light);
            // As many as there can be: two full rows.
            cx.set_global(RecentColors((0..32).map(Rgba8::rgb).collect()));
        });
        let (_, cx) = cx.add_window_view(|window, cx| ColorPickerWindow::new(TaskSettings::default(), true, Default::default(), window, cx));
        // The client area starts inside the frame, where the window draws one.
        let ring = px(cx.update(|window, _| own_frame::ring(window)));
        cx.simulate_resize(size(px(WIDTH) + ring * 2.0, px(HEIGHT) + ring * 2.0));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let mut bounds = |id| cx.debug_bounds(id).unwrap();
        let (copy, area) = (bounds("color-copy-all"), bounds("color-area"));
        assert_eq!((copy.bottom(), copy.right()), (ring + px(HEIGHT - PADDING), ring + px(WIDTH - PADDING)));
        assert_eq!((area.size.width, area.size.height), (px(AREA_WIDTH), px(AREA_HEIGHT)));
        let colors = bounds("palette-colors");
        assert_eq!((colors.bottom(), colors.right()), (ring + px(HEIGHT - PADDING), area.right()));
    }

    #[test]
    fn a_press_finds_its_part_of_the_area() {
        assert_eq!(part_at((331.0, 299.0)), Some(Part::Box));
        assert_eq!(part_at((344.0, 0.0)), Some(Part::Slider));
        assert_eq!((part_at((338.0, 10.0)), part_at((10.0, 300.0))), (None, None));
        assert_eq!((alpha_at(-20.0), alpha_at(121.5), alpha_at(243.0), alpha_at(500.0)), (0, 128, 255, 255));
    }

    #[test]
    fn the_color_models_have_a_letter_for_each_box() {
        assert_eq!([h::ColorPickerWindow_RGB, h::ColorPickerWindow_HSB, h::ColorPickerWindow_HSL, h::ColorPickerWindow_CMYK].map(|k| tr(k).chars().count()), [3, 3, 3, 4]);
    }

    #[test]
    fn copy_menu_texts() {
        let c = [255, 128, 0, 255];
        assert_eq!(copy_text(1, c), "255, 128, 0");
        assert_eq!(copy_text(2, c), "#FF8000");
        assert_eq!(copy_text(3, c), "30.1°, 100.0%, 100.0%");
        assert_eq!(copy_text(4, c), "0.0%, 49.8%, 100.0%, 0.0%");
        assert_eq!(copy_text(5, c), "16744448");
        assert_eq!(copy_text(6, c), "30.1°, 100.0%, 50.0%");
    }
}
