//! Tooltips as ShareX's C# app shows them: Avalonia's `ToolTip` in the Fluent theme, its text in the window's font at
//! `ShareX.FontSize.Default`, Regular, in `Text.Secondary` (measured: see [`TooltipStyle::theme`]).
//!
//! Give an element its tooltip with [`TooltipExt::tip`]: the tooltip shows by the pointer after Avalonia's
//! [`SHOW_DELAY`] and the text reaches screen readers as the element's description ([`crate::a11y::help_text`]), as
//! ShareX's C# app gives `ToolTip.Tip` to UI Automation. `.tooltip(|w, cx| Tooltip::view(..))` gives the same look and
//! placement, with GPUI's own 500 ms delay and no description.
//!
//! The text is Regular on a `Button`, whose `Button TextBlock` style ShareX sets to Normal, and SemiBold on anything
//! else: the tooltip's `TextBlock` is a logical descendant of its control, and ShareX's global `TextBlock` style is
//! SemiBold (measured on the actions toolbar: the buttons' tips Regular, the title handle's SemiBold, 6px wider).
//! Avalonia's `Button` selector matches that type alone, so a `ToggleButton`, `RepeatButton`, `DropDownButton`,
//! `HyperlinkButton`, check box, combo box, label or `Border` gets SemiBold, and anything inside a `Button` gets
//! Regular (measured with ShareX's own styles, #1049). [`TooltipExt::tip`] is SemiBold, [`TooltipExt::button_tip`]
//! Regular ([`TipOn`]); [`TooltipStyle::theme`] is the button's and [`TooltipStyle::with_weight`] gives the other.
//!
//! What GPUI decides differs from Avalonia: the tooltip is drawn inside its window, or on the popup its element is in
//! where that is drawn past the window ([`crate::dismiss::beyond`]), where Avalonia opens a popup window of its own
//! that can reach past the window's edges; the wheel closes it; and moving straight
//! from one control to the next waits the full delay again, where Avalonia shows the next tooltip at once
//! (`BetweenShowDelay`): GPUI fixes an element's delay when it is drawn and tells it nothing about other tooltips.
//! A press closes an element's tooltip (GPUI does that) and keeps one that was waiting to open, or one the pointer
//! starts waiting for within 250 ms of the press, shut until the pointer leaves the element, as Avalonia's does, so a
//! right click doesn't open the tooltip over the context menu (`PressLog`, #1412). A tooltip the pointer starts
//! waiting for later opens again without the pointer leaving, and Avalonia opens it again once the menu closes, which
//! GPUI has no event for.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::{hsla, Theme};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, AnyView, App, AppContext, Bounds, Context, ElementId, FontWeight, Global,
    IntoElement, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Window, WindowId,
};
use sharex_theme::{Palette, Rgba8};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `ToolTip.ShowDelay`'s default: how long the pointer rests on a control before its tooltip opens.
pub const SHOW_DELAY: Duration = Duration::from_millis(400);
/// `ToolTip.VerticalOffset`'s default: the tooltip opens this far below the pointer (`Placement="Pointer"`), or as far
/// above it where it doesn't fit below.
pub const POINTER_OFFSET: f32 = 20.0;
/// GPUI puts a tooltip 1px right of and below the pointer (`Window::prepaint_tooltip`); [`Tooltip::view`] takes that
/// back so the box starts at the pointer's x, as Avalonia's does.
const GPUI_POINTER_GAP: f32 = 1.0;

/// Where Avalonia puts a tooltip of `size` for the pointer at `pointer` in `area` (`Placement="Pointer"`): its top
/// left at the pointer's x and [`POINTER_OFFSET`] below it; where that would pass the bottom of `area`, above the
/// pointer by the same offset; where it would pass the right, ending at the pointer. It isn't pushed back inside
/// `area` beyond that.
#[cfg(test)]
fn pointer_placement(pointer: (f32, f32), size: (f32, f32), area: (f32, f32, f32, f32)) -> (f32, f32) {
    let (left, top, width, height) = area;
    let x = if pointer.0 + size.0 > left + width { pointer.0 - size.0 } else { pointer.0 };
    let below = pointer.1 + POINTER_OFFSET;
    let y = if below + size.1 > top + height { pointer.1 - POINTER_OFFSET - size.1 } else { below };
    (x, y)
}

/// Where [`Tooltip::view`]'s box lands when GPUI places it for the pointer at `pointer` in a window of `viewport`
/// (`Window::prepaint_tooltip`: the element 1px right of and below the pointer, flipped left or up past the window's
/// right or bottom edge, else pushed in). The view pads its box with [`POINTER_OFFSET`] less GPUI's gap above and below
/// and draws it a pixel left, so this is `pointer_placement` wherever the box fits in the window, except that it
/// goes above the pointer once it comes within [`POINTER_OFFSET`] of the window's bottom rather than at the bottom.
#[cfg(test)]
fn gpui_placement(pointer: (f32, f32), size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    let pad = POINTER_OFFSET - GPUI_POINTER_GAP;
    let (w, h) = (size.0, size.1 + 2.0 * pad);
    let flip = |p: f32, extent: f32, room: f32| {
        let start = p + GPUI_POINTER_GAP;
        if start + extent <= room {
            start
        } else if p - extent - GPUI_POINTER_GAP >= 0.0 {
            p - extent - GPUI_POINTER_GAP
        } else {
            // GPUI's `max(0, origin - right - window right)`, which is always 0.
            0.0
        }
    };
    (flip(pointer.0, w, viewport.0) - GPUI_POINTER_GAP, flip(pointer.1, h, viewport.1) + pad)
}

/// The size of [`Tooltip::content`]'s box for one line of `text` in the theme's style, for a caller that sizes a window
/// of its own around it: the text's width plus the padding and border, at most the style's `max_width`, and one line
/// high.
pub fn measure(text: &SharedString, window: &mut Window, cx: &App) -> (f32, f32) {
    measure_styled(text, &TooltipStyle::theme(Theme::get(cx)), window, cx)
}

/// [`measure`] for a box in `style`.
pub fn measure_styled(text: &SharedString, style: &TooltipStyle, window: &mut Window, cx: &App) -> (f32, f32) {
    let font = style.font(cx);
    let width = crate::fonts::line_width(window.text_system(), text, &font, style.text_size);
    style.box_size(width, window.scale_factor(), cx)
}

/// The size that holds the box of any of `texts` in `style`, each on one line, in a window at `scale` that isn't open
/// yet.
pub fn measure_largest(texts: &[&str], style: &TooltipStyle, scale: f32, cx: &App) -> (f32, f32) {
    let (font, shaper) = (style.font(cx), crate::fonts::Shaper::new(cx));
    let width = texts.iter().map(|text| shaper.width(text, &font, style.text_size)).fold(0.0, f32::max);
    style.box_size(width, scale, cx)
}

pub struct Tooltip {
    text: SharedString,
    style: Option<TooltipStyle>,
    /// Pads the box for GPUI's pointer placement (`gpui_placement`); off for a box its caller places.
    at_pointer: bool,
}

/// A window's own `ToolTip` style, for windows that restyle it (the Photo editor's light tooltips).
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipStyle {
    pub background: Rgba8,
    pub foreground: Rgba8,
    pub border: Rgba8,
    pub radius: f32,
    /// Left, top, right and bottom.
    pub padding: [f32; 4],
    /// The whole box's width at most (`MaxWidth`); longer text wraps inside it.
    pub max_width: f32,
    /// The text's size and weight: the window's `TextBlock` style.
    pub text_size: f32,
    pub weight: FontWeight,
}

impl TooltipStyle {
    /// Fluent's `ToolTip` (`ToolTipBackground` = `SystemChromeMediumLowColor`, `ToolTipBorderBrush` =
    /// `SystemControlTransientBorderBrush`, `OverlayCornerRadius` 5, `ToolTipBorderThemePadding` 8,5,8,7,
    /// `ToolTipContentMaxWidth` 320) around the window's text. Measured on the C# app, dark and light: #2B2B2B and
    /// #F2F2F2, the text 216 and 78 (`Text.Secondary`), 13px Segoe UI (a 9px cap height in an 18px line, the box 32
    /// high for one line) and Regular: "Edit task settings..." and "Ellipse (E, NumPad2)" are 104 and 115px of ink,
    /// as wide as GPUI draws them Regular, where GPUI's SemiBold, which matches C#'s elsewhere, is 5px wider.
    pub fn theme(theme: &Theme) -> Self {
        let p = &theme.palette;
        Self {
            background: tooltip_background(p),
            foreground: p.text_secondary,
            border: tooltip_border(p),
            radius: 5.0,
            padding: [8.0, 5.0, 8.0, 7.0],
            max_width: 320.0,
            text_size: theme.font_size,
            weight: FontWeight::NORMAL,
        }
    }

    /// This style with its text in `weight`: [`FontWeight::SEMIBOLD`] for a tooltip on anything but a `Button` (see the
    /// module's notes).
    pub fn with_weight(self, weight: FontWeight) -> Self {
        Self { weight, ..self }
    }

    fn font(&self, cx: &App) -> gpui::Font {
        gpui::Font { weight: self.weight, ..crate::fonts::font(Theme::get(cx).font_family) }
    }

    /// The size of the box around one line of text `width` wide, at the display scale `scale`.
    fn box_size(&self, width: f32, scale: f32, cx: &App) -> (f32, f32) {
        // The 1px border on each side, as `scaled_border` lays it out.
        let border = 2.0 * crate::border::width_at(1.0, scale);
        let [left, top, right, bottom] = self.padding;
        let line = (self.text_size * Theme::get(cx).line_height).ceil();
        ((width.ceil() + left + right + border).min(self.max_width), line + top + bottom + border)
    }

    /// The empty box of a tooltip in this style, its lines `line` high.
    fn frame(&self, line: f32, theme: &Theme) -> gpui::Div {
        let [left, top, right, bottom] = self.padding;
        div()
            .text_font(theme.font_family)
            .text_size(px(self.text_size))
            .line_height(px(line))
            .font_weight(self.weight)
            .bg(hsla(self.background))
            .scaled_border(1.0)
            .border_color(hsla(self.border))
            .rounded(px(self.radius))
            .pl(px(left))
            .pt(px(top))
            .pr(px(right))
            .pb(px(bottom))
            .max_w(px(self.max_width))
    }

    /// The theme's style for a tooltip on `on`: Regular on a `Button`, SemiBold on anything else.
    pub fn on(theme: &Theme, on: TipOn) -> Self {
        Self::theme(theme).with_weight(on.weight())
    }
}

/// What a tooltip's control is in ShareX's C# app, which sets the weight of the tooltip's text (see the module's
/// notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipOn {
    /// A `Button`, or anything inside one: `Button TextBlock` is Normal.
    Button,
    /// Anything else (a label, `Border`, check box, combo box, `ToggleButton`, `DropDownButton`...): the global
    /// `TextBlock` style is SemiBold.
    Other,
}

impl TipOn {
    pub fn weight(self) -> FontWeight {
        match self {
            TipOn::Button => FontWeight::NORMAL,
            TipOn::Other => FontWeight::SEMIBOLD,
        }
    }
}

/// `SystemChromeMediumLowColor`.
fn tooltip_background(p: &Palette) -> Rgba8 {
    if p.is_dark() { Rgba8::rgb(0x2B2B2B) } else { Rgba8::rgb(0xF2F2F2) }
}

/// `SystemControlTransientBorderBrush` (black at 36% dark, 14% light) over the tooltip's own background, which it
/// covers: 28 and 208 (measured on screen over the C# app's popups: 27 and 210).
fn tooltip_border(p: &Palette) -> Rgba8 {
    let (bg, alpha): (u8, f32) = if p.is_dark() { (0x2B, 0.36) } else { (0xF2, 0.14) };
    let v = (f32::from(bg) * (1.0 - alpha)).round() as u8;
    Rgba8 { r: v, g: v, b: v, a: 0xFF }
}

impl Tooltip {
    /// The tooltip GPUI shows by the pointer (`.tooltip(|w, cx| Tooltip::view(..))`), placed as Avalonia places it.
    pub fn view(text: SharedString, _window: &mut Window, cx: &mut App) -> AnyView {
        Self::make(text, None, true, cx)
    }

    /// [`Tooltip::view`] drawn in `style` instead of the theme's.
    pub fn view_styled(text: SharedString, style: TooltipStyle, _window: &mut Window, cx: &mut App) -> AnyView {
        Self::make(text, Some(style), true, cx)
    }

    /// The tooltip's box alone, for a caller that places it itself (a tooltip window of its own, a chart's hover).
    pub fn content(text: SharedString, _window: &mut Window, cx: &mut App) -> AnyView {
        Self::make(text, None, false, cx)
    }

    /// [`Tooltip::content`] drawn in `style` instead of the theme's.
    pub fn content_styled(text: SharedString, style: TooltipStyle, _window: &mut Window, cx: &mut App) -> AnyView {
        Self::make(text, Some(style), false, cx)
    }

    fn make(text: SharedString, style: Option<TooltipStyle>, at_pointer: bool, cx: &mut App) -> AnyView {
        cx.new(|_| Tooltip { text, style, at_pointer }).into()
    }
}

/// How far [`right_of`]'s box starts right of GPUI's tooltip origin (the pointer plus its 1px gap), and how far down
/// its middle is, for a control at `anchor` and the pointer at `pointer`, so that it lands at `right_placement`. A
/// middle at a half pixel (an odd-height control) is taken a half pixel up, as Avalonia's popup drops the fraction of
/// its position (measured: the 44px tooltip at 138, not 139, for the Lasso button's middle at 140.5), which also keeps
/// GPUI from rounding the box's top and bottom apart.
fn right_offsets(anchor: (f32, f32, f32, f32), pointer: (f32, f32)) -> (f32, f32) {
    let left = anchor.0 + anchor.2 - (pointer.0 + GPUI_POINTER_GAP);
    let middle = (anchor.1 + anchor.3 / 2.0 + POINTER_OFFSET).floor() - (pointer.1 + GPUI_POINTER_GAP);
    (left.max(0.0), middle.max(0.0))
}

/// The bounds of the control a [`right_of`] tooltip goes beside, as it was last drawn: add [`TipAnchor::tracker`] to
/// the control (a `relative` element).
#[derive(Clone, Default)]
pub struct TipAnchor(Rc<Cell<Option<Bounds<Pixels>>>>);

impl TipAnchor {
    /// An element over the whole control that keeps its bounds, drawing nothing.
    pub fn tracker(&self) -> impl IntoElement {
        let cell = self.0.clone();
        gpui::canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()
    }
}

/// A `.tooltip(..)` builder for `body` placed beside the control as Avalonia's `Placement="Right"` places it
/// (`right_placement`). GPUI places a tooltip from the pointer, which it reads as the builder runs, so the view puts
/// its box that far from there; a box taller than the room above its middle reaches up past GPUI's origin. GPUI flips
/// or pushes the tooltip by the view's own size, not the box's, so near the window's bottom edge the box can move up
/// sooner, or later, than it has to (it stays inside the window either way, D096).
pub fn right_of(anchor: &TipAnchor, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let anchor = anchor.0.clone();
    let body: TipBody = Rc::new(body);
    move |window, cx| {
        let (pointer, at, body) = (window.mouse_position(), anchor.get(), body.clone());
        cx.new(|_| RightTip { pointer, at, body }).into()
    }
}

/// What a [`right_of`] tooltip draws.
type TipBody = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

struct RightTip {
    pointer: Point<Pixels>,
    at: Option<Bounds<Pixels>>,
    body: TipBody,
}

impl Render for RightTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let body = (self.body)(window, cx);
        let Some(at) = self.at else { return div().child(body) };
        let anchor = (f32::from(at.origin.x), f32::from(at.origin.y), f32::from(at.size.width), f32::from(at.size.height));
        let (left, middle) = right_offsets(anchor, (f32::from(self.pointer.x), f32::from(self.pointer.y)));
        // A column twice as tall as the box's middle is from the top, the box centred in it.
        div().pl(px(left)).h(px(2.0 * middle)).flex().flex_col().justify_center().items_start().child(body)
    }
}

/// The body of a tool's tooltip in the Photo editor (`ToolbarControl.UpdateTip`): a `StackPanel` at most
/// 300 wide with 2px between the tool's name and shortcut, SemiBold black, and its hint, wrapping, in #404040, in the
/// editor's `ToolTip` style (`style`, whose `max_width` is the box's).
pub fn titled_body(title: SharedString, hint: SharedString, style: &TooltipStyle, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let line = (style.text_size * theme.line_height).ceil();
    style
        .frame(line, theme)
        .child(
            div()
                .max_w(px(300.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(Rgba8::rgb(0x000000))).child(title))
                .when(!hint.is_empty(), |d| d.child(div().text_color(hsla(Rgba8::rgb(0x404040))).child(hint))),
        )
        .into_any_element()
}

/// The width Avalonia gives a tooltip's `TextBlock` of `text` in `style` once its lines wrap inside the box's
/// `max_width`: its widest line with the space it breaks after (`WidthIncludingTrailingWhitespace`), rounded up as
/// layout rounding rounds a desired size. `None` when no line wraps, where the text's own width is already right.
/// GPUI would make a wrapping text as wide as the room it wraps in (measured on the C# Image converter's PNG
/// compression hint, SemiBold: 315 wide, its first line 293 and 297 with the space, where ours was the 320 maximum).
fn wrapped_text_width(text: &SharedString, style: &TooltipStyle, window: &mut Window, cx: &App) -> Option<f32> {
    let theme = Theme::get(cx);
    let font = gpui::Font { weight: style.weight, ..crate::fonts::font(theme.font_family) };
    let room = px((style.max_width - (style.padding[0] + style.padding[2] + 2.0 * crate::border::width_at(1.0, window.scale_factor()))).max(0.0));
    let run = gpui::TextRun { len: text.len(), font, color: hsla(style.foreground), background_color: None, underline: None, strikethrough: None };
    // Wrapped as GPUI's text element wraps it, so the rows are the ones it draws. A row ends where the next starts,
    // at the first glyph after the space it breaks at, so its width takes in that space.
    let lines = window.text_system().shape_text(text.clone(), px(style.text_size), &[run], Some(room), None).ok()?;
    if lines.iter().all(|line| line.wrap_boundaries.is_empty()) {
        return None;
    }
    let mut widest = px(0.0);
    for line in &lines {
        let layout = &line.unwrapped_layout;
        let mut start = px(0.0);
        for b in &line.wrap_boundaries {
            let x = layout.runs[b.run_ix].glyphs[b.glyph_ix].position.x;
            widest = widest.max(x - start);
            start = x;
        }
        widest = widest.max(layout.width - start);
    }
    // No row is wider than this, so GPUI breaks the text at the same places in it.
    Some(f32::from(widest).ceil().min(f32::from(room)))
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let style = self.style.clone().unwrap_or_else(|| TooltipStyle::theme(Theme::get(cx)));
        let boxed = tip_box(&self.text, &style, false, window, cx);
        let pad = POINTER_OFFSET - GPUI_POINTER_GAP;
        div().when(self.at_pointer, |d| d.py(px(pad))).child(boxed.when(self.at_pointer, |b| b.relative().left(px(-GPUI_POINTER_GAP))))
    }
}

/// A tooltip's box around `text` in `style`, its lines `centered` on the widest (`TextAlignment="Center"`) or not, for a caller that draws it in an
/// element of its own rather than in a view ([`Tooltip::content_styled`]).
pub fn tip_box(text: &SharedString, style: &TooltipStyle, centered: bool, window: &mut Window, cx: &App) -> gpui::Div {
    let theme = Theme::get(cx);
    let (line, below) = text_lines(style.text_size * theme.line_height);
    let wrapped = wrapped_text_width(text, style, window, cx);
    style
        .frame(line, theme)
        .text_color(hsla(style.foreground))
        .child(div().pb(px(below)).when_some(wrapped, |d, w| d.w(px(w))).when(centered, |d| d.text_center()).child(text.clone()))
}

/// The line height to give GPUI for tooltip text whose font's line is `exact` pixels, and the padding below the text.
/// Avalonia lays the text out in the font's own line height and rounds the `TextBlock`'s height up to whole pixels,
/// not each line's: one line of 13px Segoe UI (17.3) is 18 high, two are 35 (measured on the C# Task settings' PNG
/// compression level tooltip: 49 high, where a whole 18 a line made ours 50). GPUI rounds a line to whole pixels
/// (`line_height_in_pixels`: 17.3 to 17), so where that rounds down the text gets the pixel rounding up adds once,
/// below it: 18, 35 and 52 for one, two and three lines, as Avalonia's. Where it rounds up (12px Segoe UI, 15.96 to
/// 16) there is nothing to add: 16, 32, 48.
fn text_lines(exact: f32) -> (f32, f32) {
    let line = exact.round();
    (line, exact.ceil() - line)
}

/// Tooltips on any element with an id.
pub trait TooltipExt: StatefulInteractiveElement + Sized {
    /// `ToolTip.Tip = text` on anything but a `Button` (a label, `Border`, check box, combo box, `ToggleButton`...):
    /// the tooltip in the theme's style, its text SemiBold, after [`SHOW_DELAY`], and `text` as the element's
    /// description for screen readers ([`crate::a11y::help_text`]).
    fn tip(self, text: impl Into<SharedString>) -> Self {
        attach(self, text.into(), Look::On(TipOn::Other))
    }

    /// [`TooltipExt::tip`] on a `Button` or on something inside one: its text Regular.
    fn button_tip(self, text: impl Into<SharedString>) -> Self {
        attach(self, text.into(), Look::On(TipOn::Button))
    }

    /// [`TooltipExt::tip`] while `enabled`. A disabled control shows no tooltip (`ToolTip.ShowOnDisabled` is off) but
    /// keeps `text` as its help text.
    fn tip_if_enabled(self, enabled: bool, text: impl Into<SharedString>) -> Self {
        if enabled { self.tip(text) } else { crate::a11y::help_text(self, text) }
    }

    /// [`TooltipExt::button_tip`] while `enabled`, as [`TooltipExt::tip_if_enabled`].
    fn button_tip_if_enabled(self, enabled: bool, text: impl Into<SharedString>) -> Self {
        if enabled { self.button_tip(text) } else { crate::a11y::help_text(self, text) }
    }

    /// [`TooltipExt::tip`] in a window's own tooltip style.
    fn tip_styled(self, text: impl Into<SharedString>, style: TooltipStyle) -> Self {
        attach(self, text.into(), Look::Styled(style))
    }
}

impl<E: StatefulInteractiveElement + Sized> TooltipExt for E {}

/// How an attached tooltip looks: the theme's for its control, read when it opens, or a window's own.
enum Look {
    On(TipOn),
    Styled(TooltipStyle),
}

/// How long after [`SHOW_DELAY`] a press still shuts a tooltip whose delay was running when the press came: the
/// delay's timer can fire late on a busy UI thread. A tooltip whose pointer arrived this soon after a press stays shut
/// too, as Avalonia's stays shut after a press until the pointer leaves the control.
const PRESS_GRACE: Duration = Duration::from_millis(250);

/// Which tooltip a press was on: its window, the element's id and the tooltip's text.
#[derive(Clone, Debug, PartialEq)]
struct TipKey {
    window: WindowId,
    id: Option<ElementId>,
    text: SharedString,
}

/// Presses on elements with a tooltip (#1412). Avalonia's `ToolTipService` cancels a pending tooltip, and closes an
/// open one, when the control is pressed, and it doesn't open again until the pointer leaves the control or the
/// window under it changes (measured on the C# main window's task list: a right click 100 ms after the pointer
/// reached a row opens only the menu; a left click closes the row's tooltip and it stays shut while the pointer
/// rests). GPUI closes an open tooltip on a press but leaves a pending one waiting, and its delay's timer opens it
/// without looking at what is under the pointer by then (`show_tooltip` in gpui-pre's `div.rs`), so a right click
/// within the delay opened the row's tooltip over its context menu. The element's press is noted here, and a
/// tooltip that comes due within [`SHOW_DELAY`] and [`PRESS_GRACE`] of a press on it opens empty: GPUI keeps it,
/// showing nothing, until the pointer leaves the element.
struct PressLog<K> {
    presses: Vec<(K, Instant)>,
}

impl<K> Default for PressLog<K> {
    fn default() -> Self {
        Self { presses: Vec::new() }
    }
}

impl<K: PartialEq> PressLog<K> {
    /// Notes a press on `key` at `at`.
    fn press(&mut self, key: K, at: Instant, delay: Duration) {
        self.forget_before(at, delay);
        self.presses.retain(|(k, _)| *k != key);
        self.presses.push((key, at));
    }

    /// Whether the tooltip of `key` coming due at `at` after `delay` stays shut: a press on it came at most `delay`
    /// and [`PRESS_GRACE`] before. The press is used up, so the next time the tooltip comes due it opens.
    fn shuts(&mut self, key: &K, at: Instant, delay: Duration) -> bool {
        self.forget_before(at, delay);
        let Some(index) = self.presses.iter().position(|(k, _)| k == key) else { return false };
        self.presses.remove(index);
        true
    }

    fn forget_before(&mut self, at: Instant, delay: Duration) {
        self.presses.retain(|(_, pressed)| at.saturating_duration_since(*pressed) <= delay + PRESS_GRACE);
    }
}

#[derive(Default)]
struct TipPresses(PressLog<TipKey>);

impl Global for TipPresses {}

/// What a tooltip shut by a press draws: nothing.
struct ShutTip;

impl Render for ShutTip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        gpui::Empty
    }
}

fn attach<E: StatefulInteractiveElement>(mut element: E, text: SharedString, look: Look) -> E {
    let tip = text.clone();
    let tip_text = text.clone();
    let id = element.interactivity().element_id.clone();
    let key = move |window: &Window| TipKey { window: window.window_handle().window_id(), id: id.clone(), text: text.clone() };
    let pressed = key.clone();
    let element = element
        .capture_any_mouse_down(move |_, window, cx| {
            let at = cx.background_executor().now();
            cx.default_global::<TipPresses>().0.press(pressed(window), at, SHOW_DELAY);
        })
        .tooltip(move |window, cx| {
            let at = cx.background_executor().now();
            let shut = cx.default_global::<TipPresses>().0.shuts(&key(window), at, SHOW_DELAY);
            #[cfg(test)]
            tests::BUILT.with(|built| built.borrow_mut().push(!shut));
            if shut {
                return cx.new(|_| ShutTip).into();
            }
            let style = match &look {
                Look::On(on) => TooltipStyle::on(Theme::get(cx), *on),
                Look::Styled(style) => style.clone(),
            };
            let text = tip.clone();
            cx.new(|_| Tooltip { text, style: Some(style), at_pointer: true }).into()
        })
        .tooltip_show_delay(SHOW_DELAY);
    crate::a11y::help_text(element, tip_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, InteractiveElement as _, Modifiers, MouseButton};

    /// Where Avalonia puts a tooltip of `size` with `Placement="Right"` for a control at `anchor` (x, y, width, height):
    /// its left edge on the control's right edge and its middle on the control's, moved down by the `VerticalOffset`
    /// that still applies, [`POINTER_OFFSET`]. Measured on the C# Photo editor's Lasso tool (a 32x29 button): the
    /// 299x44 tooltip at the button's right edge, its top 2px above the button's middle.
    fn right_placement(anchor: (f32, f32, f32, f32), size: (f32, f32)) -> (f32, f32) {
        (anchor.0 + anchor.2, anchor.1 + anchor.3 / 2.0 - size.1 / 2.0 + POINTER_OFFSET)
    }

    thread_local! {
        /// Each tooltip [`attach`]'s builder made: `true` opened, `false` shut by a press.
        pub(super) static BUILT: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    struct Target;

    impl Render for Target {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            div().size_full().child(div().id("target").w(px(50.0)).h(px(50.0)).tip("Tip"))
        }
    }

    #[gpui::test]
    fn a_right_click_within_the_delay_keeps_the_tooltip_from_opening_over_the_menu(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let (_, cx) = cx.add_window_view(|_, _| Target);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (on, off) = (point(px(10.0), px(10.0)), point(px(200.0), px(200.0)));
        let ms = Duration::from_millis;
        let built = || BUILT.with(|b| std::mem::take(&mut *b.borrow_mut()));
        built();
        // The pointer rests on the element: its tooltip opens after the delay.
        cx.simulate_mouse_move(on, None, Modifiers::none());
        cx.executor().advance_clock(SHOW_DELAY + ms(10));
        cx.run_until_parked();
        assert_eq!(built(), [true]);
        // It leaves, comes back, and the element is right-clicked 100 ms later (#1412): the tooltip comes due while
        // the menu is open, and stays shut.
        cx.simulate_mouse_move(off, None, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_move(on, None, Modifiers::none());
        cx.executor().advance_clock(ms(100));
        cx.simulate_mouse_down(on, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(on, MouseButton::Right, Modifiers::none());
        cx.executor().advance_clock(SHOW_DELAY);
        cx.run_until_parked();
        // GPUI Fast drops a tooltip still waiting on its delay at the press, so nothing is built; one that waits again
        // (the pointer moves on the element after the press) comes due shut.
        assert!(!built().contains(&true), "no tooltip over the menu");
        // Once the pointer has left and come back, the tooltip opens again.
        cx.simulate_mouse_move(off, None, Modifiers::none());
        cx.run_until_parked();
        cx.executor().advance_clock(SHOW_DELAY + PRESS_GRACE);
        cx.simulate_mouse_move(on, None, Modifiers::none());
        cx.executor().advance_clock(SHOW_DELAY + ms(10));
        cx.run_until_parked();
        assert_eq!(built(), [true]);
    }

    #[test]
    fn a_tooltip_opens_20px_below_the_pointer_or_above_it_near_the_bottom() {
        let area = (0.0, 0.0, 950.0, 720.0);
        // Measured on the C# app: Hotkey settings' Edit task settings button, 124 x 32, at the pointer's x and 20 below.
        assert_eq!(pointer_placement((533.0, 160.0), (124.0, 32.0), area), (533.0, 180.0));
        assert_eq!(pointer_placement((533.0, 700.0), (124.0, 32.0), area), (533.0, 648.0));
        assert_eq!(pointer_placement((900.0, 160.0), (124.0, 32.0), area), (776.0, 180.0));
    }

    #[test]
    fn gpuis_placement_of_the_padded_view_lands_where_avalonia_puts_the_tooltip() {
        let viewport = (950.0, 720.0);
        let area = (0.0, 0.0, viewport.0, viewport.1);
        for (pointer, size) in [((533.0, 160.0), (124.0, 32.0)), ((10.0, 10.0), (300.0, 50.0)), ((400.0, 640.0), (200.0, 32.0)), ((400.0, 700.0), (124.0, 32.0))] {
            assert_eq!(gpui_placement(pointer, size, viewport), pointer_placement(pointer, size, area), "{pointer:?} {size:?}");
        }
        // Within 20px of the bottom the padding below sends it above the pointer, where Avalonia's still fits below.
        assert_eq!(gpui_placement((400.0, 660.0), (200.0, 32.0), viewport), (400.0, 608.0));
        assert_eq!(pointer_placement((400.0, 660.0), (200.0, 32.0), area), (400.0, 680.0));
        // Flipped left at the right edge GPUI keeps a gap of its own: 2px left of Avalonia's.
        assert_eq!(gpui_placement((900.0, 160.0), (124.0, 32.0), viewport), (774.0, 180.0));
    }

    #[test]
    fn a_right_placed_tooltip_starts_at_the_controls_right_edge_20px_below_its_middle() {
        // A button like the C# Photo editor's Lasso tool, client 5,126 32x29 (its middle at 140.5); the tooltip 299x44.
        assert_eq!(right_placement((5.0, 126.0, 32.0, 29.0), (299.0, 44.0)), (37.0, 138.5));
        // From GPUI's origin, the pointer at 20,140 plus its 1px gap: 16 right, the middle 19.5 down, taken as 19, so
        // the box's top is at 138, where Avalonia's popup drops the half pixel of 138.5.
        let (left, middle) = right_offsets((5.0, 126.0, 32.0, 29.0), (20.0, 140.0));
        assert_eq!((left, middle), (16.0, 19.0));
        assert_eq!((20.0 + 1.0 + left, 140.0 + 1.0 + middle - 44.0 / 2.0), (37.0, 138.0));
    }

    #[test]
    fn tooltip_text_is_as_tall_as_avalonias_text_block_for_one_two_and_three_lines() {
        let height = |exact: f32, lines: f32| {
            let (line, below) = text_lines(exact);
            line * lines + below
        };
        // 13px Segoe UI (2724/2048 a pixel): Avalonia rounds 17.3, 34.6 and 51.9 up.
        let segoe_13 = 13.0 * 2724.0 / 2048.0;
        assert_eq!([1.0, 2.0, 3.0].map(|n| height(segoe_13, n)), [18.0, 35.0, 52.0]);
        // 12px Segoe UI, the editors' tooltips: 15.96, 31.92, 47.88 up.
        let segoe_12 = 12.0 * 2724.0 / 2048.0;
        assert_eq!([1.0, 2.0, 3.0].map(|n| height(segoe_12, n)), [16.0, 32.0, 48.0]);
    }

    #[test]
    fn the_theme_style_is_fluents_tooltip_around_sharexs_text_block() {
        let dark = TooltipStyle::theme(&Theme::new(sharex_theme::ThemeKind::Dark));
        assert_eq!((dark.background, dark.border, dark.radius, dark.padding, dark.max_width), (Rgba8::rgb(0x2B2B2B), Rgba8::rgb(0x1C1C1C), 5.0, [8.0, 5.0, 8.0, 7.0], 320.0));
        assert_eq!((dark.text_size, dark.weight), (13.0, FontWeight::NORMAL));
        let light = TooltipStyle::theme(&Theme::new(sharex_theme::ThemeKind::Light));
        assert_eq!((light.background, light.border), (Rgba8::rgb(0xF2F2F2), Rgba8::rgb(0xD0D0D0)));
    }

    #[test]
    fn a_press_shuts_the_tooltip_that_was_waiting_to_open_and_only_that_one() {
        let ms = Duration::from_millis;
        let t0 = Instant::now();
        let mut log = PressLog::default();
        // The pointer reached the row at t0 and the row was right-clicked 100 ms later (#1412): the tooltip coming due
        // at 400 ms stays shut, even when its timer fires late.
        log.press("row", t0 + ms(100), SHOW_DELAY);
        assert!(!log.shuts(&"other row", t0 + ms(400), SHOW_DELAY));
        assert!(log.shuts(&"row", t0 + ms(400) + ms(200), SHOW_DELAY));
        // Used up: the next time the row's tooltip comes due, after the pointer left it and came back, it opens.
        assert!(!log.shuts(&"row", t0 + ms(2000), SHOW_DELAY));
        // A press long before the tooltip came due is forgotten: the pointer left the element and came back since.
        log.press("button", t0, SHOW_DELAY);
        assert!(!log.shuts(&"button", t0 + SHOW_DELAY + PRESS_GRACE + ms(1), SHOW_DELAY));
        // A second press on the same element replaces the first.
        log.press("button", t0, SHOW_DELAY);
        log.press("button", t0 + ms(300), SHOW_DELAY);
        assert_eq!(log.presses.len(), 1);
        assert!(log.shuts(&"button", t0 + ms(700), SHOW_DELAY));
    }

    #[test]
    fn a_tooltips_text_is_regular_on_a_button_and_semibold_on_anything_else() {
        // Measured with ShareX's styles (#1049): "Edit task settings..." 124 wide on a `Button`, 128 elsewhere.
        assert_eq!((TipOn::Button.weight(), TipOn::Other.weight()), (FontWeight::NORMAL, FontWeight::SEMIBOLD));
        for kind in [sharex_theme::ThemeKind::Dark, sharex_theme::ThemeKind::Light] {
            let theme = Theme::new(kind);
            assert_eq!(TooltipStyle::on(&theme, TipOn::Button), TooltipStyle::theme(&theme));
            assert_eq!(TooltipStyle::on(&theme, TipOn::Other), TooltipStyle::theme(&theme).with_weight(FontWeight::SEMIBOLD));
        }
    }
}
