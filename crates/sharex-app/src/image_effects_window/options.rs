//! The selected effect's options (`ImageEffectOptionsPanel`): one row per browsable property, its editor picked by the
//! property's kind (`CreateEditor`), and the gradient editor (`GradientOptionsPanel`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use super::{ComboId, ImageEffectsWindow};
use crate::image_resizer_window::row_label;
use crate::tool_style::flyout;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_core::image_effects::{self as fx, Font, Gradient, GradientMode, GradientStop, Margins, PresetEffect, PropDef, PropKind};
use sharex_l10n::{image_effects as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// The color buttons' picker: `ColorView IsAlphaVisible="True"` in a `Button.Flyout`
/// (`ImageEffectOptionsPanel.axaml.cs:310`, `GradientOptionsPanel.axaml.cs:85`). `ColorView` has no eyedropper.
const COLOR_PICKER: ColorPickerKind = ColorPickerKind::FlyoutView;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, form::combo_list_weighted, hsla};

/// The `NumericUpDown` range of every number editor.
const NUMBER_LIMIT: f64 = 1_000_000.0;

/// The editor of one property: its text boxes, if it has any.
pub(super) struct Editor {
    pub prop: &'static PropDef,
    pub inputs: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
}

/// An open colour picker: a property's, or a gradient stop's.
pub(super) struct OpenPicker {
    pub row: usize,
    pub stop: Option<usize>,
    pub picker: Entity<ColorPicker>,
    _subscription: Subscription,
}

/// The open gradient editor of a property: one location box per stop, in location order.
pub(super) struct GradientEdit {
    pub row: usize,
    pub locations: Vec<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
}

/// A float as `FormatString="0.###"` shows it.
pub(super) fn format_float(v: f32) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// A typed whole number, clamped to the editors' range; text that isn't a number gives `None`.
pub(super) fn parse_int(text: &str) -> Option<i32> {
    let v = sharex_ui::numeric::typed_number(text)?;
    Some(v.round().clamp(-NUMBER_LIMIT, NUMBER_LIMIT) as i32)
}

/// A typed decimal number, clamped to the editors' range.
pub(super) fn parse_float(text: &str) -> Option<f32> {
    let v = sharex_ui::numeric::typed_number(text)?;
    Some(v.clamp(-NUMBER_LIMIT, NUMBER_LIMIT) as f32)
}

/// The texts of a property's boxes, from the effect's value.
fn texts(effect: &PresetEffect, prop: &PropDef) -> Vec<String> {
    match prop.kind {
        PropKind::Int { .. } | PropKind::Byte { .. } => vec![effect.int(prop.name).to_string()],
        PropKind::Float { .. } => vec![format_float(effect.float(prop.name))],
        PropKind::Point | PropKind::Size => {
            let (a, b) = effect.pair(prop.name);
            vec![a.to_string(), b.to_string()]
        }
        PropKind::Margins => {
            let m = effect.margins(prop.name);
            vec![m.left.to_string(), m.top.to_string(), m.right.to_string(), m.bottom.to_string()]
        }
        PropKind::Font => vec![effect.font(prop.name).format()],
        PropKind::Text | PropKind::File | PropKind::Folder => vec![effect.text(prop.name)],
        _ => Vec::new(),
    }
}

/// The editors of `effect`'s properties (`BuildEditors`), text boxes filled from its values.
pub(super) fn build(effect: Option<&PresetEffect>, window: &mut Window, cx: &mut Context<ImageEffectsWindow>) -> Vec<Editor> {
    let Some(def) = effect.and_then(PresetEffect::def) else { return Vec::new() };
    let effect = effect.expect("checked above");
    def.props
        .iter()
        .enumerate()
        .map(|(row, prop)| {
            // Numbers, points, sizes and margins are `NumericUpDown`s in C#, text, files and folders `TextBox`es.
            let numeric = matches!(
                prop.kind,
                PropKind::Int { .. } | PropKind::Byte { .. } | PropKind::Float { .. } | PropKind::Point | PropKind::Size | PropKind::Margins
            );
            let inputs: Vec<Entity<InputState>> = texts(effect, prop)
                .into_iter()
                .map(|t| {
                    let state = cx.new(|cx| InputState::new(window, cx).default_value(t));
                    if numeric {
                        sharex_ui::text_undo::number_box(&state, cx);
                    }
                    state
                })
                .collect();
            let subscriptions = inputs
                .iter()
                .map(|state| {
                    cx.subscribe_in(state, window, move |this: &mut ImageEffectsWindow, _, e: &InputEvent, window, cx| match e {
                        InputEvent::Change if !this.syncing => this.input_changed(row, window, cx),
                        // The box shows the value in use again, as `NumericUpDown` does when it commits.
                        InputEvent::PressEnter { .. } | InputEvent::Blur => this.show_values(row, window, cx),
                        _ => {}
                    })
                })
                .collect();
            Editor { prop, inputs, _subscriptions: subscriptions }
        })
        .collect()
}

impl ImageEffectsWindow {
    /// A property's text box changed: the typed value applied (`SetFromText`, `ApplyConvertedNumber`); a value that
    /// can't be read leaves the property and shows why under the options (`ValidationText`).
    pub(super) fn input_changed(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.get(row) else { return };
        let prop = editor.prop;
        let values: Vec<String> = editor.inputs.iter().map(|s| s.read(cx).value().to_string()).collect();
        let invalid = |text: &str| tr(s::ImageEffectsWindow_Invalid_number).replace("{0}", text);
        let Some(effect) = self.model.effect_mut() else { return };
        let result: Result<(), String> = match prop.kind {
            PropKind::Int { .. } | PropKind::Byte { .. } => parse_int(&values[0]).map(|v| effect.set_int(prop.name, v)).ok_or_else(|| invalid(&values[0])),
            PropKind::Float { .. } => parse_float(&values[0]).map(|v| effect.set_float(prop.name, v)).ok_or_else(|| invalid(&values[0])),
            PropKind::Point | PropKind::Size => {
                let (a, b) = effect.pair(prop.name);
                let pair = (parse_int(&values[0]).unwrap_or(a), parse_int(&values[1]).unwrap_or(b));
                effect.set_pair(prop.name, pair);
                Ok(())
            }
            PropKind::Margins => {
                let m = effect.margins(prop.name);
                let v = |i: usize, d: i32| parse_int(&values[i]).unwrap_or(d);
                effect.set_margins(prop.name, Margins { left: v(0, m.left), top: v(1, m.top), right: v(2, m.right), bottom: v(3, m.bottom) });
                Ok(())
            }
            PropKind::Font => match Font::parse(&values[0]) {
                Some(font) => {
                    effect.set_font(prop.name, &font);
                    Ok(())
                }
                None => Err(invalid(&values[0])),
            },
            PropKind::Text | PropKind::File | PropKind::Folder => {
                effect.set_text(prop.name, &values[0]);
                Ok(())
            }
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.validation.clear();
                self.options_changed(window, cx);
            }
            Err(message) => {
                self.validation = message;
                cx.notify();
            }
        }
    }

    /// A property's boxes show its value in use (clamped by its setter, or the last valid value).
    pub(super) fn show_values(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.get(row) else { return };
        if matches!(editor.prop.kind, PropKind::Text | PropKind::File | PropKind::Folder) {
            return;
        }
        let Some(effect) = self.model.effect() else { return };
        let texts = texts(effect, editor.prop);
        for (state, text) in editor.inputs.clone().iter().zip(texts) {
            self.set_input(state, text, window, cx);
        }
    }

    /// A number box's spinner button: one step (1, or 0.1 for a decimal), shown in the box.
    fn step(&mut self, row: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return };
        let Some(effect) = self.model.effect_mut() else { return };
        match prop.kind {
            PropKind::Float { .. } => {
                let v = effect.float(prop.name) + if up { 0.1 } else { -0.1 };
                effect.set_float(prop.name, (v * 1000.0).round() / 1000.0);
            }
            _ => {
                let v = effect.int(prop.name).saturating_add(if up { 1 } else { -1 });
                effect.set_int(prop.name, v.clamp(-NUMBER_LIMIT as i32, NUMBER_LIMIT as i32));
            }
        }
        self.validation.clear();
        self.show_values(row, window, cx);
        self.options_changed(window, cx);
    }

    /// Up, Down and the wheel in box `index` of a point, size or margin (`Increment = 1`).
    fn step_part(&mut self, row: usize, index: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return };
        let Some(effect) = self.model.effect_mut() else { return };
        let step = |v: &mut i32| *v = v.saturating_add(if up { 1 } else { -1 }).clamp(-NUMBER_LIMIT as i32, NUMBER_LIMIT as i32);
        if prop.kind == PropKind::Margins {
            let mut m = effect.margins(prop.name);
            step([&mut m.left, &mut m.top, &mut m.right, &mut m.bottom][index.min(3)]);
            effect.set_margins(prop.name, m);
        } else {
            let mut pair = effect.pair(prop.name);
            step(if index == 0 { &mut pair.0 } else { &mut pair.1 });
            effect.set_pair(prop.name, pair);
        }
        self.validation.clear();
        self.show_values(row, window, cx);
        self.options_changed(window, cx);
    }

    fn toggle_combo(&mut self, combo: ComboId, e: &ClickEvent, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(&combo.id(), e) {
            return;
        }
        if combo != ComboId::GradientMode {
            self.picker = None;
            self.gradient = None;
        }
        self.open_combo = if self.open_combo == Some(combo) { None } else { Some(combo) };
        cx.notify();
    }

    /// A combo box: its button and, while open, its list. `selected` is shown in it; with none selected it is empty and
    /// its list highlights none.
    pub(super) fn combo_box(&self, combo: ComboId, items: Vec<SharedString>, selected: Option<usize>, name: &str, width: f32, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let id = combo.id();
        let text = selected.and_then(|i| items.get(i).cloned());
        // The reference's preset and option combos draw their items in a `TextBlock` with `FontWeight="Normal"`; the
        // gradient's Direction combo gets plain strings, which the base `TextBlock` style makes SemiBold.
        let weight = sharex_ui::form::combo_item_weight((combo != ComboId::GradientMode).then_some(FontWeight::NORMAL));
        let button = sharex_ui::a11y::name(fields::combo(id.clone(), text, "", true, p), name.to_string())
            .w_full()
            .font_weight(weight)
            .on_click(cx.listener(move |this, e, _, cx| this.toggle_combo(combo, e, cx)));
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| this.combo_selected(combo, index, window, cx)));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.open_combo = Some(combo);
            } else if this.open_combo == Some(combo) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let keys = ComboKeys::new(self.open_combo == Some(combo), items.clone(), selected, set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (button, list_keys) = combo::attach(id.clone(), button, keys, p, window, cx);
        let mut el = div().relative().flex_1().min_w_0().child(button);
        if self.open_combo == Some(combo) {
            let list = combo_list_weighted(SharedString::from(format!("{id}-list")), items, selected.unwrap_or(usize::MAX), width, list_keys, weight, p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 4);
        }
        el
    }

    fn combo_selected(&mut self, combo: ComboId, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_combo = None;
        match combo {
            ComboId::Preset => self.select_preset(index, window, cx),
            ComboId::Enum(row) => {
                let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return };
                if let PropKind::Enum { values, .. } = prop.kind
                    && let Some(v) = values.get(index)
                {
                    self.with_effect(|e| e.set_enum_value(prop.name, v.value), window, cx);
                }
            }
            ComboId::GradientMode => {
                if let Some(mode) = GradientMode::ALL.get(index).copied() {
                    self.edit_gradient(|g| g.mode = mode, window, cx);
                }
            }
        }
        cx.notify();
    }

    // Colours.

    fn picked_color(&self, row: usize, stop: Option<usize>) -> Rgba8 {
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return Rgba8::BLACK };
        let Some(effect) = self.model.effect() else { return Rgba8::BLACK };
        match stop {
            None => effect.color(prop.name),
            Some(i) => sorted_stops(&effect.gradient(prop.name)).get(i).map(|s| s.color).unwrap_or(Rgba8::WHITE),
        }
    }

    fn toggle_picker(&mut self, row: usize, stop: Option<usize>, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = picker_key(row, stop);
        if sharex_ui::dismiss::just_closed(&key, e) {
            return;
        }
        self.open_combo = None;
        if stop.is_none() {
            self.gradient = None;
        }
        if let Some(open) = self.picker.take()
            && open.row == row
            && open.stop == stop
        {
            cx.notify();
            return;
        }
        let picker = cx.new(|cx| ColorPicker::new(self.picked_color(row, stop), window, cx).kind(COLOR_PICKER, window, cx));
        let subscription = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &ColorPickerEvent, window, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                let Some(prop) = this.editors.get(row).map(|e| e.prop) else { return };
                match stop {
                    None => this.with_effect(|e| e.set_color(prop.name, c), window, cx),
                    Some(i) => this.edit_gradient(
                        |g| {
                            let mut stops = sorted_stops(g);
                            if let Some(s) = stops.get_mut(i) {
                                s.color = c;
                            }
                            g.stops = stops;
                        },
                        window,
                        cx,
                    ),
                }
            }
        });
        self.picker = Some(OpenPicker { row, stop, picker, _subscription: subscription });
        cx.notify();
    }

    /// The colour button (`CreateColorButton`): a 28 x 24 swatch with a grey border and the colour as `#RRGGBB`, or
    /// `#AARRGGBB` when it isn't opaque.
    fn color_button(&self, row: usize, name: &str, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let color = self.picked_color(row, None);
        let hex = sharex_ui::color_picker::format_hex(color);
        let key = picker_key(row, None);
        let button = sharex_ui::a11y::name(dialog::button_for(SharedString::from(key.clone()), sharex_ui::controls::ButtonContent::TextBlock, true, p), name.to_string())
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(swatch(color, 28.0, 24.0, true))
            .child(fields::button_text_block(hex, cx))
            .on_click(cx.listener(move |this, e, window, cx| this.toggle_picker(row, None, e, window, cx)));
        // A `Button` is left aligned and as wide as its content, not stretched across the column.
        let mut el = div().relative().flex().child(button);
        if let Some(open) = &self.picker
            && open.row == row
            && open.stop.is_none()
        {
            el = el.child(flyout(&key, 40.0, open.picker.clone(), p));
        }
        el
    }

    // Gradients.

    fn edit_gradient(&mut self, f: impl FnOnce(&mut Gradient), window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.gradient.as_ref().map(|g| g.row) else { return };
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return };
        let Some(effect) = self.model.effect_mut() else { return };
        let mut gradient = effect.gradient(prop.name);
        f(&mut gradient);
        effect.set_gradient(prop.name, &gradient);
        self.options_changed(window, cx);
    }

    /// The Edit gradient button opens the gradient editor; closing it sorts the stops (`gradient.Sort()`).
    fn toggle_gradient(&mut self, row: usize, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = format!("effects-gradient-{row}");
        if sharex_ui::dismiss::just_closed(&key, e) {
            return;
        }
        self.open_combo = None;
        self.picker = None;
        if self.gradient.as_ref().is_some_and(|g| g.row == row) {
            self.close_gradient(window, cx);
            return;
        }
        self.gradient = Some(GradientEdit { row, locations: Vec::new(), _subscriptions: Vec::new() });
        self.rebuild_gradient(window, cx);
        cx.notify();
    }

    pub(super) fn close_gradient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gradient.is_some() {
            // A location typed and not yet committed counts, as `NumericUpDown` commits when it loses the focus.
            self.commit_locations(cx);
            self.edit_gradient(Gradient::sort, window, cx);
        }
        self.gradient = None;
        cx.notify();
    }

    /// The typed locations of the stops whose box text changed, clamped to 0..100; true when one changed.
    fn commit_locations(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(edit) = &self.gradient else { return false };
        let Some(prop) = self.editors.get(edit.row).map(|e| e.prop) else { return false };
        let typed: Vec<Option<i32>> = edit.locations.iter().map(|s| parse_int(s.read(cx).value().trim().trim_end_matches('%'))).collect();
        let Some(effect) = self.model.effect_mut() else { return false };
        let mut gradient = effect.gradient(prop.name);
        let mut stops = sorted_stops(&gradient);
        let mut changed = false;
        for (stop, typed) in stops.iter_mut().zip(typed) {
            // Only a box whose text differs from the stop's own: leaving a box alone keeps a fractional location.
            if let Some(v) = typed
                && v != stop.location.round() as i32
            {
                stop.location = v.clamp(0, 100) as f32;
                changed = true;
            }
        }
        if changed {
            gradient.stops = stops;
            gradient.sort();
            effect.set_gradient(prop.name, &gradient);
        }
        changed
    }

    /// Up, Down and the wheel in the location box of stop `index`: a percent up or down, and the box follows its stop
    /// where that passes another one.
    fn step_location(&mut self, index: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_locations(cx);
        let Some(edit) = &self.gradient else { return };
        let locations = edit.locations.clone();
        let Some(prop) = self.editors.get(edit.row).map(|e| e.prop) else { return };
        let Some(effect) = self.model.effect_mut() else { return };
        let mut gradient = effect.gradient(prop.name);
        let mut stops = sorted_stops(&gradient);
        let Some(to) = step_stop(&mut stops, index, up) else { return };
        gradient.stops = stops;
        effect.set_gradient(prop.name, &gradient);
        for (state, stop) in locations.iter().zip(&gradient.stops) {
            state.set_text_if_changed((stop.location.round() as i32).to_string(), window, cx);
        }
        if to != index {
            // The stops moved: a stop's colour picker would now point at another stop.
            if self.picker.as_ref().is_some_and(|p| p.stop.is_some()) {
                self.picker = None;
            }
            if let Some(state) = locations.get(to) {
                state.update(cx, |s, cx| s.focus(window, cx));
            }
        }
        self.options_changed(window, cx);
    }

    /// `RebuildStops`: a location box per stop, in location order.
    fn rebuild_gradient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.gradient.as_ref().map(|g| g.row) else { return };
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return };
        let stops = self.model.effect().map(|e| sorted_stops(&e.gradient(prop.name))).unwrap_or_default();
        let locations: Vec<Entity<InputState>> = stops
            .iter()
            .map(|s| {
                let state = cx.new(|cx| InputState::new(window, cx).default_value(format!("{}", s.location.round() as i32)));
                sharex_ui::text_undo::number_box(&state, cx);
                state
            })
            .collect();
        let subscriptions = locations
            .iter()
            .map(|state| {
                cx.subscribe_in(state, window, move |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    // `NumericUpDown Minimum="0" Maximum="100"`, then `ReorderStops`. The boxes are rebuilt only when
                    // a location changed, so the box the focus moved to stays.
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        if this.commit_locations(cx) {
                            // The stops moved: a stop's colour picker would now point at another stop.
                            if this.picker.as_ref().is_some_and(|p| p.stop.is_some()) {
                                this.picker = None;
                            }
                            this.options_changed(window, cx);
                            this.rebuild_gradient(window, cx);
                        }
                    }
                    _ => {}
                })
            })
            .collect();
        self.gradient = Some(GradientEdit { row, locations, _subscriptions: subscriptions });
    }

    /// `OnAddStopClick`: a white stop 10 past the last one (at most 100), or at 0 for the first.
    fn add_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_gradient(
            |g| {
                let location = if g.stops.is_empty() { 0.0 } else { (g.stops.iter().map(|s| s.location).fold(f32::MIN, f32::max) + 10.0).min(100.0) };
                g.stops.push(GradientStop { color: Rgba8::WHITE, location });
            },
            window,
            cx,
        );
        self.picker = None;
        self.rebuild_gradient(window, cx);
    }

    fn remove_stop(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_gradient(
            |g| {
                let mut stops = sorted_stops(g);
                if index < stops.len() {
                    stops.remove(index);
                }
                g.stops = stops;
            },
            window,
            cx,
        );
        self.picker = None;
        self.rebuild_gradient(window, cx);
    }

    /// `GradientOptionsPanel` (MinWidth 380, padding 12 in the flyout presenter's background).
    fn gradient_panel(&self, row: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(edit) = &self.gradient else { return div().into_any_element() };
        let Some(prop) = self.editors.get(row).map(|e| e.prop) else { return div().into_any_element() };
        let gradient = self.model.effect().map(|e| e.gradient(prop.name)).unwrap_or_default();
        let stops_scroll = sharex_ui::focus::keyed_scroll("effects-gradient-stops", window, cx);
        let stops = sorted_stops(&gradient);
        let modes: Vec<SharedString> = GradientMode::ALL
            .iter()
            .map(|m| {
                let value = fx::EnumValue { name: m.name(), value: 0, label: m.name() };
                SharedString::from(fx::enum_label("LinearGradientMode", &value))
            })
            .collect();
        let selected = GradientMode::ALL.iter().position(|m| *m == gradient.mode).unwrap_or(0);
        let direction = tr(s::GradientOptionsPanel_Direction);
        let mut list = div().flex().flex_col().gap(px(8.0));
        for (index, stop) in stops.iter().enumerate() {
            let key = picker_key(row, Some(index));
            let mut color = div().relative().child(
                sharex_ui::a11y::name(dialog::button(SharedString::from(key.clone()), p), tr(s::GradientOptionsPanel_Color_stops))
                    .w(px(42.0))
                    .p(px(4.0))
                    .flex()
                    .justify_center()
                    .child(swatch(stop.color, 28.0, 28.0, false))
                    .on_click(cx.listener(move |this, e, window, cx| this.toggle_picker(row, Some(index), e, window, cx))),
            );
            if let Some(open) = &self.picker
                && open.row == row
                && open.stop == Some(index)
            {
                color = color.child(flyout(&key, 40.0, open.picker.clone(), p));
            }
            let location = edit.locations.get(index).cloned();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(color)
                    .child(div().flex_1().when_some(location, |d, state| {
                        let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_location(index, up, window, cx));
                        d.child(fields::text_box(p).flex().items_center().spin_keys(&state, Some(step(true)), Some(step(false))).child(div().flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&state), "%"), &state))).child(div().pr(px(8.0)).child("%")))
                    }))
                    .child(
                        sharex_ui::a11y::name(dialog::button(SharedString::from(format!("effects-stop-remove-{index}")), p), tr(s::GradientOptionsPanel_Remove))
                            .child(tr(s::GradientOptionsPanel_Remove))
                            .on_click(cx.listener(move |this, _, window, cx| this.remove_stop(index, window, cx))),
                    ),
            );
        }
        div()
            .id(SharedString::from(format!("effects-gradient-{row}-popup")))
            .occlude()
            .min_w(px(380.0))
            .bg(hsla(p.control_background))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(5.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(row_label(direction, p))
                    .child(div().flex_1().flex().justify_end().child(div().w(px(200.0)).child(self.combo_box(ComboId::GradientMode, modes, Some(selected), direction, 200.0, p, window, cx)))),
            )
            .child(
                div().flex().items_center().child(div().flex_1().child(row_label(tr(s::GradientOptionsPanel_Color_stops), p))).child(
                    sharex_ui::a11y::name(dialog::button("effects-stop-add", p), tr(s::GradientOptionsPanel_Add_stop))
                        .child(tr(s::GradientOptionsPanel_Add_stop))
                        .on_click(cx.listener(|this, _, window, cx| this.add_stop(window, cx))),
                ),
            )
            .child(div().id("effects-gradient-stops").max_h(px(300.0)).overflow_y_scroll().track_scroll(&stops_scroll).child(list).vertical_scroll_bar(&stops_scroll, cx))
            .into_any_element()
    }

    // The panel.

    /// The editor of property `row` (`CreateEditor`).
    fn editor(&self, row: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let editor = &self.editors[row];
        let prop = editor.prop;
        let name = fx::prop_label(prop);
        let Some(effect) = self.model.effect() else { return div().into_any_element() };
        let text_box = |state: &Entity<InputState>, label: &str| fields::text_box(p).flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(state), label.to_string()), state));
        // `CreateIntegerInput`: a `NumericUpDown` without its spinner, the text centred. Fluent gives it a `MinWidth`
        // of 64, which `ArrangeCore` keeps in a narrower column: the box overflows it on both sides, centred on it, and
        // a box to its right covers the overflow (the C# Margin row's four boxes look joined; UIA: 64 x 40 each).
        let integer_box = |index: usize, label: &str| {
            let state = &editor.inputs[index];
            let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_part(row, index, up, window, cx));
            div().flex_1().min_w_0().flex().justify_center().child(
                fields::text_box(p)
                    .flex_none()
                    .w_full()
                    .min_w(px(64.0))
                    .spin_keys(state, Some(step(true)), Some(step(false)))
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(state).text_center(), label.to_string()), state)),
            )
        };
        match prop.kind {
            PropKind::Bool => {
                let on = effect.bool(prop.name);
                sharex_ui::form::switch(
                    SharedString::from(format!("effects-bool-{row}")),
                    name,
                    on,
                    true,
                    p,
                    cx.listener(move |this, _, window, cx| this.with_effect(|e| e.set_bool(prop.name, !on), window, cx)),
                )
                .into_any_element()
            }
            PropKind::Enum { resource, flags: true, values } => {
                // `CreateFlagsEditor`: a check box per single-bit value.
                let current = effect.enum_value(prop.name);
                let mut wrap = div().flex().flex_wrap().gap_y(px(4.0));
                for v in values.iter().filter(|v| v.value != 0 && v.value & (v.value - 1) == 0) {
                    let bit = v.value;
                    wrap = wrap.child(
                        div().mr(px(12.0)).child(sharex_ui::form::check_box(
                            SharedString::from(format!("effects-flag-{row}-{bit}")),
                            fx::enum_label(resource, v),
                            current & bit != 0,
                            true,
                            p,
                            {
                                let view = cx.entity().downgrade();
                                move |checked, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.with_effect(
                                            |e| {
                                                let now = e.enum_value(prop.name);
                                                e.set_enum_value(prop.name, if checked { now | bit } else { now & !bit });
                                            },
                                            window,
                                            cx,
                                        )
                                    });
                                }
                            },
                        )),
                    );
                }
                wrap.into_any_element()
            }
            PropKind::Enum { resource, values, .. } => {
                let items: Vec<SharedString> = values.iter().map(|v| SharedString::from(fx::enum_label(resource, v))).collect();
                let current = effect.enum_value(prop.name);
                let selected = values.iter().position(|v| v.value == current).unwrap_or(0);
                self.combo_box(ComboId::Enum(row), items, Some(selected), name, 220.0, p, window, cx).into_any_element()
            }
            PropKind::Int { .. } | PropKind::Byte { .. } | PropKind::Float { .. } => {
                // `NumericUpDown` with its spinner.
                // A button stops at its end of the range (`SetValidSpinDirection`, -1,000,000 to 1,000,000).
                let value = if matches!(prop.kind, PropKind::Float { .. }) { f64::from(effect.float(prop.name)) } else { f64::from(effect.int(prop.name)) };
                let (can_up, can_down) = (value < NUMBER_LIMIT, value > -NUMBER_LIMIT);
                let step = |up: bool| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step(row, up, window, cx));
                // `MinHeight="40"`: a definite height, which the spinner's buttons fill.
                fields::text_box(p)
                    .flex_1()
                    .h(px(40.0))
                    .pr(px(0.0))
                    .child(div().flex_1().min_w_0().mr(px(6.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&editor.inputs[0]), name), &editor.inputs[0])))
                    .spin_keys(&editor.inputs[0], can_up.then(|| step(true)), can_down.then(|| step(false)))
                    .child(
                        sharex_ui::text_menu::keeps_press(div().h_full().flex())
                            .child(sharex_ui::form::spin_button(SharedString::from(format!("effects-num-{row}-up")), true, can_up, p, step(true)))
                            .child(sharex_ui::form::spin_button(SharedString::from(format!("effects-num-{row}-down")), false, can_down, p, step(false))),
                    )
                    .into_any_element()
            }
            PropKind::Point | PropKind::Size => {
                // `CreatePairEditor`: X/Y or W/H labels before the two boxes.
                let (a, b) = if prop.kind == PropKind::Point {
                    (tr(s::ImageEffectOptionsPanel_X_short), tr(s::ImageEffectOptionsPanel_Y_short))
                } else {
                    (tr(s::ImageEffectOptionsPanel_Width_short), tr(s::ImageEffectOptionsPanel_Height_short))
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::NORMAL).child(a))
                    .child(integer_box(0, &format!("{name} {a}")))
                    .child(div().font_weight(FontWeight::NORMAL).child(b))
                    .child(integer_box(1, &format!("{name} {b}")))
                    .into_any_element()
            }
            PropKind::Margins => {
                // `CreatePaddingEditor`: Left, Top, Right and Bottom, each label over its box in a `StackPanel` with
                // `Spacing="3"`, in four `*` columns 6 apart. The label is a one-line `TextBlock`, its height rounded
                // up and the box's place rounded as Avalonia does.
                let scale = sharex_ui::border::scale();
                let line = sharex_ui::form::text_block_line_scaled(13.0);
                let gap = sharex_ui::layout_round::stack(&[line, 40.0], 3.0, scale).0[0];
                let labels = [
                    tr(s::ImageEffectOptionsPanel_Left_short),
                    tr(s::ImageEffectOptionsPanel_Top_short),
                    tr(s::ImageEffectOptionsPanel_Right_short),
                    tr(s::ImageEffectOptionsPanel_Bottom_short),
                ];
                let mut grid = div().flex().gap(px(6.0));
                for (index, label) in labels.into_iter().enumerate() {
                    grid = grid.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(gap))
                            .child(div().h(px(line)).flex().justify_center().font_weight(FontWeight::NORMAL).child(label))
                            .child(integer_box(index, &format!("{name} {label}"))),
                    );
                }
                grid.into_any_element()
            }
            PropKind::Color => self.color_button(row, name, p, cx).into_any_element(),
            PropKind::Gradient => {
                let key = format!("effects-gradient-{row}");
                let mut el = div().relative().child(
                    sharex_ui::a11y::name(dialog::button(SharedString::from(key.clone()), p), tr(s::ImageEffectOptionsPanel_Edit_gradient))
                        .child(tr(s::ImageEffectOptionsPanel_Edit_gradient))
                        .on_click(cx.listener(move |this, e, window, cx| this.toggle_gradient(row, e, window, cx))),
                );
                if self.gradient.as_ref().is_some_and(|g| g.row == row) {
                    el = el.child(flyout(&key, 40.0, self.gradient_panel(row, p, window, cx), p));
                }
                el.into_any_element()
            }
            PropKind::File | PropKind::Folder => {
                let folder = prop.kind == PropKind::Folder;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(text_box(&editor.inputs[0], name))
                    .child(
                        sharex_ui::a11y::name(dialog::button(SharedString::from(format!("effects-browse-{row}")), p), tr(s::ImageEffectOptionsPanel_Browse))
                            .flex_none()
                            .child(tr(s::ImageEffectOptionsPanel_Browse))
                            .on_click(cx.listener(move |this, _, window, cx| this.browse(row, folder, window, cx))),
                    )
                    .into_any_element()
            }
            PropKind::Font | PropKind::Text => text_box(&editor.inputs[0], name).into_any_element(),
        }
    }

    /// The Browse... button of a file or folder property: the picked path goes into its box. The picker's title is
    /// `ImageEffectOptionsPanel_Select_property` with the property's name.
    fn browse(&mut self, row: usize, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.editors.get(row).map(|e| fx::prop_label(e.prop)).unwrap_or_default();
        let title = tr(s::ImageEffectOptionsPanel_Select_property).replace("{0}", name);
        // The box it was pressed for: another effect may be selected while the picker is open.
        let Some(state) = self.editors.get(row).and_then(|e| e.inputs.first()).cloned() else { return };
        let options = if folder {
            sharex_ui::open_dialog::OpenOptions::folder()
        } else {
            sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types())
        };
        let receiver = sharex_ui::open_dialog::prompt_for_path(options.title(title), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.editors.get(row).and_then(|e| e.inputs.first()) == Some(&state) {
                        // `set_value` sends no change event: apply it as the C# `TextChanged` does.
                        state.set_text(path.to_string_lossy().into_owned(), window, cx);
                        this.input_changed(row, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// The middle panel: `{0} options` or `Effect options`, the rows, and the validation message.
    pub(super) fn options_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let effect = self.model.effect();
        let title = match effect.and_then(PresetEffect::def) {
            Some(def) => tr(s::ImageEffectOptionsPanel_Effect_options_format).replace("{0}", fx::effect_name(def)),
            None => tr(s::ImageEffectOptionsPanel_Effect_options).to_string(),
        };
        let mut rows = div().flex().flex_col().gap(px(8.0)).mt(px(4.0)).mb(px(4.0)).mr(px(12.0));
        match effect {
            None => rows = rows.child(div().font_weight(FontWeight::NORMAL).child(tr(s::ImageEffectOptionsPanel_Select_an_effect))),
            Some(_) if self.editors.is_empty() => {
                rows = rows.child(div().font_weight(FontWeight::NORMAL).child(tr(s::ImageEffectOptionsPanel_No_configurable_properties)))
            }
            Some(effect) => {
                let def = effect.def();
                // `ColumnDefinitions="140,*" ColumnSpacing="10"`: the editor starts where Avalonia's `Grid` rounds it
                // (13 device pixels after the label column at 125%).
                let gap = sharex_ui::layout_round::grid_columns(&[140.0, 0.0], 10.0, sharex_ui::border::scale()).0[0];
                for row in 0..self.editors.len() {
                    let prop = self.editors[row].prop;
                    let description = def.map(|d| fx::prop_description(d, prop)).unwrap_or("");
                    let mut label = div()
                        .id(SharedString::from(format!("effects-label-{row}")))
                        .w(px(140.0))
                        .flex_none()
                        .font_weight(FontWeight::NORMAL)
                        .child(sharex_ui::line_text::wrapping(fx::prop_label(prop)));
                    if !description.is_empty() {
                        let tip = SharedString::from(description);
                        label = label.tip(tip);
                    }
                    rows = rows.child(div().min_h(px(36.0)).flex().items_center().gap(px(gap)).child(label).child(div().flex_1().min_w_0().child(self.editor(row, p, window, cx))));
                }
            }
        }
        let scroll = sharex_ui::focus::keyed_scroll("effects-options", window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(title))
            .child(
                div().flex_1().min_h_0().child(
                    sharex_ui::focus::scroll_viewer(div(), &scroll)
                        .id("effects-options")
                        .size_full()
                        // `HorizontalScrollBarVisibility="Disabled"`: what reaches past the viewport's right edge (the
                        // Margin row's last box, at its 64px minimum) is cut there.
                        .overflow_x_hidden()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .child(rows)
                        .vertical_scroll_bar(&scroll, cx),
                ),
            )
            .when(!self.validation.is_empty(), |d| {
                d.child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(self.validation.clone())))
            })
    }
}

pub(super) fn picker_key(row: usize, stop: Option<usize>) -> String {
    match stop {
        None => format!("effects-color-{row}"),
        Some(i) => format!("effects-stop-{row}-{i}"),
    }
}

/// The stops in location order, equal locations keeping their order (`OrderBy(x => x.Location)`).
fn sorted_stops(g: &Gradient) -> Vec<GradientStop> {
    let mut stops = g.stops.clone();
    stops.sort_by(|a, b| a.location.total_cmp(&b.location));
    stops
}

/// Moves the stop at `index` of the sorted `stops` a percent up or down, keeping them sorted (`ReorderStops`); where it
/// is now, or `None` at that end of the range.
fn step_stop(stops: &mut Vec<GradientStop>, index: usize, up: bool) -> Option<usize> {
    let location = stops.get(index)?.location;
    let stepped = (location + if up { 1.0 } else { -1.0 }).clamp(0.0, 100.0);
    if stepped == location {
        return None;
    }
    let mut stop = stops.remove(index);
    stop.location = stepped;
    // Past the stops it is now beyond, and before one it only reached going up, as a stable sort leaves them.
    let to = stops.iter().enumerate().filter(|(i, other)| other.location < stepped || (other.location == stepped && *i < index)).count();
    stops.insert(to, stop);
    Some(to)
}

/// A colour swatch: a `Border` filled with the colour alone (a `SolidColorBrush`, no checkerboard), so a translucent
/// colour shows the button under it. `CreateColorButton`'s has a 1px #707070 border; the gradient editor's stops have
/// none.
fn swatch(color: Rgba8, w: f32, h: f32, bordered: bool) -> gpui::Div {
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(3.0))
        .when(bordered, |d| d.scaled_border(1.0).border_color(hsla(Rgba8::rgb(0x707070))))
        .bg(hsla(color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_picker_has_alpha_and_no_eyedropper() {
        // #1069: `ColorView` has no eyedropper, and this window ignores `PickFromScreen`.
        assert!(COLOR_PICKER.has_alpha() && !COLOR_PICKER.has_eyedropper() && COLOR_PICKER.in_button_flyout());
    }

    #[test]
    fn a_stepped_stop_stays_in_order() {
        let stop = |location: f32, red: u8| GradientStop { location, color: Rgba8::rgb(u32::from(red) << 16) };
        let mut stops = vec![stop(0.0, 1), stop(50.0, 2), stop(50.0, 3), stop(100.0, 4)];
        assert_eq!(step_stop(&mut stops, 0, false), None);
        assert_eq!(step_stop(&mut stops, 3, true), None);
        assert_eq!(step_stop(&mut stops, 1, true), Some(2), "past the stop it shared its place with");
        assert_eq!(stops.iter().map(|s| (s.location, s.color.r)).collect::<Vec<_>>(), [(0.0, 1), (50.0, 3), (51.0, 2), (100.0, 4)]);
        assert_eq!(step_stop(&mut stops, 2, false), Some(2));
        assert_eq!(stops.iter().map(|s| (s.location, s.color.r)).collect::<Vec<_>>(), [(0.0, 1), (50.0, 3), (50.0, 2), (100.0, 4)]);
    }

    #[test]
    fn floats_show_up_to_three_decimals() {
        assert_eq!(format_float(1.0), "1");
        assert_eq!(format_float(0.6), "0.6");
        assert_eq!(format_float(0.12345), "0.123");
        assert_eq!(format_float(-0.0001), "0");
    }

    #[test]
    fn typed_numbers_stay_in_the_editor_range() {
        assert_eq!(parse_int(" 12.6 "), Some(13));
        assert_eq!(parse_int("5000000"), Some(1_000_000));
        assert_eq!(parse_int("abc"), None);
        assert_eq!(parse_float("0.25"), Some(0.25));
        assert_eq!(parse_float("-9e9"), Some(-1_000_000.0));
        assert_eq!(parse_float("inf"), None);
    }

    #[test]
    fn every_property_kind_has_boxes_when_it_takes_text() {
        for def in fx::EFFECTS {
            let effect = PresetEffect::new(def);
            for prop in def.props {
                let n = texts(&effect, prop).len();
                let expected = match prop.kind {
                    PropKind::Int { .. } | PropKind::Byte { .. } | PropKind::Float { .. } | PropKind::Font | PropKind::Text | PropKind::File | PropKind::Folder => 1,
                    PropKind::Point | PropKind::Size => 2,
                    PropKind::Margins => 4,
                    _ => 0,
                };
                assert_eq!(n, expected, "{}.{}", def.type_name, prop.name);
            }
        }
    }
}
