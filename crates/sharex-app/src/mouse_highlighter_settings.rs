//! The Mouse highlighter's settings (`MouseHighlighterSettingsControl`), used by its window (`MouseHighlighterWindow`,
//! Tools > Mouse highlighter) and by Task settings' Mouse highlighter page (TS-13): the mode, the three buttons with
//! their colors and release crosshairs, the circle or the ripple settings, and Auto activate. Every change is stored
//! at once and reaches a running highlighter (`RefreshOptions`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_core::drawing::DColor;
use sharex_core::settings::{MouseHighlightMode, MouseHighlighterOptions};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::text_undo::SetText as _;

/// `ColorView IsAlphaEnabled="True" IsAlphaVisible="True"` in the `Button`'s `Flyout`
/// (`MouseHighlighterSettingsControl.cs:137`, `:152`); it has no screen color picker.
const COLOR_PICKER: ColorPickerKind = ColorPickerKind::FlyoutView;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::numeric::{Decimal, NumberBox};
use sharex_ui::{combo, fields, form, hsla, icon, Theme};
use std::collections::HashMap;
use std::rc::Rc;

/// Steps a number box up (`true`) or down.
type StepNumber = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// Reads the options being edited.
pub type GetOptions = Rc<dyn Fn(&App) -> MouseHighlighterOptions>;
/// Stores the edited options.
pub type SetOptions = Rc<dyn Fn(MouseHighlighterOptions, &mut App)>;

/// `Grid ColumnDefinitions="*,180" ColumnSpacing="12"`.
const EDITOR_WIDTH: f32 = 180.0;
/// ShareX's `NumericUpDown` and `ComboBox` styles' `MinHeight`, which no settings spacing changes.
const CONTROL_HEIGHT: f32 = 40.0;
/// ShareX's `ComboBox` style's horizontal `Padding`.
const COMBO_PADDING: f32 = 8.0;

/// The number rows: `NumberRow`'s label, range, increment and format, and the option it edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Number {
    Radius,
    FadeDelay,
    FadeDuration,
    RippleSize,
    RippleIntensity,
    RippleDuration,
}

impl Number {
    const ALL: [Number; 6] = [Number::Radius, Number::FadeDelay, Number::FadeDuration, Number::RippleSize, Number::RippleIntensity, Number::RippleDuration];

    /// (minimum, maximum, increment).
    fn range(self) -> (f64, f64, f64) {
        match self {
            Number::Radius => (5.0, 500.0, 1.0),
            Number::FadeDelay | Number::FadeDuration => (0.0, 10_000.0, 10.0),
            Number::RippleSize => (10.0, 300.0, 1.0),
            Number::RippleIntensity => (0.15, 1.35, 0.05),
            Number::RippleDuration => (60.0, 2000.0, 10.0),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Number::Radius => tr(t::MouseHighlighter_Radius),
            Number::FadeDelay => tr(t::MouseHighlighter_FadeDelay),
            Number::FadeDuration => tr(t::MouseHighlighter_FadeDuration),
            Number::RippleSize => tr(t::MouseHighlighter_RippleSize),
            Number::RippleIntensity => tr(t::MouseHighlighter_RippleIntensity),
            Number::RippleDuration => tr(t::MouseHighlighter_RippleDuration),
        }
    }

    fn get(self, o: &MouseHighlighterOptions) -> f64 {
        match self {
            Number::Radius => f64::from(o.radius),
            Number::FadeDelay => f64::from(o.fade_delay),
            Number::FadeDuration => f64::from(o.fade_duration),
            Number::RippleSize => f64::from(o.ripple_size),
            Number::RippleIntensity => o.ripple_intensity,
            Number::RippleDuration => f64::from(o.ripple_duration),
        }
    }

    fn set(self, o: &mut MouseHighlighterOptions, v: f64) {
        let (min, max, _) = self.range();
        let v = v.clamp(min, max);
        match self {
            // `options.Radius = (int)value`: a typed 20.7 is stored as 20 (and shown as 21, `FormatString="0"`).
            Number::Radius => o.radius = v.trunc() as i32,
            Number::FadeDelay => o.fade_delay = v.trunc() as i32,
            Number::FadeDuration => o.fade_duration = v.trunc() as i32,
            Number::RippleSize => o.ripple_size = v.trunc() as i32,
            Number::RippleIntensity => o.ripple_intensity = v,
            Number::RippleDuration => o.ripple_duration = v.trunc() as i32,
        }
    }

    /// `FormatString`: `0`, or `0.00` for the ripple intensity, rounding halves away from zero as .NET does (in doubles:
    /// a typed third digit that a double can't hold, such as 0.285, can round the other way).
    fn format(self, v: f64) -> String {
        if self == Number::RippleIntensity { format!("{:.2}", (v * 100.0).round() / 100.0) } else { format!("{}", v.round() as i64) }
    }

    /// The text a box shows for its value: `NumericUpDown` shows `Value.ToString(FormatString)`, or nothing without a
    /// value.
    fn shown(self, number: &NumberBox) -> String {
        number.value().map(|v| self.format(v)).unwrap_or_default()
    }
}

/// The color buttons, the first three in [`RowStates::color_buttons`]'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorTarget {
    Primary,
    Secondary,
    Middle,
    Always,
}

impl ColorTarget {
    fn get(self, o: &MouseHighlighterOptions) -> Rgba8 {
        let c = match self {
            ColorTarget::Primary => o.primary_color,
            ColorTarget::Secondary => o.secondary_color,
            ColorTarget::Middle => o.middle_color,
            ColorTarget::Always => o.always_color,
        }
        .0;
        Rgba8 { r: c.r, g: c.g, b: c.b, a: c.a }
    }

    fn set(self, o: &mut MouseHighlighterOptions, c: Rgba8) {
        let c = DColor(sharex_annotate::Rgba8 { r: c.r, g: c.g, b: c.b, a: c.a });
        match self {
            ColorTarget::Primary => o.primary_color = c,
            ColorTarget::Secondary => o.secondary_color = c,
            ColorTarget::Middle => o.middle_color = c,
            ColorTarget::Always => o.always_color = c,
        }
    }

    /// The text of its row, which names its button for screen readers.
    fn label(self) -> &'static str {
        tr(match self {
            ColorTarget::Primary => t::MouseHighlighter_PrimaryColor,
            ColorTarget::Secondary => t::MouseHighlighter_SecondaryColor,
            ColorTarget::Middle => t::MouseHighlighter_MiddleColor,
            ColorTarget::Always => t::MouseHighlighter_AlwaysColor,
        })
    }

    fn key(self) -> &'static str {
        match self {
            ColorTarget::Primary => "mh-primary-color",
            ColorTarget::Secondary => "mh-secondary-color",
            ColorTarget::Middle => "mh-middle-color",
            ColorTarget::Always => "mh-always-color",
        }
    }
}

struct OpenPicker {
    target: ColorTarget,
    picker: Entity<ColorPicker>,
    _subscription: Subscription,
}

pub struct MouseHighlighterSettings {
    get: GetOptions,
    set: SetOptions,
    enabled: Rc<dyn Fn(&App) -> bool>,
    /// Whether a running highlighter uses these options (`ReferenceEquals(_service.Options, options)`).
    refresh_running: bool,
    /// Each number box's text input and its `NumericUpDown` value ([`NumberBox`]).
    numbers: HashMap<Number, (Entity<InputState>, NumberBox)>,
    mode_open: bool,
    picker: Option<OpenPicker>,
    _subscriptions: Vec<Subscription>,
}

impl MouseHighlighterSettings {
    pub fn new(get: GetOptions, set: SetOptions, enabled: Rc<dyn Fn(&App) -> bool>, refresh_running: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `options.Validate()` when the control is made.
        let mut options = get(cx);
        clamp(&mut options);
        let mut numbers = HashMap::new();
        let mut subscriptions = Vec::new();
        for n in Number::ALL {
            let (min, max, _) = n.range();
            let number = NumberBox::new(n.get(&options), min, max);
            let state = cx.new(|cx| InputState::new(window, cx).default_value(n.shown(&number)));
            // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
            sharex_ui::text_undo::number_box(&state, cx);
            subscriptions.push(cx.subscribe_in(&state, window, move |this: &mut Self, state, e: &InputEvent, _, cx| match e {
                // `NumericUpDown` takes a typed number in its range as it is typed; other text stores nothing and stops
                // the spinner until the box is left or Enter is pressed.
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    let typed = this.numbers.get_mut(&n).and_then(|(_, b)| b.typed(&text));
                    if let Some(v) = typed {
                        this.change(|o| n.set(o, v), cx);
                        let stored = n.get(&(this.get)(cx));
                        if let Some((_, b)) = this.numbers.get_mut(&n) {
                            b.stored_here(stored);
                        }
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some((_, b)) = this.numbers.get_mut(&n) {
                        b.entered();
                    }
                    cx.notify();
                }
                InputEvent::Blur => cx.notify(),
                _ => {}
            }));
            numbers.insert(n, (state, number));
        }
        Self { get, set, enabled, refresh_running, numbers, mode_open: false, picker: None, _subscriptions: subscriptions }
    }

    /// `Changed`: validated, stored, and given to a running highlighter.
    fn change(&mut self, f: impl FnOnce(&mut MouseHighlighterOptions), cx: &mut Context<Self>) {
        let mut options = (self.get)(cx);
        f(&mut options);
        clamp(&mut options);
        (self.set)(options.clone(), cx);
        if self.refresh_running {
            crate::mouse_highlighter::refresh_options(&options, cx);
        }
        cx.notify();
    }

    /// A spinner button (or a screen reader's Increment or Decrement): the box steps by its increment, in decimal as
    /// `NumericUpDown` does, unless it is at that end of its range or its typed text was refused.
    fn step(&mut self, n: Number, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (_, _, step) = n.range();
        let Some((state, number)) = self.numbers.get_mut(&n) else { return };
        let Some((v, _)) = number.spin(up, Decimal::from_f64(step)) else { return };
        let (state, text) = (state.clone(), n.shown(number));
        self.change(|o| n.set(o, v), cx);
        let stored = n.get(&(self.get)(cx));
        if let Some((_, b)) = self.numbers.get_mut(&n) {
            b.stored_here(stored);
        }
        state.set_text(text, window, cx);
    }

    fn toggle_picker(&mut self, target: ColorTarget, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(target.key(), e) {
            return;
        }
        if self.picker.take().is_some_and(|p| p.target == target) {
            cx.notify();
            return;
        }
        let picker = cx.new(|cx| ColorPicker::new(target.get(&(self.get)(cx)), window, cx).kind(COLOR_PICKER, window, cx));
        let subscription = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &ColorPickerEvent, _, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                this.change(|o| target.set(o, c), cx);
            }
        });
        self.picker = Some(OpenPicker { target, picker, _subscription: subscription });
        cx.notify();
    }

    /// `ColorRow`'s button: the 28 x 20 swatch with a grey border, and its `ColorView` flyout.
    fn color_button(&self, target: ColorTarget, enabled: bool, p: &Palette, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let color = target.get(&(self.get)(cx));
        // `HorizontalAlignment="Left"`: as wide as its swatch, which has no checkerboard (`Brushes.Gray` border).
        let button = sharex_ui::a11y::name(sharex_ui::dialog::button_for(target.key(), sharex_ui::controls::ButtonContent::Text, enabled, p), target.label())
            .h(px(40.0))
            .flex()
            .items_center()
            .child(div().w(px(28.0)).h(px(20.0)).scaled_border(1.0).border_color(hsla(Rgba8::rgb(0x808080))).bg(hsla(color)))
            .when(enabled, |d| d.on_click(cx.listener(move |this, e, window, cx| this.toggle_picker(target, e, window, cx))));
        let mut el = div().relative().flex().child(button);
        if let Some(open) = self.picker.as_ref().filter(|o| o.target == target) {
            let view = cx.entity().downgrade();
            // `ColorView` in a `Popup` with light dismiss: a press outside it closes it and goes no further, its button's
            // too.
            el = el.child(sharex_ui::dismiss::window_layer(
                SharedString::from(format!("{}-dismiss", target.key())),
                sharex_ui::dismiss::Kind::Popup,
                2,
                viewport,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.picker = None;
                        cx.notify();
                    });
                },
            ));
            el = el.child(crate::tool_style::flyout(target.key(), 40.0, open.picker.clone(), p));
        }
        el.into_any_element()
    }

    /// `Row`: the label and the editor in its 180px column.
    fn row(label: &'static str, editor: impl IntoElement) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(label)))
            .child(div().w(px(EDITOR_WIDTH)).flex_none().child(editor))
    }

    /// `Check`: a check box with a wrapping label in normal weight.
    #[allow(clippy::too_many_arguments)]
    fn check(&self, id: &'static str, label: &'static str, value: bool, enabled: bool, f: fn(&mut MouseHighlighterOptions, bool), p: &Palette, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let view = cx.entity().downgrade();
        // `Content = new TextBlock { FontWeight = Normal, TextWrapping = Wrap }`: the global `TextBlock` style's font and
        // secondary color, checked or not and enabled or not: the style's setter outranks the foreground a disabled
        // `CheckBox` hands its content (measured on the C# page of a hotkey that takes the default tools settings: 216
        // dark, where a check box with a string label greys to 124). A plain `CheckBox` has no margin.
        let font = Theme::get(cx).font_family;
        let label_el = div().text_font(font).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(label));
        sharex_ui::a11y::name(
            form::check_box_with(id, label_el, value, enabled, p, move |on, _, cx| {
                let _ = view.update(cx, |this, cx| this.change(|o| f(o, on), cx));
            }),
            label,
        )
        .my(px(0.0))
    }

    /// `NumberRow`: a `NumericUpDown` (ShareX's style: 40 high, the value centred between the border and the spinner)
    /// filling the editor column, drawn as every settings number box is ([`form::number_box_spin`]). Disabled, it keeps
    /// its value in the text colour and shows the spinner's disabled look.
    fn number(&self, n: Number, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let (state, number) = &self.numbers[&n];
        let state = state.clone();
        sharex_ui::focus::skip_input(&state, !enabled, cx);
        let key = format!("mh-number-{n:?}");
        let (min, max, step) = n.range();
        let view = cx.entity().downgrade();
        let on_step: StepNumber = Rc::new(move |up, window, cx| {
            if enabled {
                let _ = view.update(cx, |this, cx| this.step(n, up, window, cx));
            }
        });
        let button = |up: bool| {
            let on_step = on_step.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| on_step(up, window, cx)
        };
        let spin = sharex_ui::a11y::RangeA11y::new(n.label(), number.value().unwrap_or_else(|| n.get(&(self.get)(cx))), min, max, step);
        let spin_dirs = (number.can_spin(true), number.can_spin(false));
        let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(form::frame_input(&state), n.label()).text_center().readonly(!enabled), &state);
        // A plain `NumericUpDown` takes ShareX's `MinHeight` 40 at every settings spacing, not `NumberBoxHeight`.
        let mut density = Theme::get(cx).density.clone();
        density.settings_number_box_height = CONTROL_HEIGHT;
        Self::row(
            n.label(),
            spin.apply(div().id(SharedString::from(format!("{key}-number"))), gpui::Role::SpinButton, on_step.clone())
                .child(form::number_box_spin(&key, enabled, spin_dirs, EDITOR_WIDTH, input, &state, button(true), button(false), p, &density)),
        )
    }

    fn mode_combo(&self, enabled: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let names: Vec<SharedString> = vec![tr(t::MouseHighlighter_Circle).into(), tr(t::MouseHighlighter_Ripple).into()];
        let selected = usize::from((self.get)(cx).mode == MouseHighlightMode::Ripple);
        let select = Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.mode_open = false;
            this.change(|o| o.mode = if index == 0 { MouseHighlightMode::Circle } else { MouseHighlightMode::Ripple }, cx);
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.mode_open = open;
            cx.notify();
        });
        let nav = combo::state("mh-mode", window, cx);
        let keys = combo::ComboKeys::new(self.mode_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        // ShareX's `ComboBox` style (`Padding="8,6"`, `MinHeight="40"`) in Fluent's template, stretched over the column.
        let text = names.get(selected).cloned().unwrap_or_default();
        let trigger = sharex_ui::a11y::name(form::fluent_combo_box_with("mh-mode", None, text, 0.0, enabled, self.mode_open, p), tr(t::MouseHighlighter_Mode))
            .w_full()
            .h(px(CONTROL_HEIGHT))
            .pl(px(COMBO_PADDING - form::combo_border()))
            .pr(px(COMBO_PADDING - form::combo_border()))
            .when(enabled, |d| {
                d.on_click(cx.listener(|this, e, _, cx| {
                    if sharex_ui::dismiss::just_closed("mh-mode", e) {
                        return;
                    }
                    this.mode_open = !this.mode_open;
                    cx.notify();
                }))
            });
        let mut el = div().relative().w_full().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if self.mode_open {
            let list = form::combo_list("mh-mode-list", names, selected, EDITOR_WIDTH, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }
}

/// Which of the control's rows take input and which show, for `options` in a card that is `card_enabled`
/// (`EnabledCard`: Task settings' default task settings, a hotkey's own tools settings, or the window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowStates {
    /// The primary, secondary and middle color buttons: each only while its button is highlighted.
    color_buttons: [bool; 3],
    /// The three release crosshairs check boxes, shown in Ripple mode only, each enabled while its button is
    /// highlighted.
    crosshairs: Option<[bool; 3]>,
    /// The Always highlight color, its help and the radius and fade boxes (Circle), or the ripple boxes and Follow
    /// cursor (Ripple).
    circle: bool,
}

fn row_states(o: &MouseHighlighterOptions, card_enabled: bool) -> RowStates {
    let on = [o.highlight_primary_clicks, o.highlight_secondary_clicks, o.highlight_middle_clicks].map(|v| card_enabled && v);
    let ripple = o.mode == MouseHighlightMode::Ripple;
    RowStates { color_buttons: on, crosshairs: ripple.then_some(on), circle: !ripple }
}

/// `MouseHighlighterOptions.Validate` on the settings model.
fn clamp(o: &mut MouseHighlighterOptions) {
    let mut tools = crate::mouse_highlighter::to_options(o);
    tools.validate();
    o.radius = tools.radius;
    o.fade_delay = tools.fade_delay;
    o.fade_duration = tools.fade_duration;
    o.ripple_size = tools.ripple_size;
    o.ripple_intensity = tools.ripple_intensity;
    o.ripple_duration = tools.ripple_duration;
}

impl Render for MouseHighlighterSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        // The boxes show the options as `Validate` leaves them, as when the control was made.
        let mut o = (self.get)(cx);
        clamp(&mut o);
        let enabled = (self.enabled)(cx);
        // A box shows a value changed elsewhere unless it is being typed in, and its own value once it is left.
        let active = window.is_window_active();
        for n in Number::ALL {
            let Some((state, number)) = self.numbers.get_mut(&n) else { continue };
            let state = state.clone();
            let editing = active && gpui::Focusable::focus_handle(state.read(cx), cx).is_focused(window);
            if number.render(n.get(&o), editing).is_some() {
                let text = n.shown(number);
                state.set_text_if_changed(text, window, cx);
            }
        }
        let rows = row_states(&o, enabled);
        let viewport = window.viewport_size();
        let enabled_color_row = |this: &Self, id: &'static str, label: &'static str, on: bool, f: fn(&mut MouseHighlighterOptions, bool), target: ColorTarget, cx: &mut Context<Self>| {
            let button = rows.color_buttons[target as usize];
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(div().flex_1().min_w_0().flex().child(this.check(id, label, on, enabled, f, &p, cx)))
                .child(div().w(px(EDITOR_WIDTH)).flex_none().child(this.color_button(target, button, &p, viewport, cx)))
        };
        let mut panel = div().flex().flex_col().gap(px(12.0)).child(Self::row(tr(t::MouseHighlighter_Mode), self.mode_combo(enabled, &p, window, cx)));
        panel = panel.child(enabled_color_row(self, "mh-primary", tr(t::MouseHighlighter_PrimaryColor), o.highlight_primary_clicks, |o, v| o.highlight_primary_clicks = v, ColorTarget::Primary, cx));
        if let Some(crosshairs) = rows.crosshairs {
            panel = panel.child(self.check("mh-primary-crosshairs", tr(t::MouseHighlighter_PrimaryReleaseCrosshairs), o.show_primary_release_crosshairs, crosshairs[0], |o, v| o.show_primary_release_crosshairs = v, &p, cx));
        }
        panel = panel.child(enabled_color_row(self, "mh-secondary", tr(t::MouseHighlighter_SecondaryColor), o.highlight_secondary_clicks, |o, v| o.highlight_secondary_clicks = v, ColorTarget::Secondary, cx));
        if let Some(crosshairs) = rows.crosshairs {
            panel = panel.child(self.check("mh-secondary-crosshairs", tr(t::MouseHighlighter_ReleaseCrosshairs), o.show_secondary_release_crosshairs, crosshairs[1], |o, v| o.show_secondary_release_crosshairs = v, &p, cx));
        }
        panel = panel.child(enabled_color_row(self, "mh-middle", tr(t::MouseHighlighter_MiddleColor), o.highlight_middle_clicks, |o, v| o.highlight_middle_clicks = v, ColorTarget::Middle, cx));
        if let Some(crosshairs) = rows.crosshairs {
            panel = panel.child(self.check("mh-middle-crosshairs", tr(t::MouseHighlighter_MiddleReleaseCrosshairs), o.show_middle_release_crosshairs, crosshairs[2], |o, v| o.show_middle_release_crosshairs = v, &p, cx));
        }
        let mode_panel = if !rows.circle {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(self.number(Number::RippleSize, enabled, &p, cx))
                .child(self.number(Number::RippleIntensity, enabled, &p, cx))
                .child(self.number(Number::RippleDuration, enabled, &p, cx))
                .child(self.check("mh-follow", tr(t::MouseHighlighter_FollowCursor), o.follow_cursor_while_held, enabled, |o, v| o.follow_cursor_while_held = v, &p, cx))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(Self::row(tr(t::MouseHighlighter_AlwaysColor), self.color_button(ColorTarget::Always, enabled, &p, viewport, cx)))
                // `Foreground = Brushes.Gray`, wrapping, in a 13px `TextBlock` whose lines Avalonia rounds up to whole
                // pixels (18, not 17.3: the rows after it would sit a pixel high).
                .child(
                    sharex_ui::size_to_content::text_block(13.0, Theme::get(cx).line_height)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(Rgba8::rgb(0x808080)))
                        .child(sharex_ui::line_text::wrapping(tr(t::MouseHighlighter_AlwaysColorHelp))),
                )
                .child(self.number(Number::Radius, enabled, &p, cx))
                .child(self.number(Number::FadeDelay, enabled, &p, cx))
                .child(self.number(Number::FadeDuration, enabled, &p, cx))
        };
        panel.child(mode_panel).child(self.check("mh-auto-activate", tr(t::MouseHighlighter_AutoActivate), o.auto_activate, enabled, |o, v| o.auto_activate = v, &p, cx))
    }
}

/// The control's text that a settings search reads (`SettingsSearch` takes every `TextBlock` in the card, the circle
/// and the ripple settings both, hidden or not, and the mode box's items), in the control's order. The number boxes'
/// values aren't among them.
pub fn search_terms() -> Vec<SharedString> {
    [
        t::MouseHighlighter_Mode,
        t::MouseHighlighter_Circle,
        t::MouseHighlighter_Ripple,
        t::MouseHighlighter_PrimaryColor,
        t::MouseHighlighter_PrimaryReleaseCrosshairs,
        t::MouseHighlighter_SecondaryColor,
        t::MouseHighlighter_ReleaseCrosshairs,
        t::MouseHighlighter_MiddleColor,
        t::MouseHighlighter_MiddleReleaseCrosshairs,
        t::MouseHighlighter_AlwaysColor,
        t::MouseHighlighter_AlwaysColorHelp,
        t::MouseHighlighter_Radius,
        t::MouseHighlighter_FadeDelay,
        t::MouseHighlighter_FadeDuration,
        t::MouseHighlighter_RippleSize,
        t::MouseHighlighter_RippleIntensity,
        t::MouseHighlighter_RippleDuration,
        t::MouseHighlighter_FollowCursor,
        t::MouseHighlighter_AutoActivate,
    ]
    .into_iter()
    .map(|key| SharedString::from(tr(key)))
    .collect()
}

/// The settings of the default task settings, which the window and Tools edit (`ToolsSettingsReference` of the
/// defaults).
pub fn default_options_view(window: &mut Window, cx: &mut App) -> Entity<MouseHighlighterSettings> {
    let get: GetOptions = Rc::new(|cx| AppState::get(cx).config.default_task_settings.tools().mouse_highlighter_options);
    let set: SetOptions = Rc::new(|o, cx| {
        let tools = AppState::get_mut(cx).config.default_task_settings.tools_settings.get_or_insert_with(Default::default);
        tools.mouse_highlighter_options = o;
    });
    cx.new(|cx| MouseHighlighterSettings::new(get, set, Rc::new(|_| true), true, window, cx))
}

/// `RefreshState`: the toggle reads Start or Stop, or, while a recording holds the highlighter, whether the user's
/// highlighting stays on after it (Keep after recording) or not (Stop after recording).
fn toggle_label(recording: bool, manually_active: bool) -> sharex_l10n::Key {
    match (recording, manually_active) {
        (true, true) => t::MouseHighlighter_StopAfterRecording,
        (true, false) => t::MouseHighlighter_KeepAfterRecording,
        (false, true) => t::MouseHighlighter_Stop,
        (false, false) => t::MouseHighlighter_Start,
    }
}

/// `MouseHighlighterWindow`: the Start / Stop button, the recording tip and the settings, one window at a time.
pub struct MouseHighlighterWindow {
    settings: Entity<MouseHighlighterSettings>,
    scroll: gpui::ScrollHandle,
    focus: gpui::FocusHandle,
}

impl Render for MouseHighlighterWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let active = crate::mouse_highlighter::is_active(cx);
        let label = tr(toggle_label(crate::mouse_highlighter::is_recording_active(cx), active));
        let toggle = sharex_ui::a11y::name(sharex_ui::dialog::button("mh-toggle", &p), label).child(label).on_click(cx.listener(|_, _, _, cx| {
            let options = AppState::get(cx).config.default_task_settings.tools().mouse_highlighter_options;
            crate::mouse_highlighter::toggle(&options, cx);
            cx.notify();
        }));
        let tip = div()
            .p(px(12.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
            .bg(hsla(p.background_panel))
            .flex()
            .child(icon(i::INFO, 18.0, p.accent_icon))
            .child(div().ml(px(10.0)).flex_1().min_w_0().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(t::MouseHighlighter_RecordingHelp))));
        div()
            .id("mouse-highlighter-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().m(px(20.0)).flex().flex_col().gap(px(14.0)).child(div().flex().child(toggle)).child(tip).child(self.settings.clone()))
            .vertical_scroll_bar(&self.scroll, cx)
    }
}

#[derive(Default)]
struct WindowGlobal(Option<gpui::WindowHandle<MouseHighlighterWindow>>);

impl gpui::Global for WindowGlobal {}

/// `TaskHelpers.OpenMouseHighlighter`: the settings window, brought to the front when it is open.
pub fn show(cx: &mut App) {
    if let Some(handle) = cx.default_global::<WindowGlobal>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("mouse highlighter", cx) else { return };
    // Width 620, Height 690, MinWidth 520, MinHeight 460, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(620.0), px(690.0)), cx);
    let title = SharedString::from(format!("ShareX - {}", tr(t::MouseHighlighter_Title)));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(520.0), px(460.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.default_global::<WindowGlobal>().0 = window.window_handle().downcast::<MouseHighlighterWindow>();
        let settings = default_options_view(window, cx);
        // Saved when it closes, as `SettingManager.SaveApplicationConfigAsync` runs after each change.
        window.on_window_should_close(cx, |_, cx| {
            AppState::get_mut(cx).save();
            true
        });
        cx.new(|cx| MouseHighlighterWindow { settings, scroll: gpui::ScrollHandle::new(), focus: sharex_ui::focus::initial_focus(window, cx) })
    });
    opening.detached(opened, "mouse highlighter window", cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toggle_says_what_happens_after_a_recording_while_one_holds_the_highlighter() {
        assert_eq!(toggle_label(false, false), t::MouseHighlighter_Start);
        assert_eq!(toggle_label(false, true), t::MouseHighlighter_Stop);
        assert_eq!(toggle_label(true, false), t::MouseHighlighter_KeepAfterRecording);
        assert_eq!(toggle_label(true, true), t::MouseHighlighter_StopAfterRecording);
    }

    #[test]
    fn color_picker_has_alpha_and_no_eyedropper() {
        assert!(COLOR_PICKER.has_alpha() && !COLOR_PICKER.has_eyedropper() && COLOR_PICKER.in_button_flyout());
    }

    #[test]
    fn numbers_keep_their_ranges_and_formats() {
        let mut o = MouseHighlighterOptions::default();
        Number::Radius.set(&mut o, 2.0);
        Number::RippleIntensity.set(&mut o, 9.0);
        Number::FadeDelay.set(&mut o, 123.6);
        assert_eq!((o.radius, o.ripple_intensity, o.fade_delay), (5, 1.35, 123));
        assert_eq!(Number::RippleIntensity.format(0.7), "0.70");
        assert_eq!(Number::RippleDuration.format(500.0), "500");
    }

    #[test]
    fn color_buttons_and_crosshairs_follow_their_button_and_the_card() {
        let mut o = MouseHighlighterOptions { mode: MouseHighlightMode::Ripple, ..Default::default() };
        o.highlight_secondary_clicks = false;
        let rows = row_states(&o, true);
        assert_eq!(rows.color_buttons, [o.highlight_primary_clicks, false, o.highlight_middle_clicks]);
        assert_eq!(rows.crosshairs, Some(rows.color_buttons));
        assert!(!rows.circle);
        // A hotkey that takes the default tools settings: everything is greyed, nothing hidden.
        let off = row_states(&o, false);
        assert_eq!((off.color_buttons, off.crosshairs, off.circle), ([false; 3], Some([false; 3]), false));
        // Circle mode hides the crosshairs and shows the circle settings; the color buttons keep their rule.
        o.mode = MouseHighlightMode::Circle;
        let circle = row_states(&o, true);
        assert_eq!((circle.crosshairs, circle.circle, circle.color_buttons), (None, true, rows.color_buttons));
    }

    #[test]
    fn number_boxes_show_their_format_string_and_step_in_decimal() {
        let mut b = NumberBox::new(0.7, 0.15, 1.35);
        assert_eq!(Number::RippleIntensity.shown(&b), "0.70");
        let (v, _) = b.spin(true, Decimal::from_f64(0.05)).expect("0.70 steps up");
        assert_eq!((v, Number::RippleIntensity.shown(&b)), (0.75, "0.75".to_string()));
        // At the end of its range the button does nothing (`SetValidSpinDirection`).
        let mut top = NumberBox::new(500.0, 5.0, 500.0);
        assert!(!top.can_spin(true) && top.spin(true, Decimal::from_f64(1.0)).is_none());
        // A typed number outside the range is refused and stops the spinner, as `NumericUpDown` does.
        let mut radius = NumberBox::new(20.0, 5.0, 500.0);
        assert_eq!(radius.typed("4"), None);
        assert!(!radius.can_spin(true));
        assert_eq!(Number::Radius.shown(&radius), "20");
        assert_eq!(Number::RippleIntensity.format(0.125), "0.13");
    }

    #[test]
    fn the_search_reads_every_label_of_both_modes() {
        let terms = search_terms();
        for key in [t::MouseHighlighter_Radius, t::MouseHighlighter_RippleSize, t::MouseHighlighter_Circle, t::MouseHighlighter_AlwaysColorHelp] {
            assert!(terms.iter().any(|term| term.as_ref() == tr(key)), "{}", tr(key));
        }
    }

    #[test]
    fn color_buttons_edit_their_option() {
        let mut o = MouseHighlighterOptions::default();
        ColorTarget::Middle.set(&mut o, Rgba8 { r: 1, g: 2, b: 3, a: 4 });
        assert_eq!(ColorTarget::Middle.get(&o), Rgba8 { r: 1, g: 2, b: 3, a: 4 });
        assert_eq!(ColorTarget::Primary.get(&o).a, 166);
    }
}
