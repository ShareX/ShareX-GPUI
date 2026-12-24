//! The editor theme's own controls, for its dialogs, panels and options bars (`PhotoEditorTheme.axaml`): the slider,
//! the text field frame, the flat `Button` and `Button.icon`, the `ComboBox` box, the compact `CheckBox` and
//! `Border.vsep`.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, px, relative, App, Bounds, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::photo_editor::colors as c;
use sharex_photo_editor::color::Color;
use sharex_theme::Rgba8;
use sharex_ui::{hsla, icon, Theme};
use std::cell::Cell;
use std::rc::Rc;

/// `Slider:horizontal`'s track (`Background`).
const SLIDER_TRACK: Rgba8 = Rgba8::rgb(0x5A5A5A);
/// The thumb's fill and ring.
const SLIDER_THUMB: Rgba8 = Rgba8::rgb(0xE6E6E6);
const SLIDER_THUMB_RING: Rgba8 = Rgba8::rgb(0x262626);
/// `TextBox:pointerover`'s border.
const FIELD_BORDER_HOVER: Rgba8 = Rgba8::rgb(0x5C5C5C);
/// A combo box's fill when hovered, the check box's outline, and checked: its fill and check.
const COMBO_HOVER: Rgba8 = Rgba8::rgb(0x2C2C2C);
const CHECK_BORDER: Rgba8 = Rgba8::rgb(0x8A8A8A);
const CHECKED: Rgba8 = Rgba8::rgb(0xD9D9D9);
const CHECK_GLYPH: Rgba8 = Rgba8::rgb(0x1E1E1E);

/// The thumb's size (`Thumb Width="12" Height="12"`).
const THUMB: f32 = 12.0;

/// A control's `Height`, `MinHeight` or `Width` of `value` logical pixels as Avalonia lays it out at the current
/// window's scale ([`sharex_ui::border::scale`]): up to whole device pixels (`layout_round::round_up`), where GPUI
/// rounds a half toward zero. At 125% the theme's 22px fields are 28 device pixels in the reference and 27 in GPUI, so a
/// dialog's rows drifted a pixel a row.
pub fn up(value: f32) -> Pixels {
    px(sharex_ui::layout_round::round_up(value, sharex_ui::border::scale()))
}

/// The height of the editor theme's `TextBox` holding one line of `font_size` text spaced `line_height` (the
/// theme's), with a `MinHeight` of `min`, at `scale`: its 1px border and 1px vertical padding, each rounded on its own
/// (halves to even), round the line's height rounded up, at least `min` rounded up. At 100% that is 20 (or `min`), at
/// 125% 24 device pixels and at 150% 32, as measured on the reference's prompt (#1087's dialogs part).
pub fn text_box_height(min: f32, font_size: f32, line_height: f32, scale: f32) -> f32 {
    use sharex_ui::layout_round::{round, round_up};
    let parts = 2.0 * round(1.0, scale) + 2.0 * round(1.0, scale) + round_up(font_size * line_height, scale);
    round_up(min, scale).max(parts)
}

/// The dialogs' single-line `TextBox`, at least `min` high: a 1px outline, Fluent's 2px accent one while it has the
/// keyboard, measured on the reference at 100%; at 125% and 150% its parts are each rounded ([`text_box_height`]).
/// `name` is for screen readers.
pub fn text_box(input: &gpui::Entity<gpui::component::input::InputState>, name: impl Into<SharedString>, min: f32, window: &Window, cx: &App) -> gpui::Div {
    let focused = gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window);
    let (border, color, padding) = if focused { (2.0, accent_border(cx), 4.0) } else { (1.0, c::FIELD_BORDER, 5.0) };
    div()
        .w_full()
        .h(px(text_box_height(min, 12.0, Theme::get(cx).line_height, window.scale_factor())))
        .rounded(px(2.0))
        .scaled_border(border)
        .border_color(hsla(color))
        .px(px(padding))
        .bg(hsla(c::FIELD))
        .text_color(hsla(c::TEXT))
        .flex()
        .items_center()
        .child(sharex_ui::text_menu::input(
            gpui::component::Sizable::with_size(sharex_ui::a11y::text_input(sharex_ui::fields::input(input), name), gpui::component::Size::XSmall).h(px(16.0)),
            input,
        ))
}

/// `Track`: the value at `x` in a track `left`..`left + width` wide with the thumb's width taken off, clamped to the
/// range.
pub fn slider_value_at(x: f32, left: f32, width: f32, min: f32, max: f32) -> f32 {
    let room = (width - THUMB).max(1.0);
    let fraction = ((x - left - THUMB / 2.0) / room).clamp(0.0, 1.0);
    min + fraction * (max - min)
}

/// The value a key moves the slider to (`Slider.OnKeyDown`: arrows by `SmallChange` 1, Page Up and Down by
/// `LargeChange` 10, Home and End to the ends), or `None` for a key it doesn't take.
pub fn slider_key_value(key: &str, value: f32, min: f32, max: f32) -> Option<f32> {
    let v = match key {
        "left" | "down" => value - 1.0,
        "right" | "up" => value + 1.0,
        "pagedown" => value - 10.0,
        "pageup" => value + 10.0,
        "home" => min,
        "end" => max,
        _ => return None,
    };
    Some(v.clamp(min, max))
}

/// What a [`slider`] keeps between frames: where it was drawn, and whether a drag is on. Keep one per slider in the
/// view that draws it.
#[derive(Clone, Default)]
pub struct SliderState {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    dragging: Rc<Cell<bool>>,
    /// [`crate::dialogs::opened`] when the drag started: a dialog opened since ends it.
    dialogs: Rc<Cell<u64>>,
}

impl SliderState {
    /// Ends a drag (the slider went away or stopped taking input): moves no longer change the value.
    pub fn end_drag(&self) {
        self.dragging.set(false);
    }
}

/// `Slider:horizontal` in the editor theme: 18 high, a 2px #5A5A5A track 6px in from each end (radius 1), and a 12px
/// round #E6E6E6 thumb with a 1px #262626 ring placed along the track by the value. A press moves the thumb there and
/// a drag follows the pointer, outside the slider too; the keys move it as [`slider_key_value`] says. `on_change` gets
/// every new value (rounding is the caller's, as `SliderNumber` rounds). `name` is for screen readers.
pub fn slider(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    focus: &FocusHandle,
    state: &SliderState,
    value: f32,
    min: f32,
    max: f32,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let p = editor_palette(cx);
    let fraction = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    let (bounds, dragging, dialogs) = (state.bounds.clone(), state.dragging.clone(), state.dialogs.clone());
    let on_change = Rc::new(on_change);
    let set_at = {
        let (bounds, on_change) = (bounds.clone(), on_change.clone());
        move |x: Pixels, window: &mut Window, cx: &mut App| {
            let b = bounds.get();
            on_change(slider_value_at(f32::from(x), f32::from(b.origin.x), f32::from(b.size.width), min, max), window, cx);
        }
    };
    let press = {
        let (set_at, dragging, dialogs) = (set_at.clone(), dragging.clone(), dialogs.clone());
        move |e: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            dragging.set(true);
            dialogs.set(crate::dialogs::opened());
            set_at(e.position.x, window, cx);
        }
    };
    // A screen reader's Increment and Decrement move it as the arrow keys do.
    let on_step: Rc<dyn Fn(bool, &mut Window, &mut App)> = {
        let on_change = on_change.clone();
        Rc::new(move |up, window, cx| {
            if let Some(v) = slider_key_value(if up { "right" } else { "left" }, value, min, max) {
                on_change(v, window, cx);
            }
        })
    };
    let key = {
        move |e: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let m = &e.keystroke.modifiers;
            if m.control || m.alt || m.shift || m.platform {
                return;
            }
            if let Some(v) = slider_key_value(&e.keystroke.key, value, min, max) {
                cx.stop_propagation();
                on_change(v, window, cx);
            }
        }
    };
    let track = div().absolute().left(px(6.0)).right(px(6.0)).top(px(8.0)).h(px(2.0)).rounded(px(1.0)).bg(hsla(SLIDER_TRACK));
    // The thumb at `fraction` of the room the track leaves it: one offset, rounded once as `Track` arranges it (a
    // relative left and a margin round apart, a pixel off).
    let thumb = div().absolute().top(px(3.0)).left_0().right(px(THUMB)).h(px(THUMB)).child(
        div()
            .absolute()
            .top_0()
            .left(relative(fraction))
            .size(px(THUMB))
            .rounded_full()
            .scaled_border(1.0)
            .border_color(hsla(SLIDER_THUMB_RING))
            .bg(hsla(SLIDER_THUMB)),
    );
    sharex_ui::a11y::RangeA11y::new(name, value as f64, min as f64, max as f64, 1.0)
        .apply(div().id(id), gpui::Role::Slider, on_step)
        .track_focus(focus)
        .relative()
        .h(px(18.0))
        .w_full()
        .child(track)
        .child(thumb)
        .child({
            let (bounds, dragging, set_at) = (bounds, dragging.clone(), set_at.clone());
            canvas(
                move |b, _, _| bounds.set(b),
                move |_, _, window, _| {
                    // A drag follows the pointer anywhere until the button comes up.
                    if !dragging.get() {
                        return;
                    }
                    // The release ends it wherever it comes (the slider's own `on_mouse_up` only hears it over the
                    // slider), so a later press elsewhere doesn't drag it.
                    let released = dragging.clone();
                    window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, _, _| {
                        if phase == gpui::DispatchPhase::Capture && e.button == MouseButton::Left {
                            released.set(false);
                        }
                    });
                    let (dragging, set_at, dialogs) = (dragging.clone(), set_at.clone(), dialogs.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase != gpui::DispatchPhase::Bubble || !dragging.get() {
                            return;
                        }
                        // A dialog opened since it started (the keyboard opened one mid-drag) ends it, open or closed
                        // again, as the window loses the pointer to it.
                        if e.pressed_button != Some(MouseButton::Left) || dialogs.get() != crate::dialogs::opened() {
                            dragging.set(false);
                            return;
                        }
                        set_at(e.position.x, window, cx);
                    });
                },
            )
            .absolute()
            .inset_0()
        })
        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
            press(e, window, cx);
            window.refresh();
        })
        .on_mouse_up(MouseButton::Left, {
            let dragging = dragging.clone();
            move |_, _, _| dragging.set(false)
        })
        // A release off the slider ends the drag too, also one that comes before the frame after the press.
        .on_mouse_up_out(MouseButton::Left, {
            move |_, _, _| dragging.set(false)
        })
        .on_key_down(key)
        // The focus adorner while the keyboard focused it; Enter goes on to the dialog's default button, as the
        // slider doesn't take it.
        .child(sharex_ui::focus::adorner_for(focus, &p))
}

/// `TextBox` in the editor theme around an input: a #262626 field with a 1px #454545 border (#5C5C5C under the
/// pointer, the accent border while `focus` has it), radius 2, at least 22 high, 5 in from the sides (an extra-small
/// input inside is 20 high, which with the border makes the 22).
pub fn field(focus: &FocusHandle, window: &Window, cx: &App) -> gpui::Div {
    let p = editor_palette(cx);
    let focused = focus.is_focused(window);
    div()
        .min_h(up(22.0))
        // GPUI's 5px (7 device pixels at 150%) puts the text where the reference does; halves to even would be 8.
        .px(px(5.0))
        .flex()
        .items_center()
        .rounded(px(2.0))
        .scaled_border(1.0)
        .border_color(hsla(if focused { p.accent_border } else { c::FIELD_BORDER }))
        .when(!focused, |d| d.hover(|s| s.border_color(hsla(FIELD_BORDER_HOVER))))
        .bg(hsla(c::FIELD))
        .text_color(hsla(c::TEXT))
}

/// The placeholder of the editor theme's `TextBox`, shown while `state` is empty: its `PART_Placeholder` is a
/// `TextBlock`, which the theme draws in `PE.Font` at 12, Regular, in [`c::PLACEHOLDER`] (#1135). Place it over the
/// input in a `relative` [`field`], `inset` pixels in from the field's border, where the input's text starts. Like
/// [`sharex_ui::fields::watermark`], it reaches assistive technology as the input's placeholder.
pub fn watermark(state: &gpui::Entity<gpui::component::input::InputState>, text: impl Into<SharedString>, inset: f32, cx: &App) -> Option<gpui::Div> {
    let text = text.into();
    sharex_ui::a11y::note_watermark(state.entity_id(), text.clone());
    state.read(cx).value().is_empty().then(|| {
        div()
            .absolute()
            .inset_0()
            .pl(px(inset))
            .flex()
            .items_center()
            .text_font(Theme::get(cx).font_family)
            .text_size(px(12.0))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(c::PLACEHOLDER))
            .whitespace_nowrap()
            .overflow_hidden()
            .child(text)
    })
}

/// `Border.vsep`: a 1px divider 20 high with 6 on each side.
pub fn vsep() -> gpui::Div {
    div().flex_none().w(px(1.0)).h(px(20.0)).mx(px(6.0)).bg(hsla(c::DIVIDER))
}

/// `Button`: flat, a thin outline, radius 4, padding 10,2, at least 24 high, 12px text; the hover fill with a lighter
/// outline, the pressed fill. A primary button's outline is the accent's border colour.
pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, accent_border: Option<Rgba8>) -> gpui::Stateful<gpui::Div> {
    let text = text.into();
    button_frame(id, text.clone(), accent_border).child(text)
}

/// The box of a [`button`], enabled or not, in the outline and text colour given.
fn button_box(id: impl Into<ElementId>, name: SharedString, border: gpui::Hsla, text: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::button(div().id(id), name)
        .flex_none()
        .min_h(px(24.0))
        .px(px(10.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .text_color(text)
        .whitespace_nowrap()
}

/// [`button`] without its text, for a button that shows something else (named `name` for screen readers).
pub fn button_frame(id: impl Into<ElementId>, name: impl Into<SharedString>, accent_border: Option<Rgba8>) -> gpui::Stateful<gpui::Div> {
    button_box(id, name.into(), hsla(accent_border.unwrap_or(c::BUTTON_BORDER)), hsla(c::TEXT))
        // The hover outline wins over a primary button's accent one (a style trigger beats the template binding).
        .hover(|s| s.bg(hsla(c::HOVER)).border_color(hsla(c::BUTTON_BORDER_HOVER)))
        .active(|s| s.bg(hsla(c::PRESSED)))
}

/// A disabled [`button`]: Fluent's disabled look (no outline, the disabled foreground, base at 0x66, under the
/// presenter's 0.4 opacity), no hover or pressed fill, and no clicks.
pub fn button_disabled(id: impl Into<ElementId>, text: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    let text = text.into();
    button_box(id, text.clone(), gpui::transparent_black(), gpui::rgba(0xFFFF_FF29).into()).child(text)
}

/// `Button.icon` sized `width` by `height`: no outline, radius 3, the hover fill and the pressed fill; checked, the
/// selected fill.
pub fn icon_button(id: impl Into<ElementId>, tip: impl Into<SharedString>, key: &'static str, icon_size: f32, (width, height): (f32, f32), checked: bool) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::button(div().id(id), tip.into())
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded(px(3.0))
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| d.bg(hsla(c::SELECTED)))
        .when(!checked, |d| d.hover(|s| s.bg(hsla(c::HOVER))))
        .active(|s| s.bg(hsla(c::PRESSED)))
        .child(icon(key, icon_size, c::TEXT))
}

/// The frame of a `ComboBox` (and a field without focus of its own): the field fill, its outline, radius 2, at least
/// 22 high; the outline lighter when hovered. A text box is [`field`], which shows the focus.
pub fn frame(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    frame_without_hover(id).hover(|s| s.border_color(hsla(FIELD_BORDER_HOVER)))
}

/// [`frame`] without its hover style, for a control that sets its own (GPUI takes one hover style per element).
fn frame_without_hover(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .min_h(px(22.0))
        .rounded(px(2.0))
        .scaled_border(1.0)
        .border_color(hsla(c::FIELD_BORDER))
        .bg(hsla(c::FIELD))
        .text_size(px(12.0))
        .text_color(hsla(c::TEXT))
}

/// A `ComboBox` closed: the field with the chosen text (padding 6,0,4,0) and Fluent's own drop-down glyph
/// (`ComboBoxIcon` in a 12 by 12 box, its strokes under a pixel) in the dim text colour, 6 from the right; hovered, a
/// darker fill.
pub fn combo_box_fluent(id: impl Into<ElementId>, text: impl Into<SharedString>, min_width: f32) -> gpui::Stateful<gpui::Div> {
    combo(id, text, min_width, fluent_combo_glyph(c::TEXT_DIM).into_any_element(), true)
}

/// The Fluent combo disabled (`IsEnabled = false`), as measured on the reference: the dialog's fill, a darker outline,
/// the text as it is and a dimmer glyph; no hover.
pub fn combo_box_fluent_disabled(id: impl Into<ElementId>, text: impl Into<SharedString>, min_width: f32) -> gpui::Stateful<gpui::Div> {
    combo(id, text, min_width, fluent_combo_glyph(COMBO_DISABLED_GLYPH).into_any_element(), false).bg(hsla(c::CHROME)).border_color(hsla(COMBO_DISABLED_BORDER))
}

/// A disabled combo's outline and glyph (measured: 30 and 105 grey).
const COMBO_DISABLED_BORDER: Rgba8 = Rgba8::rgb(0x1E1E1E);
const COMBO_DISABLED_GLYPH: Rgba8 = Rgba8::rgb(0x696969);

/// Fluent's `ComboBoxIcon` (`M1939 486L2029 576L1024 1581L19 576L109 486L1024 1401Z`) fitted in 12 by 12, centred.
fn fluent_combo_glyph(color: Rgba8) -> impl IntoElement {
    const POINTS: [(f32, f32); 6] = [(1939.0, 486.0), (2029.0, 576.0), (1024.0, 1581.0), (19.0, 576.0), (109.0, 486.0), (1024.0, 1401.0)];
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let scale = 12.0 / 2010.0;
            // Measured on the reference at 100%: the chevron sits half a pixel further right and higher
            // than centring it in the box gives.
            let top = (12.0 - 1095.0 * scale) / 2.0 - 0.5;
            let (x0, y0) = (f32::from(bounds.origin.x) + 0.5, f32::from(bounds.origin.y));
            let points = POINTS.map(|(x, y)| gpui::point(px(x0 + (x - 19.0) * scale), px(y0 + top + (y - 486.0) * scale)));
            sharex_ui::hairline::fill_polygon(window, &points, hsla(color));
        },
    )
    .size(px(12.0))
}

/// The left padding that puts a box's text where Fluent's `ComboBox` and `NumericUpDown` templates put it: `inset`
/// from the box's outer edge (the template draws the border beside the content, not round it), rounded as Avalonia
/// arranges it (halves to even), less the 1px border GPUI lays out inside the box. GPUI rounds a padding half toward
/// zero, so a plain 5 put the text at 7 device pixels at 125%, where the reference's is at 8 (#1407); at 100% and
/// 150% the two agree (6 and 9).
pub fn text_inset(inset: f32) -> Pixels {
    px(text_inset_at(inset, sharex_ui::border::scale()))
}

/// [`text_inset`] at `scale`, in logical pixels.
fn text_inset_at(inset: f32, scale: f32) -> f32 {
    sharex_ui::layout_round::round(inset, scale) - sharex_ui::border::width_at(1.0, scale)
}

fn combo(id: impl Into<ElementId>, text: impl Into<SharedString>, min_width: f32, glyph: gpui::AnyElement, hover: bool) -> gpui::Stateful<gpui::Div> {
    let text: SharedString = text.into();
    sharex_ui::a11y::name(frame_without_hover(id), text.clone())
        .min_w(up(min_width))
        .h(up(22.0))
        .pl(text_inset(6.0))
        .pr(px(4.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .when(hover, |d| d.hover(|s| s.bg(hsla(COMBO_HOVER)).border_color(hsla(FIELD_BORDER_HOVER))))
        .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().child(text))
        .child(div().flex_none().mr(px(6.0)).child(glyph))
}

/// The 14 px circle of a `RadioButton`: a black dot on the accent when `checked`, else an outline in `outline`.
pub fn radio_glyph(checked: bool, outline: Rgba8, cx: &App) -> gpui::Div {
    let circle = div().flex_none().size(px(14.0)).rounded_full().flex().items_center().justify_center();
    if checked {
        circle.bg(hsla(accent_border(cx))).child(div().size(px(6.0)).rounded_full().bg(gpui::black()))
    } else {
        circle.scaled_border(1.0).border_color(hsla(outline))
    }
}

/// `CheckBox`: a 20px box (radius 2, the field fill and a grey outline; checked, light with a dark check) in a 20 high
/// row, 6 before the 12px label. The theme's 14px `NormalRectangle` doesn't take in the C# app: captured, the box is 20
/// square, Fluent's own size. A checked box's label is white (`CheckBoxForegroundChecked`, measured on the reference:
/// the options bar's and the dialogs' checked labels are 255, unchecked ones the text colour).
pub fn check_box(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool, on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    check_box_row(id, label.into(), checked, (CHECKED, CHECK_GLYPH), if checked { c::WHITE } else { c::TEXT })
        .cursor_pointer()
        .on_click(move |_, window, cx| on_toggle(!checked, window, cx))
}

/// The box and label of a [`check_box`], enabled or not: the fill and check of a checked box, and the label's colour.
fn check_box_row(id: impl Into<ElementId>, label: SharedString, checked: bool, (fill, glyph): (Rgba8, Rgba8), text: Rgba8) -> gpui::Stateful<gpui::Div> {
    let boxed = div().flex_none().size(px(20.0)).rounded(px(2.0)).scaled_border(1.0).flex().items_center().justify_center();
    let boxed = if checked {
        // The glyph draws about 12 wide (`CheckGlyph` 12 in a 16 `Viewbox`); the icon set's check has room round it.
        boxed.bg(hsla(fill)).border_color(hsla(fill)).child(icon(sharex_icons::app::CHECK, 16.0, glyph))
    } else {
        boxed.bg(hsla(c::FIELD)).border_color(hsla(CHECK_BORDER))
    };
    sharex_ui::a11y::name(sharex_ui::a11y::check_box(div().id(id), "", checked), label.clone())
        .flex_none()
        .min_h(px(20.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.0))
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(text))
        .child(boxed)
        .child(div().whitespace_nowrap().child(label))
}

/// A `CheckBox` disabled (`IsEnabled = false`): the same box, the label dimmed (measured on the reference: 132 grey);
/// checked, Fluent's disabled accent fill. It takes no click.
pub fn check_box_disabled(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> gpui::Stateful<gpui::Div> {
    check_box_row(id, label.into(), checked, (CHECKED_DISABLED, CHECK_GLYPH_DISABLED), CHECK_TEXT_DISABLED)
}

/// A disabled check box's label, and its box when checked (Fluent's disabled accent fill and glyph over the dialog).
const CHECK_TEXT_DISABLED: Rgba8 = Rgba8::rgb(0x848484);
const CHECKED_DISABLED: Rgba8 = Rgba8::rgb(0x525252);
const CHECK_GLYPH_DISABLED: Rgba8 = Rgba8::rgb(0x9E9E9E);

/// A document colour as a theme colour, for drawing it in the UI.
pub(crate) fn color8(c: Color) -> Rgba8 {
    Rgba8 { r: c.r, g: c.g, b: c.b, a: c.a }
}

/// The editor theme's palette (`PhotoEditorTheme`), derived from the app theme.
pub(crate) fn editor_palette(cx: &App) -> sharex_theme::Palette {
    sharex_theme::photo_editor::palette(&Theme::get(cx).palette)
}

/// The marker color of the rulers, the active tab's top edge and focused fields (`PhotoEditorTheme.AccentBorderBrush`).
pub(crate) fn accent_border(cx: &App) -> Rgba8 {
    editor_palette(cx).accent_border
}

/// The width of `text` in the editor's 12px font.
pub(crate) fn text_width(text: &str, family: &'static str, window: &gpui::Window) -> f32 {
    sharex_ui::fonts::line_width(window.text_system(), text, &sharex_ui::fonts::font(family), sharex_theme::photo_editor::metrics::FONT_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_track_maps_the_room_left_by_the_thumb() {
        // A 112 wide track: the thumb's centre runs from 6 to 106.
        assert_eq!(slider_value_at(6.0, 0.0, 112.0, 1.0, 101.0), 1.0);
        assert_eq!(slider_value_at(106.0, 0.0, 112.0, 1.0, 101.0), 101.0);
        assert_eq!(slider_value_at(56.0, 0.0, 112.0, 1.0, 101.0), 51.0);
        assert_eq!(slider_value_at(-50.0, 0.0, 112.0, 1.0, 101.0), 1.0);
    }

    #[test]
    fn keys_move_by_small_and_large_changes() {
        assert_eq!(slider_key_value("right", 90.0, 1.0, 100.0), Some(91.0));
        assert_eq!(slider_key_value("pageup", 95.0, 1.0, 100.0), Some(100.0));
        assert_eq!(slider_key_value("home", 50.0, 1.0, 100.0), Some(1.0));
        assert_eq!(slider_key_value("a", 50.0, 1.0, 100.0), None);
    }

    #[test]
    fn a_combo_text_starts_where_avalonia_rounds_it_from_the_outer_edge() {
        // The 1px border (rounded on its own) plus the padding, in device pixels, as GPUI lays them out (padding
        // rounded half toward zero): 6, 8 and 9 at 100%, 125% and 150%, as the reference's combos measure.
        let device = |scale: f32| (sharex_ui::border::width_at(1.0, scale) * scale).round() + ((text_inset_at(6.0, scale) * scale).abs() - 0.5).ceil();
        assert_eq!(device(1.0), 6.0);
        assert_eq!(device(1.25), 8.0);
        assert_eq!(device(1.5), 9.0);
        assert_eq!(text_inset_at(6.0, 1.0), 5.0);
    }
}
