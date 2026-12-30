//! The color picker popup: a saturation/brightness area, hue and opacity sliders, a hex field, a palette, a screen
//! color picker button and the recently used colors.
//!
//! This is ShareX Rust's own design (agreed with Jaex), not a copy of Avalonia's `ColorView`; it keeps the behaviour
//! of `ColorPickerPanel` that matters: changes apply live, and the color the popup closes with is added to the recent
//! colors that the other color pickers share (`HelpersOptions.RecentColors`, at most 32).

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::tooltip::TooltipExt as _;
use crate::{hsla, Theme};
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, Corners,
    DispatchPhase, Edges, Entity, EventEmitter, Global, HitboxBehavior, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window,
};
use sharex_theme::Rgba8;
use crate::text_undo::SetText as _;

/// `HelpersOptions.RecentColorsMax`.
pub const MAX_RECENT_COLORS: usize = 32;
/// How many recent colors the popup shows.
const RECENT_SHOWN: usize = 10;

const WIDTH: f32 = 236.0;
const AREA_HEIGHT: f32 = 150.0;
const BAR_HEIGHT: f32 = 12.0;
const SWATCH: f32 = 20.0;

/// The recently used colors, newest first. The app loads and saves them with `ApplicationConfig.RecentColors`.
#[derive(Clone, Debug, Default)]
pub struct RecentColors(pub Vec<Rgba8>);

impl Global for RecentColors {}

impl RecentColors {
    /// The colors as they were saved, each only where it is first: the settings can hold the same color many times.
    pub fn from_saved(saved: impl IntoIterator<Item = Rgba8>) -> Self {
        let mut colors = Vec::new();
        for color in saved {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        colors.truncate(MAX_RECENT_COLORS);
        Self(colors)
    }
}

pub fn recent_colors(cx: &App) -> Vec<Rgba8> {
    cx.try_global::<RecentColors>().map(|r| r.0.clone()).unwrap_or_default()
}

/// `EditorRecentColors.Add`: moves the color to the front, without duplicates.
pub fn add_recent_color(color: Rgba8, cx: &mut App) {
    let mut colors = recent_colors(cx);
    push_recent(&mut colors, color);
    cx.set_global(RecentColors(colors));
}

/// Adds the color `picker` ends with to the recent colors when it was changed: call it when the picker's popup closes
/// (`ColorPickerPanel.OnHostPopupClosed`).
pub fn remember_picked(picker: &Entity<ColorPicker>, cx: &mut App) {
    let p = picker.read(cx);
    let (color, original) = (p.color(), p.original());
    if color != original {
        add_recent_color(color, cx);
    }
}

fn push_recent(colors: &mut Vec<Rgba8>, color: Rgba8) {
    colors.retain(|c| *c != color);
    colors.insert(0, color);
    colors.truncate(MAX_RECENT_COLORS);
}

type ScreenColorDone = Box<dyn FnOnce(Option<Rgba8>, &mut App)>;

/// How the app picks a color from the screen (`ScreenColorPickerWindow`). The app sets it at startup.
#[derive(Clone)]
pub struct ScreenColorPickerHook(pub std::rc::Rc<dyn Fn(ScreenColorDone, &mut App)>);

impl Global for ScreenColorPickerHook {}

/// Picks a color from the screen with the app's screen color picker; `None` when cancelled or when there is none.
pub fn pick_screen_color(cx: &mut App, done: impl FnOnce(Option<Rgba8>, &mut App) + 'static) {
    match cx.try_global::<ScreenColorPickerHook>().cloned() {
        Some(hook) => (hook.0)(Box::new(done), cx),
        None => done(None, cx),
    }
}

/// A color as hue (0..360), saturation and value (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn from_rgb(c: Rgba8) -> Hsv {
        let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        Hsv { h, s: if max == 0.0 { 0.0 } else { d / max }, v: max }
    }

    pub fn to_rgb(self, alpha: u8) -> Rgba8 {
        let h = self.h.rem_euclid(360.0) / 60.0;
        let c = self.v * self.s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = self.v - c;
        let to = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgba8 { r: to(r), g: to(g), b: to(b), a: alpha }
    }
}

/// `#RRGGBB` for an opaque color, `#AARRGGBB` otherwise, as ShareX writes colors.
pub fn format_hex(c: Rgba8) -> String {
    if c.a == 255 {
        format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", c.a, c.r, c.g, c.b)
    }
}

/// Parses `#RGB`, `#ARGB`, `#RRGGBB` or `#AARRGGBB`, with or without `#`.
pub fn parse_hex(text: &str) -> Option<Rgba8> {
    let t = text.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    if !matches!(t.len(), 3 | 4 | 6 | 8) || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Rgba8::parse(&format!("#{t}"))
}

/// The palette: a gray row, then ten hues as vivid, light and dark colors.
pub fn palette() -> Vec<Rgba8> {
    let mut colors = vec![Rgba8::TRANSPARENT, Rgba8::WHITE];
    for v in [0xE0u8, 0xBD, 0x9E, 0x75, 0x61, 0x42, 0x21] {
        colors.push(Rgba8 { r: v, g: v, b: v, a: 255 });
    }
    colors.push(Rgba8::BLACK);
    const HUES: [f32; 10] = [0.0, 25.0, 45.0, 60.0, 90.0, 140.0, 175.0, 200.0, 225.0, 280.0];
    for (s, v) in [(0.75, 0.95), (0.3, 1.0), (0.9, 0.55)] {
        for h in HUES {
            colors.push(Hsv { h, s, v }.to_rgb(255));
        }
    }
    // The first vivid color is ShareX's default red.
    colors[10] = Rgba8::rgb(0xF23C3C);
    colors
}

/// Each [`palette`] colour with the tooltip C# would give it: Avalonia's `ColorView` labels a palette item with
/// `ColorToDisplayNameConverter`, which takes the `KnownColor` nearest in hue, saturation and value
/// (`ColorHelper.ToDisplayName`) and splits its enum name at the capitals. The names are English in every language
/// (the converter doesn't look at the culture), and a transparent colour has no tooltip. Worked out by running
/// Avalonia 12.2.0's converter on these colours.
const PALETTE_TIPS: [(u32, Option<&str>); 40] = [
    (0x000000, None),
    (0xFFFFFF, Some("White")),
    (0xE0E0E0, Some("Gainsboro")),
    (0xBDBDBD, Some("Dark Gray")),
    (0x9E9E9E, Some("Dark Gray")),
    (0x757575, Some("Gray")),
    (0x616161, Some("Dim Gray")),
    (0x424242, Some("Dim Gray")),
    (0x212121, Some("Black")),
    (0x000000, Some("Black")),
    (0xF23C3C, Some("Firebrick")),
    (0xF2883D, Some("Chocolate")),
    (0xF2C53D, Some("Goldenrod")),
    (0xF2F23D, Some("Yellow")),
    (0x97F23D, Some("Chartreuse")),
    (0x3DF279, Some("Sea Green")),
    (0x3DF2E3, Some("Turquoise")),
    (0x3DB6F2, Some("Sky Blue")),
    (0x3D6AF2, Some("Royal Blue")),
    (0xB63DF2, Some("Dark Orchid")),
    (0xFFB3B3, Some("Light Coral")),
    (0xFFD2B3, Some("Sea Shell")),
    (0xFFECB3, Some("Goldenrod")),
    (0xFFFFB3, Some("Light Goldenrod Yellow")),
    (0xD9FFB3, Some("Chartreuse")),
    (0xB3FFCC, Some("Sea Green")),
    (0xB3FFF9, Some("Turquoise")),
    (0xB3E6FF, Some("Sky Blue")),
    (0xB3C6FF, Some("Royal Blue")),
    (0xE6B3FF, Some("Dark Orchid")),
    (0x8C0E0E, Some("Maroon")),
    (0x8C430E, Some("Saddle Brown")),
    (0x8C6D0E, Some("Goldenrod")),
    (0x8C8C0E, Some("Olive")),
    (0x4D8C0E, Some("Chartreuse")),
    (0x0E8C38, Some("Sea Green")),
    (0x0E8C82, Some("Turquoise")),
    (0x0E628C, Some("Sky Blue")),
    (0x0E2E8C, Some("Royal Blue")),
    (0x620E8C, Some("Dark Orchid")),
];

/// The tooltip of the palette swatch at `index`: the colour's name as C# shows it ([`PALETTE_TIPS`]), or none.
fn palette_tip(index: usize) -> Option<&'static str> {
    PALETTE_TIPS.get(index).and_then(|(_, name)| *name)
}

/// The weight of the palette's tooltips, from where the C# window puts its `ColorView`: Regular in a `Button`'s
/// `Flyout` (a tip inside a `Button` is Normal), SemiBold elsewhere (under Avalonia's `ColorPicker`, a
/// `DropDownButton`, and in ShareX's `ColorPickerPanel`, a `Popup` beside its `Button`).
fn palette_tip_on(in_button_flyout: bool) -> crate::tooltip::TipOn {
    if in_button_flyout {
        crate::tooltip::TipOn::Button
    } else {
        crate::tooltip::TipOn::Other
    }
}

/// What the picker reports to its host.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorPickerEvent {
    /// The color changed; hosts apply it at once.
    Changed(Rgba8),
    /// The screen color picker button was pressed. The host picks a color and calls [`ColorPicker::set_color`].
    PickFromScreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Area,
    Hue,
    Alpha,
}

/// The C# control a host opens its color picker from. The three things a host can change about the popup (alpha,
/// eyedropper, tooltip weight) follow from it, so a host names its control instead of picking flags one by one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPickerKind {
    /// ShareX's `ColorPickerPanel` (under a `ColorPickerDropdown`): alpha bar and the screen eyedropper. The default.
    Panel,
    /// Avalonia's `ColorPicker` (a `DropDownButton`) with `IsAlphaEnabled="False" IsAlphaVisible="False"`: no alpha bar,
    /// and no eyedropper (that control has none). Every color is opaque.
    ColorPickerOpaque,
    /// Avalonia's `ColorView` in a `Button.Flyout`: alpha bar, no eyedropper, Regular palette tooltips.
    FlyoutView,
    /// A `FlyoutView` whose host drops the alpha, so the picker hides the bar too (Monitor test's `RgbColor`).
    FlyoutViewOpaque,
}

impl ColorPickerKind {
    /// Whether the popup has the alpha bar and reports translucent colors.
    pub fn has_alpha(self) -> bool {
        matches!(self, Self::Panel | Self::FlyoutView)
    }

    /// Whether the popup has the screen eyedropper button.
    pub fn has_eyedropper(self) -> bool {
        matches!(self, Self::Panel)
    }

    /// Whether the C# control sits in a `Button.Flyout` (Regular palette tooltips).
    pub fn in_button_flyout(self) -> bool {
        matches!(self, Self::FlyoutView | Self::FlyoutViewOpaque)
    }
}

pub struct ColorPicker {
    hsv: Hsv,
    alpha: u8,
    original: Rgba8,
    hex: Entity<InputState>,
    drag: Option<Drag>,
    kind: ColorPickerKind,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ColorPickerEvent> for ColorPicker {}

impl ColorPicker {
    pub fn new(color: Rgba8, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hex = cx.new(|cx| InputState::new(window, cx).default_value(format_hex(color)));
        let sub = cx.subscribe_in(&hex, window, |this: &mut Self, state, e: &InputEvent, window, cx| match e {
            InputEvent::Change => {
                if let Some(c) = parse_hex(&state.read(cx).value()) {
                    this.apply(c, false, window, cx);
                }
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => this.sync_hex(window, cx),
            _ => {}
        });
        Self { hsv: Hsv::from_rgb(color), alpha: color.a, original: color, hex, drag: None, kind: ColorPickerKind::Panel, _subscriptions: vec![sub] }
    }

    /// Opens the picker as the C# control `kind` does ([`ColorPickerKind`]). Without an alpha bar every colour it reports
    /// is opaque: a translucent hex is taken at full opacity, and the transparent and translucent swatches are left out.
    pub fn kind(mut self, kind: ColorPickerKind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.kind = kind;
        if !kind.has_alpha() {
            self.alpha = 255;
            self.original = self.original.with_alpha(255);
            self.sync_hex(window, cx);
        }
        self
    }

    pub fn color(&self) -> Rgba8 {
        self.hsv.to_rgb(self.alpha)
    }

    /// The color the picker was opened with.
    pub fn original(&self) -> Rgba8 {
        self.original
    }

    /// Whether the hex field has the keyboard focus, so the host does not treat typed keys as hotkeys.
    pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
        use gpui::Focusable;
        self.hex.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Sets the color, for example from the screen color picker, and reports it.
    pub fn set_color(&mut self, color: Rgba8, window: &mut Window, cx: &mut Context<Self>) {
        self.apply(color, true, window, cx);
    }

    fn apply(&mut self, color: Rgba8, update_hex: bool, window: &mut Window, cx: &mut Context<Self>) {
        let hsv = Hsv::from_rgb(color);
        // Gray and black have no hue or saturation of their own: keep the slider positions instead of jumping.
        self.hsv = Hsv { h: if hsv.s == 0.0 || hsv.v == 0.0 { self.hsv.h } else { hsv.h }, s: if hsv.v == 0.0 { self.hsv.s } else { hsv.s }, v: hsv.v };
        self.alpha = if self.kind.has_alpha() { color.a } else { 255 };
        if update_hex {
            self.sync_hex(window, cx);
        }
        cx.emit(ColorPickerEvent::Changed(self.color()));
        cx.notify();
    }

    fn set_hsv(&mut self, hsv: Hsv, alpha: u8, window: &mut Window, cx: &mut Context<Self>) {
        if hsv == self.hsv && alpha == self.alpha {
            return;
        }
        self.hsv = hsv;
        self.alpha = alpha;
        self.sync_hex(window, cx);
        cx.emit(ColorPickerEvent::Changed(self.color()));
        cx.notify();
    }

    fn sync_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = format_hex(self.color());
        if self.hex.read(cx).value() != text.as_str() {
            self.hex.set_text(text, window, cx);
        }
    }

    fn drag_to(&mut self, target: Drag, bounds: Bounds<Pixels>, p: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let fx = ((f32::from(p.x - bounds.origin.x)) / f32::from(bounds.size.width)).clamp(0.0, 1.0);
        let fy = ((f32::from(p.y - bounds.origin.y)) / f32::from(bounds.size.height)).clamp(0.0, 1.0);
        let mut hsv = self.hsv;
        let mut alpha = self.alpha;
        match target {
            Drag::Area => {
                hsv.s = fx;
                hsv.v = 1.0 - fy;
            }
            Drag::Hue => hsv.h = fx * 360.0,
            Drag::Alpha => alpha = (fx * 255.0).round() as u8,
        }
        self.set_hsv(hsv, alpha, window, cx);
    }

    /// A slider or area that paints itself and follows the mouse while the left button is held.
    fn surface(&self, target: Drag, h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let hue = Hsv { h: self.hsv.h, s: 1.0, v: 1.0 }.to_rgb(255);
        let color = self.color();
        let (hsv, alpha) = (self.hsv, self.alpha);
        let theme = Theme::get(cx).palette.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let r = |v: f32| Corners::all(px(v));
                match target {
                    Drag::Area => {
                        window.paint_quad(gpui::quad(bounds, r(4.0), hsla(hue), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        window.paint_quad(gpui::quad(bounds, r(4.0), linear_gradient(90.0, linear_color_stop(hsla(Rgba8::WHITE), 0.0), linear_color_stop(hsla(Rgba8::WHITE.with_alpha(0)), 1.0)), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        window.paint_quad(gpui::quad(bounds, r(4.0), linear_gradient(180.0, linear_color_stop(hsla(Rgba8::BLACK.with_alpha(0)), 0.0), linear_color_stop(hsla(Rgba8::BLACK), 1.0)), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        let x = bounds.origin.x + bounds.size.width * hsv.s;
                        let y = bounds.origin.y + bounds.size.height * (1.0 - hsv.v);
                        thumb(window, point(x, y), color.with_alpha(255));
                    }
                    Drag::Hue => {
                        let w = bounds.size.width / 6.0;
                        for i in 0..6 {
                            let a = Hsv { h: i as f32 * 60.0, s: 1.0, v: 1.0 }.to_rgb(255);
                            let b = Hsv { h: (i + 1) as f32 * 60.0, s: 1.0, v: 1.0 }.to_rgb(255);
                            let seg = Bounds::new(point(bounds.origin.x + w * i as f32, bounds.origin.y), size(w + px(0.5), bounds.size.height));
                            let corners = Corners {
                                top_left: px(if i == 0 { h / 2.0 } else { 0.0 }),
                                bottom_left: px(if i == 0 { h / 2.0 } else { 0.0 }),
                                top_right: px(if i == 5 { h / 2.0 } else { 0.0 }),
                                bottom_right: px(if i == 5 { h / 2.0 } else { 0.0 }),
                            };
                            window.paint_quad(gpui::quad(seg, corners, linear_gradient(90.0, linear_color_stop(hsla(a), 0.0), linear_color_stop(hsla(b), 1.0)), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        }
                        let x = bounds.origin.x + bounds.size.width * (hsv.h / 360.0);
                        thumb(window, point(x, bounds.origin.y + bounds.size.height / 2.0), hue);
                    }
                    Drag::Alpha => {
                        paint_checker(window, bounds, &theme);
                        window.paint_quad(gpui::quad(bounds, r(h / 2.0), linear_gradient(90.0, linear_color_stop(hsla(color.with_alpha(0)), 0.0), linear_color_stop(hsla(color.with_alpha(255)), 1.0)), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                        let x = bounds.origin.x + bounds.size.width * (alpha as f32 / 255.0);
                        thumb(window, point(x, bounds.origin.y + bounds.size.height / 2.0), color);
                    }
                }

                let e = entity.clone();
                let hb = hitbox;
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && hb.is_hovered(window) {
                        e.update(cx, |this, cx| {
                            this.drag = Some(target);
                            this.drag_to(target, bounds, ev.position, window, cx);
                        });
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && ev.pressed_button == Some(MouseButton::Left) && e.read(cx).drag == Some(target) {
                        e.update(cx, |this, cx| this.drag_to(target, bounds, ev.position, window, cx));
                    }
                });
                let e = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && e.read(cx).drag == Some(target) {
                        e.update(cx, |this, _| this.drag = None);
                    }
                });
            },
        )
        .w(px(WIDTH))
        .h(px(h))
        .cursor_pointer()
    }
}

/// The box of a popup that holds a [`ColorPicker`]: `Background.Panel`, radius 8, padding 4 and a border `border` wide.
/// The handles reach past the padding at the ends of the picker's area and bars. GPUI draws an element's border over its
/// children, so this one is an element of its own under the picker, and the handles stay whole.
pub fn popup_box(id: impl Into<gpui::ElementId>, border: Pixels, picker: Entity<ColorPicker>, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .occlude()
        .relative()
        .bg(hsla(p.background_panel))
        .rounded(px(8.0))
        // Without a color it only takes its room.
        .border(border)
        .p(px(4.0))
        .child(div().absolute().inset(-border).rounded(px(8.0)).border(border).border_color(hsla(p.border)))
        .child(picker)
}

/// A round handle: white ring with a dark outline, filled with the color.
fn thumb(window: &mut Window, c: gpui::Point<Pixels>, color: Rgba8) {
    let d = 14.0;
    let b = Bounds::new(point(c.x - px(d / 2.0), c.y - px(d / 2.0)), size(px(d), px(d)));
    window.paint_quad(gpui::quad(b.dilate(px(1.0)), Corners::all(px(d / 2.0 + 1.0)), hsla(Rgba8::BLACK.with_alpha(110)), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
    window.paint_quad(gpui::quad(b, Corners::all(px(d / 2.0)), hsla(color), Edges::all(px(2.0)), hsla(Rgba8::WHITE), gpui::BorderStyle::Solid));
}

fn paint_checker(window: &mut Window, bounds: Bounds<Pixels>, p: &sharex_theme::Palette) {
    let cell = f32::from(bounds.size.height) / 2.0;
    let cols = (f32::from(bounds.size.width) / cell).ceil() as i32;
    let r = f32::from(bounds.size.height) / 2.0;
    window.paint_quad(gpui::quad(bounds, Corners::all(px(r)), hsla(p.checker_base), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
    for row in 0..2 {
        for col in 0..cols {
            if (row + col) % 2 == 1 {
                // Cells under the rounded ends stay inside the bar.
                let x0 = col as f32 * cell;
                let x1 = (x0 + cell).min(f32::from(bounds.size.width));
                if x0 < r * 0.5 || x1 > f32::from(bounds.size.width) - r * 0.5 {
                    continue;
                }
                let b = Bounds::new(point(bounds.origin.x + px(x0), bounds.origin.y + px(row as f32 * cell)), size(px(x1 - x0), px(cell)));
                window.paint_quad(fill(b, hsla(p.checker_alt)));
            }
        }
    }
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        let color = self.color();
        let original = self.original;

        // A palette colour is an item of C#'s `ColorView`, named and weighted as its host has it ([`palette_tip`],
        // [`palette_tip_on`]); a recent one is a `Button` with the colour's hex (Regular).
        let palette_on = palette_tip_on(self.kind.in_button_flyout());
        let swatch = |id: SharedString, c: Rgba8, selected: bool, tip: Option<SharedString>, on: crate::tooltip::TipOn| {
            let name = tip.clone().unwrap_or_else(|| format_hex(c).into());
            let swatch = crate::a11y::ControlA11y::radio_button(name, selected)
                .apply(div().id(id))
                .size(px(SWATCH))
                .flex_none()
                .rounded(px(4.0))
                .overflow_hidden()
                .scaled_border(1.0)
                .border_color(hsla(if selected { p.text } else { p.border }))
                .hover(|d| d.border_color(hsla(p.text_secondary)))
                .cursor_pointer()
                .relative()
                .child(crate::controls::checker(SWATCH, 5.0, p.checker_base, p.checker_alt))
                .child(div().absolute().inset_0().bg(hsla(c)));
            match (tip, on) {
                (None, _) => swatch,
                (Some(tip), crate::tooltip::TipOn::Button) => swatch.button_tip(tip),
                (Some(tip), crate::tooltip::TipOn::Other) => swatch.tip(tip),
            }
        };

        let empty = || div().size(px(SWATCH)).flex_none().rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.border)).opacity(0.6);
        let mut grid = div().flex().flex_wrap().w(px(WIDTH)).gap(px(4.0));
        for (i, c) in palette().into_iter().enumerate() {
            grid = if !self.kind.has_alpha() && c.a < 255 {
                // The transparent swatch keeps its place in the grid, empty.
                grid.child(empty())
            } else {
                grid.child(swatch(format!("palette-{i}").into(), c, c == color, palette_tip(i).map(SharedString::from), palette_on).on_click(cx.listener(move |this, _, window, cx| this.set_color(c, window, cx))))
            };
        }

        let mut recent = recent_colors(cx);
        if !self.kind.has_alpha() {
            recent.retain(|c| c.a == 255);
        }
        let mut recent_row = div().flex().flex_row().gap(px(4.0)).items_center();
        for i in 0..RECENT_SHOWN {
            recent_row = match recent.get(i).copied() {
                Some(c) => recent_row.child(swatch(format!("recent-{i}").into(), c, false, Some(format_hex(c).into()), crate::tooltip::TipOn::Button).on_click(cx.listener(move |this, _, window, cx| this.set_color(c, window, cx)))),
                None => recent_row.child(empty()),
            };
        }

        // Before and after: the color the popup opened with on the left, the new one on the right.
        let preview = div()
            .w(px(44.0))
            .h(px(28.0))
            .flex_none()
            .rounded(px(4.0))
            .overflow_hidden()
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .relative()
            .child(crate::controls::checker(44.0, 7.0, p.checker_base, p.checker_alt))
            .child(div().absolute().top_0().bottom_0().left_0().w(px(22.0)).bg(hsla(original)))
            .child(div().absolute().top_0().bottom_0().right_0().w(px(22.0)).bg(hsla(color)));

        let hex = crate::form::text_box_frame_for(&gpui::Focusable::focus_handle(&self.hex, cx), true, &p).flex_1().h(px(28.0)).px(px(6.0)).flex().items_center().child(crate::text_menu::input(crate::a11y::text_input(Input::new(&self.hex), sharex_l10n::tr(sharex_l10n::helpers::ColorPickerWindow_Hex)).appearance(false).px_0().text_font(crate::fonts::monospace()), &self.hex));

        let tip = sharex_l10n::tr(sharex_l10n::image_editor::ColorPickerPanel_Pickcolorfromscreen);
        let eyedropper = crate::controls::IconButton::new("pick-from-screen", sharex_icons::app::SCREEN_COLOR_PICKER)
            .size(28.0)
            .icon_size(16.0)
            .tooltip(tip)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ColorPickerEvent::PickFromScreen)));

        div()
            .id("color-picker")
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(self.surface(Drag::Area, AREA_HEIGHT, cx))
            .child(self.surface(Drag::Hue, BAR_HEIGHT, cx))
            .when(self.kind.has_alpha(), |d| d.child(self.surface(Drag::Alpha, BAR_HEIGHT, cx)))
            .child(div().flex().flex_row().gap(px(6.0)).items_center().child(preview).child(hex).when(self.kind.has_eyedropper(), |d| d.child(eyedropper)))
            .child(grid)
            .child(div().h(px(1.0)).bg(hsla(p.separator)))
            .child(recent_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_colors_are_there_once() {
        let [red, green, blue] = [0xFF0000, 0x00FF00, 0x0000FF].map(Rgba8::rgb);
        let faint = red.with_alpha(128);
        assert_eq!(RecentColors::from_saved([green, red, red, faint, blue, red, green]).0, [green, red, faint, blue]);
        // The duplicates take no room from the others.
        let saved = [red; 20].into_iter().chain((0..40).map(Rgba8::rgb));
        assert_eq!(RecentColors::from_saved(saved).0.len(), MAX_RECENT_COLORS);
    }

    #[test]
    fn hsv_round_trips() {
        for c in [Rgba8::rgb(0xF23C3C), Rgba8::rgb(0x00FF00), Rgba8::rgb(0x123456), Rgba8::WHITE, Rgba8::BLACK, Rgba8::rgb(0x808080)] {
            assert_eq!(Hsv::from_rgb(c).to_rgb(255), c);
        }
        let h = Hsv::from_rgb(Rgba8::rgb(0x0000FF));
        assert!((h.h - 240.0).abs() < 0.01 && h.s == 1.0 && h.v == 1.0);
    }

    #[test]
    fn hex_format_and_parse() {
        assert_eq!(format_hex(Rgba8::rgb(0xF23C3C)), "#F23C3C");
        assert_eq!(format_hex(Rgba8::rgb(0xF23C3C).with_alpha(0x80)), "#80F23C3C");
        assert_eq!(parse_hex("f23c3c"), Some(Rgba8::rgb(0xF23C3C)));
        assert_eq!(parse_hex("#80F23C3C"), Some(Rgba8::rgb(0xF23C3C).with_alpha(0x80)));
        assert_eq!(parse_hex("#fff"), Some(Rgba8::WHITE));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);
    }

    /// D250: ten recent colors in a row of their own under the palette (C# shows five beside the eyedropper).
    #[test]
    fn the_popup_shows_ten_recent_colors_under_the_palette() {
        let shown = RECENT_SHOWN;
        assert_eq!(shown, 10);
        // The row fits the popup's width, as the palette's rows of ten do.
        let row = shown as f32 * SWATCH + (shown - 1) as f32 * 4.0;
        assert!(row <= WIDTH, "{row}");
    }

    #[test]
    fn recent_colors_move_to_front_and_are_capped() {
        let mut colors = Vec::new();
        for i in 0..40u32 {
            push_recent(&mut colors, Rgba8::rgb(i));
        }
        assert_eq!(colors.len(), MAX_RECENT_COLORS);
        push_recent(&mut colors, Rgba8::rgb(20));
        assert_eq!(colors[0], Rgba8::rgb(20));
        assert_eq!(colors.iter().filter(|c| **c == Rgba8::rgb(20)).count(), 1);
    }

    #[test]
    fn picker_kinds_follow_the_csharp_controls() {
        use ColorPickerKind::*;
        // (kind, alpha bar, eyedropper, in a Button.Flyout)
        for (kind, alpha, eyedropper, flyout) in [
            (Panel, true, true, false),
            (ColorPickerOpaque, false, false, false),
            (FlyoutView, true, false, true),
            (FlyoutViewOpaque, false, false, true),
        ] {
            assert_eq!((kind.has_alpha(), kind.has_eyedropper(), kind.in_button_flyout()), (alpha, eyedropper, flyout), "{kind:?}");
        }
    }

    /// A picker without an alpha bar shows the opaque colour it reports from the start, not only once it is edited.
    #[gpui::test]
    fn an_opaque_picker_opens_with_an_opaque_hex(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui::init(cx);
            crate::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let window = cx.add_window(|_, _| gpui::Empty);
        window
            .update(cx, |_, window, cx| {
                for (kind, hex) in [(ColorPickerKind::FlyoutView, "#80102030"), (ColorPickerKind::FlyoutViewOpaque, "#102030")] {
                    let picker = cx.new(|cx| ColorPicker::new(Rgba8::argb(0x80102030), window, cx).kind(kind, window, cx));
                    assert_eq!(picker.read(cx).hex.read(cx).value(), hex, "{kind:?}");
                }
            })
            .unwrap();
    }

    #[test]
    fn palette_has_four_rows_of_ten() {
        let p = palette();
        assert_eq!(p.len(), 40);
        assert_eq!(p[0], Rgba8::TRANSPARENT);
        assert_eq!(p[9], Rgba8::BLACK);
        assert_eq!(p[10], Rgba8::rgb(0xF23C3C));
    }

    #[test]
    fn palette_tips_follow_the_palette() {
        // The names were worked out from these exact colours: if the palette changes, run Avalonia's converter again.
        let p = palette();
        assert_eq!(p.len(), PALETTE_TIPS.len());
        for (i, (c, (rgb, name))) in p.iter().zip(PALETTE_TIPS).enumerate() {
            assert_eq!(Rgba8 { a: 255, ..*c }, Rgba8::rgb(rgb), "palette colour {i}");
            // Only a transparent colour goes without a name.
            assert_eq!(c.a == 0, name.is_none(), "palette colour {i}");
        }
    }

    #[test]
    fn palette_tips_are_avalonia_colour_names() {
        // Transparent has no tooltip in C# (the converter gives `UnsetValue` for alpha 0).
        assert_eq!(palette_tip(0), None);
        assert_eq!(palette_tip(1), Some("White"));
        assert_eq!(palette_tip(3), Some("Dark Gray"));
        assert_eq!(palette_tip(10), Some("Firebrick"));
        assert_eq!(palette_tip(20), Some("Light Coral"));
        assert_eq!(palette_tip(23), Some("Light Goldenrod Yellow"));
        assert_eq!(palette_tip(39), Some("Dark Orchid"));
        assert_eq!(palette_tip(40), None);
        // Every opaque colour has a name.
        assert!((1..40).all(|i| palette_tip(i).is_some_and(|n| !n.is_empty())));
    }

    #[test]
    fn palette_tip_weight_follows_the_host() {
        use gpui::FontWeight;
        // In a `Button.Flyout` the tip is inside the `Button`: Regular.
        assert_eq!(palette_tip_on(true).weight(), FontWeight::NORMAL);
        // Under a `DropDownButton` or in `ColorPickerPanel`'s `Popup`: SemiBold.
        assert_eq!(palette_tip_on(false).weight(), FontWeight::SEMIBOLD);
    }
}
