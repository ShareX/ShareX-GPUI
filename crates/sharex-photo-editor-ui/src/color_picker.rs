//! The colour picker (`UI/Dialogs/ColorPickerDialog.cs`), shared by both editors: a 256px field and a strip, the
//! chosen HSB, RGB or Lab component along the strip and the other two across the field, the new and current colours,
//! a warning with the nearest web colour, the HSB, RGB, Lab and CMYK values and the hex, web colours only, and the
//! opacity. [`pick_color_with_swatches`] opens it as `ColorPickerDialog.ShowAsync`.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::component::input::{InputEvent, InputState};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, px,
};
use sharex_l10n::{photo_editor as s, tr};
pub use sharex_photo_editor::color::Color;
use sharex_photo_editor::imaging::color_math as cm;
use sharex_theme::Rgba8;
use sharex_theme::photo_editor::colors as c;
use sharex_ui::{hsla, icon};

use crate::controls;
use sharex_ui::text_undo::SetText as _;

const FIELD_SIZE: usize = 256;
const STRIP_WIDTH: usize = 20;
const STRIP_ARROW: f32 = 7.0;
const FIELD_MARKER: f32 = 12.0;
const LAB_AXIS_OFFSET: f32 = 128.0;
const LAB_AXIS_RANGE: f32 = 255.0;
const WEB_STEPS: f32 = 5.0;
/// The field's and the swatches' border.
const FRAME: Rgba8 = Rgba8::rgb(0x1A1A1A);
/// The dialog's client width without Add to Swatches, measured on the reference at 100%. The window sizes to its
/// content (`DialogBuilder.AutoWidth`), so this is only its width until the content has been measured.
pub const DIALOG_WIDTH: f32 = 568.0;

/// What runs along the strip (`PickMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PickMode {
    Hue,
    Saturation,
    Brightness,
    Red,
    Green,
    Blue,
    LabL,
    LabA,
    LabB,
}

/// The picker's colour and how it is being picked (`ColorPickerControl`'s state).
#[derive(Clone, Debug)]
pub struct Picker {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub a: f32,
    pub mode: PickMode,
    pub web_only: bool,
    /// The pointer's place while picking, so rounding and gamut clipping don't make the markers jump.
    picked: Option<(f32, f32, f32)>,
}

/// The values the boxes show (`Refresh`), rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Values {
    pub h: i32,
    pub s: i32,
    pub v: i32,
    pub r: i32,
    pub g: i32,
    pub b: i32,
    pub lab_l: i32,
    pub lab_a: i32,
    pub lab_b: i32,
    pub c: i32,
    pub m: i32,
    pub y: i32,
    pub k: i32,
    pub alpha: i32,
}

fn snap_channel(value: f32) -> f32 {
    (value * WEB_STEPS).round_ties_even() / WEB_STEPS
}

/// `NearestWebColor`.
pub fn nearest_web_color(c: Color) -> Color {
    let snap = |ch: u8| ((ch as f32 / 255.0 * WEB_STEPS).round_ties_even() * 255.0 / WEB_STEPS) as u8;
    Color::rgba(snap(c.r), snap(c.g), snap(c.b), c.a)
}

fn lab_axis(position: f32) -> f32 {
    position * LAB_AXIS_RANGE - LAB_AXIS_OFFSET
}

fn lab_position(value: f32) -> f32 {
    (value + LAB_AXIS_OFFSET) / LAB_AXIS_RANGE
}

/// .NET's `Math.Round` (to even).
fn round_even(x: f64) -> i32 {
    x.round_ties_even() as i32
}

impl Picker {
    pub fn new(initial: Color) -> Picker {
        let mut p = Picker { h: 0.0, s: 0.0, v: 0.0, a: 1.0, mode: PickMode::Hue, web_only: false, picked: None };
        p.set_color(initial);
        p
    }

    /// `Color`.
    pub fn color(&self) -> Color {
        cm::from_hsv(self.h, self.s, self.v, (self.a * 255.0).round_ties_even() as u8)
    }

    /// `SetColor`.
    pub fn set_color(&mut self, color: Color) {
        self.picked = None;
        self.set_rgb(color.r as f32 / 255.0, color.g as f32 / 255.0, color.b as f32 / 255.0);
        self.a = color.a as f32 / 255.0;
        self.snap_to_web();
    }

    /// `SetRgb`: keeps the hue and saturation that black, white and greys can't express.
    fn set_rgb(&mut self, r: f32, g: f32, b: f32) {
        let (h, s, v) = cm::rgb_to_hsv(r, g, b);
        if s > 0.001 {
            self.h = h;
        }
        if v > 0.001 {
            self.s = s;
        }
        self.v = v;
    }

    fn snap_to_web(&mut self) {
        if !self.web_only {
            return;
        }
        let web = nearest_web_color(self.color());
        self.set_rgb(web.r as f32 / 255.0, web.g as f32 / 255.0, web.b as f32 / 255.0);
    }

    /// The Only Web Colors box.
    pub fn set_web_only(&mut self, on: bool) {
        self.web_only = on;
        self.picked = None;
        self.snap_to_web();
    }

    /// A mode's radio button.
    pub fn set_mode(&mut self, mode: PickMode) {
        self.mode = mode;
        self.picked = None;
    }

    /// `ColorAt`: the colour at a strip place and a field place, all 0..1 with y up.
    pub fn color_at(&self, strip: f32, x: f32, y: f32) -> (f32, f32, f32) {
        let (r, g, b) = match self.mode {
            PickMode::Hue => cm::hsv_to_rgb(strip * 360.0, x, y),
            PickMode::Saturation => cm::hsv_to_rgb(x * 360.0, strip, y),
            PickMode::Brightness => cm::hsv_to_rgb(x * 360.0, y, strip),
            PickMode::Red => (strip, y, x),
            PickMode::Green => (y, strip, x),
            PickMode::Blue => (x, y, strip),
            PickMode::LabL => cm::lab_to_rgb(strip * 100.0, lab_axis(x), lab_axis(y)),
            PickMode::LabA => cm::lab_to_rgb(y * 100.0, lab_axis(strip), lab_axis(x)),
            PickMode::LabB => cm::lab_to_rgb(y * 100.0, lab_axis(x), lab_axis(strip)),
        };
        if self.web_only { (snap_channel(r), snap_channel(g), snap_channel(b)) } else { (r, g, b) }
    }

    /// `CurrentPosition`: the inverse of [`Picker::color_at`] for the colour now.
    pub fn current_position(&self) -> (f32, f32, f32) {
        if let Some(p) = self.picked {
            return p;
        }
        let c = self.color();
        let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
        let (l, la, lb) = cm::rgb_to_lab(r, g, b);
        match self.mode {
            PickMode::Hue => (self.h / 360.0, self.s, self.v),
            PickMode::Saturation => (self.s, self.h / 360.0, self.v),
            PickMode::Brightness => (self.v, self.h / 360.0, self.s),
            PickMode::Red => (r, b, g),
            PickMode::Green => (g, b, r),
            PickMode::Blue => (b, r, g),
            PickMode::LabL => (l / 100.0, lab_position(la), lab_position(lb)),
            PickMode::LabA => (lab_position(la), lab_position(lb), l / 100.0),
            PickMode::LabB => (lab_position(lb), lab_position(la), l / 100.0),
        }
    }

    /// `PickField` at a place in the field's pixels.
    pub fn pick_field(&mut self, px: f32, py: f32) {
        let x = (px / (FIELD_SIZE - 1) as f32).clamp(0.0, 1.0);
        let y = (1.0 - py / (FIELD_SIZE - 1) as f32).clamp(0.0, 1.0);
        let strip = self.current_position().0;
        self.apply_picked((strip, x, y));
    }

    /// `PickStrip` at a height in the strip's pixels.
    pub fn pick_strip(&mut self, py: f32) {
        let (_, x, y) = self.current_position();
        self.apply_picked(((1.0 - py / (FIELD_SIZE - 1) as f32).clamp(0.0, 1.0), x, y));
    }

    fn apply_picked(&mut self, position: (f32, f32, f32)) {
        self.picked = Some(position);
        let (strip, x, y) = position;
        if self.web_only || self.mode > PickMode::Brightness {
            let (r, g, b) = self.color_at(strip, x, y);
            self.set_rgb(r, g, b);
        } else {
            // Hue, saturation and brightness are kept as they are, so the hue survives on black and grey.
            (self.h, self.s, self.v) = match self.mode {
                PickMode::Hue => (strip * 360.0, x, y),
                PickMode::Saturation => (x * 360.0, strip, y),
                _ => (x * 360.0, y, strip),
            };
        }
    }

    fn after_box_edit(&mut self) {
        self.picked = None;
        self.snap_to_web();
    }

    /// The H, S or B box.
    pub fn set_hsb(&mut self, h: Option<f32>, s: Option<f32>, v: Option<f32>) {
        if let Some(h) = h {
            self.h = h;
        }
        if let Some(s) = s {
            self.s = s / 100.0;
        }
        if let Some(v) = v {
            self.v = v / 100.0;
        }
        self.after_box_edit();
    }

    /// `FromRgbBoxes`.
    pub fn from_rgb(&mut self, r: f32, g: f32, b: f32) {
        self.set_rgb(r / 255.0, g / 255.0, b / 255.0);
        self.after_box_edit();
    }

    /// `FromLabBoxes`.
    pub fn from_lab(&mut self, l: f32, a: f32, b: f32) {
        let (r, g, bl) = cm::lab_to_rgb(l, a, b);
        self.set_rgb(r, g, bl);
        self.after_box_edit();
    }

    /// `FromCmykBoxes`.
    pub fn from_cmyk(&mut self, c: f32, m: f32, y: f32, k: f32) {
        let keep = 1.0 - k / 100.0;
        self.set_rgb((1.0 - c / 100.0) * keep, (1.0 - m / 100.0) * keep, (1.0 - y / 100.0) * keep);
        self.after_box_edit();
    }

    /// `ApplyHex`: a hex colour, keeping the opacity.
    pub fn apply_hex(&mut self, text: &str) -> bool {
        let Some(parsed) = cm::try_parse_hex(text) else { return false };
        let alpha = self.color().a;
        self.set_color(Color::rgba(parsed.r, parsed.g, parsed.b, alpha));
        true
    }

    /// `Refresh`'s values.
    pub fn values(&self) -> Values {
        let c = self.color();
        let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
        let (l, la, lb) = cm::rgb_to_lab(r, g, b);
        let black = 1.0 - r.max(g.max(b));
        let ink = if black < 1.0 { 1.0 - black } else { 1.0 };
        let on = if black < 1.0 { 1.0 } else { 0.0 };
        Values {
            h: round_even(self.h as f64),
            s: round_even((self.s * 100.0) as f64),
            v: round_even((self.v * 100.0) as f64),
            r: c.r as i32,
            g: c.g as i32,
            b: c.b as i32,
            lab_l: round_even(l as f64),
            lab_a: round_even(la.clamp(-128.0, 127.0) as f64),
            lab_b: round_even(lb.clamp(-128.0, 127.0) as f64),
            c: round_even(((ink - r) / ink * 100.0 * on) as f64),
            m: round_even(((ink - g) / ink * 100.0 * on) as f64),
            y: round_even(((ink - b) / ink * 100.0 * on) as f64),
            k: round_even((black * 100.0) as f64),
            alpha: round_even((self.a * 100.0) as f64),
        }
    }

    /// The hex box's text (`ToHex(c, c.Alpha < 255)`, lower case).
    pub fn hex(&self) -> String {
        let c = self.color();
        cm::to_hex(c, c.a < 255).to_lowercase()
    }

    /// `RenderField`'s pixels (`PackUnpremul` of [`Picker::color_at`]), BGRA rows.
    pub fn field_pixels(&self, strip: f32) -> Vec<u8> {
        let mut out = Vec::with_capacity(FIELD_SIZE * FIELD_SIZE * 4);
        let n = (FIELD_SIZE - 1) as f32;
        for py in 0..FIELD_SIZE {
            for px in 0..FIELD_SIZE {
                let (r, g, b) = self.color_at(strip, px as f32 / n, 1.0 - py as f32 / n);
                push_bgra(&mut out, r, g, b);
            }
        }
        out
    }

    /// `RenderStrip`'s pixels; the hue strip is always the whole spectrum.
    pub fn strip_pixels(&self, x: f32, y: f32) -> Vec<u8> {
        let hue = self.mode == PickMode::Hue;
        let mut out = Vec::with_capacity(STRIP_WIDTH * FIELD_SIZE * 4);
        let n = (FIELD_SIZE - 1) as f32;
        for py in 0..FIELD_SIZE {
            let position = 1.0 - py as f32 / n;
            let (r, g, b) = if hue { self.color_at(position, 1.0, 1.0) } else { self.color_at(position, x, y) };
            for _ in 0..STRIP_WIDTH {
                push_bgra(&mut out, r, g, b);
            }
        }
        out
    }
}

fn push_bgra(out: &mut Vec<u8>, r: f32, g: f32, b: f32) {
    let p = sharex_photo_editor::color::pack_unpremul(r, g, b, 1.0);
    out.extend_from_slice(&[p as u8, (p >> 8) as u8, (p >> 16) as u8, 255]);
}

fn to_hsla(c: Color) -> gpui::Hsla {
    hsla(crate::controls::color8(c))
}

/// The boxes, in the order of their rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoxId {
    H,
    S,
    V,
    R,
    G,
    B,
    L,
    LabA,
    LabB,
    C,
    M,
    Y,
    K,
    Alpha,
}

impl BoxId {
    /// Typed text as the box's value: a finite number, rounded, within the range (`NumericUpDown` takes nothing else).
    fn parse(self, text: &str) -> Option<i32> {
        let n = text.parse::<f64>().ok().filter(|n| n.is_finite())?;
        let (min, max) = self.range();
        (n >= min as f64 && n <= max as f64).then_some(n.round_ties_even() as i32)
    }

    const ALL: [BoxId; 14] = [BoxId::H, BoxId::S, BoxId::V, BoxId::R, BoxId::G, BoxId::B, BoxId::L, BoxId::LabA, BoxId::LabB, BoxId::C, BoxId::M, BoxId::Y, BoxId::K, BoxId::Alpha];

    fn range(self) -> (i32, i32) {
        match self {
            BoxId::H => (0, 360),
            BoxId::R | BoxId::G | BoxId::B => (0, 255),
            BoxId::LabA | BoxId::LabB => (-128, 127),
            _ => (0, 100),
        }
    }

    fn shown(self, v: &Values) -> i32 {
        match self {
            BoxId::H => v.h,
            BoxId::S => v.s,
            BoxId::V => v.v,
            BoxId::R => v.r,
            BoxId::G => v.g,
            BoxId::B => v.b,
            BoxId::L => v.lab_l,
            BoxId::LabA => v.lab_a,
            BoxId::LabB => v.lab_b,
            BoxId::C => v.c,
            BoxId::M => v.m,
            BoxId::Y => v.y,
            BoxId::K => v.k,
            BoxId::Alpha => v.alpha,
        }
    }
}

/// What the field shows: the mode, the strip's value (its bits) and web colours only.
type FieldKey = (PickMode, u32, bool);
/// What the strip shows: the mode, the field's place (its bits, 0 for the hue strip) and web colours only.
type StripKey = (PickMode, u32, u32, bool);

/// The picker as the dialog's body.
pub struct ColorPickerView {
    pub picker: Rc<RefCell<Picker>>,
    current: Color,
    /// Hex typed and not yet applied: the box's blur or Enter applies it, and so does OK (the dialog's press comes
    /// before the blur reaches the box); Reset drops it.
    pending_hex: Rc<RefCell<Option<String>>>,
    boxes: Vec<(BoxId, Entity<InputState>, Subscription)>,
    hex: Entity<InputState>,
    _hex_subscription: Subscription,
    alpha_slider: controls::SliderState,
    alpha_focus: gpui::FocusHandle,
    field: Option<(FieldKey, Arc<RenderImage>)>,
    strip: Option<(StripKey, Arc<RenderImage>)>,
    retired: Vec<Arc<RenderImage>>,
    drag: Option<bool>,
    /// Where the field or strip being dragged was (its pixels' origin in the window).
    drag_origin: Option<gpui::Point<gpui::Pixels>>,
    /// The boxes whose typed values stay as entered (`Refresh(keep)`), until the next refresh.
    keep: Vec<BoxId>,
    /// Each box's value (`NumericUpDown.Value`): what it last took, typed or shown; text that isn't a number in its
    /// range leaves it as it was.
    box_values: [i32; 14],
    /// Reset, the mode buttons and the web colours box take the keyboard (Tab, and a press moves it to them).
    reset_focus: gpui::FocusHandle,
    mode_focus: Vec<gpui::FocusHandle>,
    web_focus: gpui::FocusHandle,
    shown: Option<Values>,
    shown_hex: String,
    /// Add to Swatches, shown when an editor opened the picker (`host != null`): it takes the colour picked so far.
    add_to_swatches: Option<Rc<dyn Fn(Color, &mut App)>>,
    add_focus: gpui::FocusHandle,
}

impl ColorPickerView {
    pub fn new(picker: Rc<RefCell<Picker>>, current: Color, pending_hex: Rc<RefCell<Option<String>>>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut boxes = Vec::new();
            for id in BoxId::ALL {
                let input = cx.new(|cx| InputState::new(window, cx));
                let sub = cx.subscribe_in(&input, window, move |v: &mut ColorPickerView, input, e: &InputEvent, window, cx| match e {
                    // Text that is a number in the box's range is its value at once; other text leaves the value.
                    InputEvent::Change => {
                        if let Some(n) = id.parse(input.read(cx).value().trim()) {
                            v.box_changed(id, n, window, cx);
                        }
                    }
                    // `OnLostFocus` shows the value again over text that wasn't one.
                    InputEvent::Blur => {
                        let value = v.box_values[id as usize];
                        if id.parse(input.read(cx).value().trim()) != Some(value) {
                            input.set_text(value.to_string(), window, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                });
                boxes.push((id, input, sub));
            }
            let hex = cx.new(|cx| InputState::new(window, cx));
            let hex_sub = cx.subscribe_in(&hex, window, |v: &mut ColorPickerView, hex, e: &InputEvent, window, cx| {
                let _ = window;
                match e {
                    InputEvent::Change => *v.pending_hex.borrow_mut() = Some(hex.read(cx).value().to_string()),
                    // `LostFocus` applies the hex (Enter does too, before the dialog takes it).
                    InputEvent::Blur => {
                        v.apply_pending_hex();
                        cx.notify();
                    }
                    _ => {}
                }
            });
            ColorPickerView {
                picker,
                current,
                pending_hex,
                boxes,
                hex,
                _hex_subscription: hex_sub,
                alpha_slider: Default::default(),
                alpha_focus: cx.focus_handle().tab_stop(true),
                field: None,
                strip: None,
                retired: Vec::new(),
                drag: None,
                drag_origin: None,
                keep: Vec::new(),
                box_values: [0; 14],
                reset_focus: cx.focus_handle().tab_stop(true),
                mode_focus: (0..9).map(|_| cx.focus_handle().tab_stop(true)).collect(),
                web_focus: cx.focus_handle().tab_stop(true),
                shown: None,
                shown_hex: String::new(),
                add_to_swatches: None,
                add_focus: cx.focus_handle().tab_stop(true),
            }
        })
    }

    /// `ApplyHex` of the text typed since it last applied.
    /// Applies the hex being typed. A press that picks another color calls it first: the box only loses the focus after
    /// the press, and would put its hex over the pick.
    fn apply_pending_hex(&mut self) {
        let Some(text) = self.pending_hex.borrow_mut().take() else { return };
        if self.picker.borrow_mut().apply_hex(&text) {
            self.shown = None;
            self.shown_hex.clear();
        }
    }

    /// A box took a value in its range (`ValueChanged`): the colour from it and its group's other boxes' values.
    fn box_changed(&mut self, id: BoxId, n: i32, _window: &mut Window, cx: &mut Context<Self>) {
        if self.box_values[id as usize] == n {
            return;
        }
        self.box_values[id as usize] = n;
        let n = n as f32;
        let values = self.box_values;
        let get = |b: BoxId| -> f32 { values[b as usize] as f32 };
        {
            let mut p = self.picker.borrow_mut();
            match id {
                BoxId::H => p.set_hsb(Some(n), None, None),
                BoxId::S => p.set_hsb(None, Some(n), None),
                BoxId::V => p.set_hsb(None, None, Some(n)),
                BoxId::R | BoxId::G | BoxId::B => p.from_rgb(get(BoxId::R), get(BoxId::G), get(BoxId::B)),
                BoxId::L | BoxId::LabA | BoxId::LabB => p.from_lab(get(BoxId::L), get(BoxId::LabA), get(BoxId::LabB)),
                BoxId::C | BoxId::M | BoxId::Y | BoxId::K => p.from_cmyk(get(BoxId::C), get(BoxId::M), get(BoxId::Y), get(BoxId::K)),
                BoxId::Alpha => p.a = n / 100.0,
            }
        }
        // The typed Lab and CMYK values stay as entered; most have no exact RGB colour.
        self.keep = match id {
            BoxId::L | BoxId::LabA | BoxId::LabB => vec![BoxId::L, BoxId::LabA, BoxId::LabB],
            BoxId::C | BoxId::M | BoxId::Y | BoxId::K => vec![BoxId::C, BoxId::M, BoxId::Y, BoxId::K],
            _ => vec![id],
        };
        cx.notify();
    }

    /// The boxes and the hex brought up to the colour, but for those being typed in and those kept.
    fn sync_boxes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.picker.borrow().values();
        let hex = self.picker.borrow().hex();
        if self.shown != Some(values) {
            for (id, input, _) in &self.boxes {
                if self.keep.contains(id) {
                    continue;
                }
                let value = id.shown(&values);
                self.box_values[*id as usize] = value;
                let text = value.to_string();
                if input.read(cx).value().trim() != text {
                    input.set_text(text, window, cx);
                }
            }
            self.shown = Some(values);
        }
        self.keep.clear();
        if self.shown_hex != hex && !self.hex.read(cx).focus_handle(cx).is_focused(window) {
            self.hex.set_text(hex.clone(), window, cx);
            self.shown_hex = hex;
        }
    }

    fn image(pixels: Vec<u8>, width: usize) -> Option<Arc<RenderImage>> {
        let image = image::RgbaImage::from_raw(width as u32, FIELD_SIZE as u32, pixels)?;
        Some(Arc::new(RenderImage::new([image::Frame::new(image)])))
    }

    fn number_box(&self, id: BoxId, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let input = self.boxes.iter().find(|(b, _, _)| *b == id).map(|(_, i, _)| i.clone()).expect("a box");
        // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
        sharex_ui::text_undo::number_box(&input, cx);
        let focus = input.read(cx).focus_handle(cx);
        let keys = input.clone();
        controls::field(&focus, window, cx)
            .flex_none()
            .w(px(width))
            .h(px(22.0))
            .overflow_hidden()
            // Up and Down step by 1 (`Increment`); Enter over text that isn't a value puts the value back and goes no
            // further, as `NumericUpDown` handles it when its commit fails, so the dialog's OK doesn't take it.
            .capture_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                let value = v.box_values[id as usize];
                match e.keystroke.key.as_str() {
                    "up" | "down" => {
                        cx.stop_propagation();
                        let (min, max) = id.range();
                        let next = (value + if e.keystroke.key == "up" { 1 } else { -1 }).clamp(min, max);
                        keys.set_text(next.to_string(), window, cx);
                        v.box_changed(id, next, window, cx);
                    }
                    "enter" if id.parse(keys.read(cx).value().trim()).is_none() => {
                        cx.stop_propagation();
                        keys.set_text(value.to_string(), window, cx);
                    }
                    _ => {}
                }
            }))
            .child(sharex_ui::text_menu::input(gpui::component::Sizable::with_size(sharex_ui::fields::input(&input), gpui::component::Size::XSmall), &input))
            .into_any_element()
    }

    fn radio(&self, label: &'static str, mode: PickMode, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.mode_focus[mode as usize].clone();
        let to_focus = focus.clone();
        let checked = self.picker.borrow().mode == mode;
        let accent = crate::controls::accent_border(cx);
        let glyph = div().flex_none().size(px(14.0)).rounded_full().flex().items_center().justify_center().map(|d| {
            if checked { d.bg(hsla(accent)).child(div().size(px(6.0)).rounded_full().bg(hsla(Rgba8::rgb(0x000000)))) } else { d.scaled_border(1.0).border_color(hsla(c::TEXT_DIM)) }
        });
        div()
            .id(SharedString::from(format!("pe-picker-mode-{mode:?}")))
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&to_focus, cx))
            .flex()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            // A radio button's label is white, checked or not (measured on the reference: 255 against the text's 217).
            .text_color(hsla(c::WHITE))
            .child(glyph)
            .child(label)
            // A change of mode (`IsCheckedChanged`, so not a press on the checked one) refreshes every box and the hex.
            .on_click(cx.listener(move |v, _, _, cx| {
                if v.picker.borrow().mode == mode {
                    return;
                }
                v.picker.borrow_mut().set_mode(mode);
                v.shown = None;
                v.shown_hex.clear();
                cx.notify();
            }))
            .on_key_down(|e: &gpui::KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") {
                    cx.stop_propagation();
                }
            })
            .into_any_element()
    }
}

impl Render for ColorPickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
        self.sync_boxes(window, cx);
        let picker = self.picker.borrow().clone();
        let color = picker.color();
        let (strip, x, y) = picker.current_position();
        // `RenderField` and `RenderStrip`, made again only when what they show changes.
        let field_key = (picker.mode, strip.to_bits(), picker.web_only);
        if self.field.as_ref().is_none_or(|(k, _)| *k != field_key)
            && let Some(image) = Self::image(picker.field_pixels(strip), FIELD_SIZE)
            && let Some((_, old)) = self.field.replace((field_key, image))
        {
            self.retired.push(old);
        }
        let hue = picker.mode == PickMode::Hue;
        let strip_key = (picker.mode, if hue { 0 } else { x.to_bits() }, if hue { 0 } else { y.to_bits() }, picker.web_only);
        if self.strip.as_ref().is_none_or(|(k, _)| *k != strip_key)
            && let Some(image) = Self::image(picker.strip_pixels(x, y), STRIP_WIDTH)
            && let Some((_, old)) = self.strip.replace((strip_key, image))
        {
            self.retired.push(old);
        }
        let n = (FIELD_SIZE - 1) as f32;
        let marker = if cm::luminance_of(color) > 0.6 { Rgba8::rgb(0x000000) } else { c::WHITE };
        let field_image = self.field.as_ref().map(|(_, i)| i.clone());
        let strip_image = self.strip.as_ref().map(|(_, i)| i.clone());
        // The drag follows the pointer anywhere while the button is down (`Pointer.Capture`).
        let drag_listener = {
            let view = cx.entity().downgrade();
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let up = view.clone();
                    window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left {
                            let _ = up.update(cx, |v, cx| {
                                if v.drag.take().is_some() {
                                    cx.notify();
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != gpui::DispatchPhase::Bubble {
                            return;
                        }
                        let _ = view.update(cx, |v, cx| {
                            let Some(on_field) = v.drag else { return };
                            if e.pressed_button != Some(MouseButton::Left) {
                                v.drag = None;
                            } else {
                                v.drag_to(on_field, e.position, cx);
                            }
                            cx.notify();
                        });
                    });
                },
            )
            .absolute()
            .size_0()
        };
        let field_origin = Rc::new(Cell::new(gpui::Point::<gpui::Pixels>::default()));
        let fo = field_origin.clone();
        let field = div()
            .id("pe-picker-field")
            .relative()
            .size(px(FIELD_SIZE as f32))
            .overflow_hidden()
            .cursor(gpui::CursorStyle::Crosshair)
            .child(canvas(move |b, _, _| fo.set(b.origin), |_, _, _, _| {}).absolute().inset_0())
            .children(field_image.map(|i| gpui::img(gpui::ImageSource::Render(i)).absolute().inset_0()))
            .child(
                div()
                    .absolute()
                    .left(px(x * n - FIELD_MARKER / 2.0))
                    .top(px((1.0 - y) * n - FIELD_MARKER / 2.0))
                    .size(px(FIELD_MARKER))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(hsla(marker)),
            )
            .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                v.apply_pending_hex();
                v.drag = Some(true);
                v.drag_origin = Some(field_origin.get());
                v.drag_to(true, e.position, cx);
                cx.notify();
            }));
        let strip_top = (1.0 - strip) * n - 5.0;
        let strip_origin = Rc::new(Cell::new(gpui::Point::<gpui::Pixels>::default()));
        let so = strip_origin.clone();
        let arrow = |right: bool| {
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
                    let points = if right {
                        [(x0 + STRIP_ARROW, y0), (x0, y0 + 5.0), (x0 + STRIP_ARROW, y0 + 10.0)]
                    } else {
                        [(x0, y0), (x0 + STRIP_ARROW, y0 + 5.0), (x0, y0 + 10.0)]
                    };
                    let mut path = gpui::PathBuilder::fill();
                    path.add_polygon(&points.map(|(x, y)| gpui::point(px(x), px(y))), true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, hsla(c::WHITE));
                    }
                },
            )
            .absolute()
            .top(px(strip_top))
            .w(px(STRIP_ARROW))
            .h(px(10.0))
        };
        let strip_host = div()
            .id("pe-picker-strip")
            .relative()
            .flex_none()
            .w(px(STRIP_WIDTH as f32 + STRIP_ARROW * 2.0))
            .h(px(FIELD_SIZE as f32))
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .child(canvas(move |b, _, _| so.set(b.origin), |_, _, _, _| {}).absolute().inset_0())
            .children(strip_image.map(|i| gpui::img(gpui::ImageSource::Render(i)).absolute().left(px(STRIP_ARROW)).top_0().w(px(STRIP_WIDTH as f32)).h(px(FIELD_SIZE as f32))))
            .child(arrow(false).left_0())
            .child(arrow(true).left(px(STRIP_ARROW + STRIP_WIDTH as f32)))
            .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                v.apply_pending_hex();
                v.drag = Some(false);
                v.drag_origin = Some(strip_origin.get());
                v.drag_to(false, e.position, cx);
                cx.notify();
            }));
        let pickers = div().flex().gap(px(4.0)).child(div().scaled_border(1.0).border_color(hsla(FRAME)).child(field)).child(strip_host);
        let web_only = picker.web_only;
        let view = cx.entity().downgrade();
        let web_box = controls::check_box("pe-picker-web", tr(s::ColorPickerDialog_OnlyWebColors), web_only, move |on, _, cx| {
            let _ = view.update(cx, |v, cx| {
                v.picker.borrow_mut().set_web_only(on);
                v.shown = None;
                v.shown_hex.clear();
                cx.notify();
            });
        });
        let alpha = picker.a * 100.0;
        let view = cx.entity().downgrade();
        let slider = controls::slider("pe-picker-alpha", &self.alpha_focus, &self.alpha_slider, alpha, 0.0, 100.0, move |value, _, cx| {
            let _ = view.update(cx, |v, cx| {
                // `ValueChanged`: only a new value refreshes.
                if v.picker.borrow().a == value / 100.0 {
                    return;
                }
                v.picker.borrow_mut().a = value / 100.0;
                v.shown = None;
                v.shown_hex.clear();
                cx.notify();
            });
        }, cx);
        let opacity = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(tr(s::EditorCommands_OpacityColon))
            .child(div().flex_1().child(slider))
            .child(self.number_box(BoxId::Alpha, 48.0, window, cx))
            .child("%");
        let web_focus = self.web_focus.clone();
        let web_row = div()
            .id("pe-picker-web-row")
            .track_focus(&self.web_focus)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&web_focus, cx))
            .on_key_down(|e: &gpui::KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") {
                    cx.stop_propagation();
                }
            })
            // The keyboard's click on the focused row toggles the box (a mouse click is the box's own).
            .on_click(cx.listener(|v, e: &gpui::ClickEvent, _, cx| {
                if e.is_keyboard() {
                    let on = !v.picker.borrow().web_only;
                    v.picker.borrow_mut().set_web_only(on);
                    v.shown = None;
                    v.shown_hex.clear();
                    cx.notify();
                }
            }))
            .min_h(px(32.0))
            .flex()
            .items_center()
            .child(web_box);
        let left = div().flex().flex_col().gap(px(8.0)).child(pickers).child(web_row).child(opacity);

        // The preview: new over current (pressing current restores it), the web warning, the actions.
        let current = self.current;
        let swatches = div()
            .flex()
            .flex_col()
            .items_center()
            .child(div().text_color(hsla(c::TEXT_DIM)).child(tr(s::ColorPickerDialog_New)))
            .child(
                div()
                    .scaled_border(1.0)
                    .border_color(hsla(FRAME))
                    .child(div().w(px(70.0)).h(px(34.0)).bg(to_hsla(color)))
                    .child(
                        div()
                            .id("pe-picker-current")
                            .w(px(70.0))
                            .h(px(34.0))
                            .bg(to_hsla(current))
                            .cursor_pointer()
                            .tip_styled(tr(s::ColorPickerDialog_RestoreCurrentTip), crate::window::tooltip_style())
                            .on_any_mouse_down(cx.listener(move |v, _, _, cx| {
                                v.apply_pending_hex();
                                v.picker.borrow_mut().set_color(current);
                                v.shown = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_color(hsla(c::TEXT_DIM)).child(tr(s::ColorPickerDialog_Current)));
        let web = nearest_web_color(color);
        let warning = (web != color).then(|| {
            div()
                .id("pe-picker-web-warning")
                .flex()
                .flex_col()
                .gap(px(3.0))
                .tip_styled(tr(s::ColorPickerDialog_NotWebColorTip), crate::window::tooltip_style())
                .child(icon(sharex_icons::photo_editor::WEB_COLOR, 16.0, c::TEXT))
                .child(
                    div()
                        .id("pe-picker-web-swatch")
                        .size(px(14.0))
                        .scaled_border(1.0)
                        .border_color(hsla(Rgba8::rgb(0x808080)))
                        .bg(to_hsla(Color::rgba(web.r, web.g, web.b, 255)))
                        .cursor_pointer()
                        .on_any_mouse_down(cx.listener(move |v, _, _, cx| {
                            v.apply_pending_hex();
                            v.picker.borrow_mut().from_rgb(web.r as f32, web.g as f32, web.b as f32);
                            v.shown = None;
                            cx.notify();
                        })),
                )
        });
        let initial = self.current;
        let reset_focus = self.reset_focus.clone();
        let reset = crate::dialogs::pill_button("pe-picker-reset", tr(s::ColorPickerDialog_Reset).to_string(), false, cx)
            .track_focus(&self.reset_focus)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&reset_focus, cx))
            .on_key_down(|e: &gpui::KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") {
                    cx.stop_propagation();
                }
            })
            // The hex box loses the keyboard to Reset first, which applies its text, then the reset (C#'s order).
            .on_click(cx.listener(move |v, _, _, cx| {
                v.pending_hex.borrow_mut().take();
                v.picker.borrow_mut().set_color(initial);
                v.shown = None;
                v.shown_hex.clear();
                cx.notify();
            }));
        let add = self.add_to_swatches.clone().map(|add| {
            let add_focus = self.add_focus.clone();
            crate::dialogs::pill_button("pe-picker-add", tr(s::ColorPickerDialog_AddToSwatches).to_string(), false, cx)
                .track_focus(&self.add_focus)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&add_focus, cx))
                .on_key_down(|e: &gpui::KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "space" | "enter") {
                        cx.stop_propagation();
                    }
                })
                // `host.Settings.Swatches.Add("#" + ToHex(picker.Color))`, the panels refreshed.
                .on_click(cx.listener(move |v, _, _, cx| {
                    // Hex typed and not yet applied counts (its blur may only come with the next frame).
                    v.apply_pending_hex();
                    v.shown = None;
                    let color = v.picker.borrow().color();
                    add(color, cx);
                    cx.notify();
                }))
        });
        let preview = div()
            .flex()
            .gap(px(8.0))
            .child(swatches)
            .child(div().flex().items_center().children(warning))
            .child(div().flex_1())
            .child(div().ml(px(12.0)).flex().flex_col().gap(px(8.0)).child(reset).children(add));

        // The values: H S B / R G B with their radio buttons, L a b, C M Y K, the hex.
        let row = |cells: Vec<AnyElement>| div().flex().items_center().gap(px(3.0)).children(cells);
        let unit = |text: &'static str, w: f32| div().flex_none().w(px(w)).child(text).into_any_element();
        // The grid's columns (`Auto,Auto,18,12,Auto,Auto,Auto`, 3 apart), the auto ones as wide as they measure on the
        // reference at 100%: the first 34, the fifth 32, the last ("%") 10. The window is as wide as the content.
        let mode_cell = |v: &Self, label: &'static str, mode: PickMode, id: BoxId, u: &'static str, width: f32, window: &mut Window, cx: &mut Context<Self>| -> Vec<AnyElement> {
            vec![div().flex_none().w(px(width)).pl(px(4.0)).child(v.radio(label, mode, cx)).into_any_element(), v.number_box(id, 48.0, window, cx), unit(u, 18.0)]
        };
        let ink_cell = |v: &Self, label: &'static str, id: BoxId, window: &mut Window, cx: &mut Context<Self>| -> Vec<AnyElement> {
            vec![div().flex_none().w(px(32.0)).flex().justify_end().pr(px(4.0)).child(label).into_any_element(), v.number_box(id, 48.0, window, cx), unit("%", 10.0)]
        };
        let gap = || div().flex_none().w(px(12.0)).into_any_element();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (left, right) in [
            (("H:", PickMode::Hue, BoxId::H, "\u{b0}"), ("L:", PickMode::LabL, BoxId::L)),
            (("S:", PickMode::Saturation, BoxId::S, "%"), ("a:", PickMode::LabA, BoxId::LabA)),
            (("B:", PickMode::Brightness, BoxId::V, "%"), ("b:", PickMode::LabB, BoxId::LabB)),
        ] {
            let mut cells = mode_cell(self, left.0, left.1, left.2, left.3, 34.0, window, cx);
            cells.push(gap());
            let mut r = mode_cell(self, right.0, right.1, right.2, "", 32.0, window, cx);
            r.pop();
            cells.extend(r);
            rows.push(row(cells).into_any_element());
        }
        // The 8 high row between the blocks.
        rows.push(div().h(px(8.0)).into_any_element());
        for (left, ink) in [(("R:", PickMode::Red, BoxId::R), ("C:", BoxId::C)), (("G:", PickMode::Green, BoxId::G), ("M:", BoxId::M)), (("B:", PickMode::Blue, BoxId::B), ("Y:", BoxId::Y))] {
            let mut cells = mode_cell(self, left.0, left.1, left.2, "", 34.0, window, cx);
            cells.push(gap());
            cells.extend(ink_cell(self, ink.0, ink.1, window, cx));
            rows.push(row(cells).into_any_element());
        }
        let hex_focus = self.hex.read(cx).focus_handle(cx);
        let hex_input = self.hex.clone();
        let hex = controls::field(&hex_focus, window, cx)
            .capture_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "enter" {
                    *v.pending_hex.borrow_mut() = Some(hex_input.read(cx).value().to_string());
                    v.apply_pending_hex();
                    cx.notify();
                }
            }))
            .flex_none()
            .w(px(80.0))
            .h(px(22.0))
            .overflow_hidden()
            .child(sharex_ui::text_menu::input(gpui::component::Sizable::with_size(sharex_ui::fields::input(&self.hex), gpui::component::Size::XSmall), &self.hex));
        let mut last = vec![
            div().flex_none().w(px(34.0)).flex().justify_end().pr(px(4.0)).child("#").into_any_element(),
            div().flex_none().w(px(48.0 + 3.0 + 18.0 + 3.0 + 12.0)).child(hex).into_any_element(),
        ];
        last.extend(ink_cell(self, "K:", BoxId::K, window, cx));
        rows.push(row(last).into_any_element());
        let fields = div().flex().flex_col().gap(px(4.0)).children(rows);
        let right = div().flex().flex_col().gap(px(12.0)).child(preview).child(fields);
        div().relative().flex().gap(px(20.0)).child(left).child(right).child(drag_listener)
    }
}

impl ColorPickerView {
    fn drag_to(&mut self, on_field: bool, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(origin) = self.drag_origin else { return };
        let (dx, dy) = (f32::from(at.x - origin.x), f32::from(at.y - origin.y));
        if on_field {
            self.picker.borrow_mut().pick_field(dx, dy);
        } else {
            self.picker.borrow_mut().pick_strip(dy);
        }
        self.shown = None;
        cx.notify();
    }
}

/// `ColorPickerDialog.ShowAsync(owner, initial, title, host)`: the picker over `owner`, titled with `title` when there is
/// one; the colour when OK is pressed, else `None`. `add_to_swatches` shows the Add to Swatches button, which hands it
/// the colour picked so far.
pub fn pick_color_with_swatches(
    owner: AnyWindowHandle,
    initial: Color,
    title: &str,
    add_to_swatches: Option<Rc<dyn Fn(Color, &mut App)>>,
    on_closed: impl FnOnce(Option<Color>, &mut App) + 'static,
    cx: &mut App,
) {
    let picker = Rc::new(RefCell::new(Picker::new(initial)));
    let for_view = picker.clone();
    let pending_hex: Rc<RefCell<Option<String>>> = Rc::default();
    let for_view_hex = pending_hex.clone();
    let caption = if title.is_empty() { tr(s::ColorPickerDialog_Title).to_string() } else { tr(s::ColorPickerDialog_TitleWith).replace("{0}", title) };
    crate::dialogs::show_auto_width(
        owner,
        caption,
        move |window, cx| {
            let view = ColorPickerView::new(for_view, initial, for_view_hex, window, cx);
            view.update(cx, |v, _| v.add_to_swatches = add_to_swatches);
            view.into()
        },
        DIALOG_WIDTH,
        move |ok, cx| {
            if ok && let Some(text) = pending_hex.borrow_mut().take() {
                picker.borrow_mut().apply_hex(&text);
            }
            on_closed(ok.then(|| picker.borrow().color()), cx)
        },
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_round_trips_through_the_picker() {
        let c = Color::rgba(48, 128, 192, 255);
        let p = Picker::new(c);
        assert_eq!(p.color(), c);
        let v = p.values();
        assert_eq!((v.h, v.s, v.v, v.r, v.g, v.b), (207, 75, 75, 48, 128, 192));
        assert_eq!((v.lab_l, v.lab_a, v.lab_b), (51, -8, -41));
        assert_eq!((v.c, v.m, v.y, v.k), (75, 33, 0, 25));
        assert_eq!(p.hex(), "3080c0");
    }

    #[test]
    fn grey_keeps_the_hue_it_had() {
        let mut p = Picker::new(Color::rgba(255, 0, 0, 255));
        p.from_rgb(128.0, 128.0, 128.0);
        assert_eq!(p.h, 0.0);
        p.set_hsb(Some(120.0), None, None);
        p.from_rgb(0.0, 0.0, 0.0);
        assert_eq!(p.h, 120.0);
    }

    #[test]
    fn picking_on_the_field_sets_saturation_and_brightness() {
        let mut p = Picker::new(Color::rgba(255, 0, 0, 255));
        p.pick_field(255.0, 0.0);
        assert_eq!((p.s, p.v), (1.0, 1.0));
        p.pick_field(0.0, 255.0);
        assert_eq!((p.s, p.v), (0.0, 0.0));
        // The hue survives on black.
        assert_eq!(p.h, 0.0);
        p.pick_strip(255.0);
        assert_eq!(p.h, 0.0);
    }

    #[test]
    fn web_colours_snap_and_hex_keeps_the_opacity() {
        let mut p = Picker::new(Color::rgba(48, 128, 192, 128));
        p.set_web_only(true);
        assert_eq!(p.color(), Color::rgba(51, 153, 204, 128));
        assert!(p.apply_hex("#ff0000"));
        assert_eq!(p.color(), Color::rgba(255, 0, 0, 128));
        assert!(!p.apply_hex("nope"));
    }

    #[test]
    fn halves_round_to_even_as_dotnet_does() {
        let mut p = Picker::new(Color::rgba(0, 0, 0, 255));
        p.a = 0.3;
        assert_eq!(p.color().a, 76);
        p.set_web_only(true);
        p.set_mode(PickMode::Red);
        assert_eq!(p.color_at(0.5, 0.0, 0.0).0, 0.4);
    }

    #[test]
    fn a_box_takes_only_numbers_in_its_range() {
        assert_eq!(BoxId::R.parse("999"), None);
        assert_eq!(BoxId::R.parse("255.4"), None);
        assert_eq!(BoxId::R.parse("12.5"), Some(12));
        assert_eq!(BoxId::LabA.parse("-128"), Some(-128));
        assert_eq!(BoxId::H.parse("nan"), None);
    }
}
