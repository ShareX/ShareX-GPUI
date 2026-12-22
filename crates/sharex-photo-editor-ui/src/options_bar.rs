//! The options bar (`PhotoEditorWindow.RefreshOptions` with `OptionsBuilder`): the active tool's preset button with the
//! other tools of its group, a divider, and the tool's options ([`ToolOption`]) left to right.

use sharex_ui::border::ScaledBorder;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, CursorStyle, ElementId, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::imaging::SelectionMode;
use sharex_photo_editor::tools::{OptionValue, ToolId, ToolOption};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::{hsla, icon};

use crate::controls;
use crate::window::{BarTip, PhotoEditorWindow};
use sharex_ui::text_undo::SetText as _;

/// A number box: its text, its format and its range, and the value it holds (`Value`), which only a change of
/// passes to the tool (`ValueChanged`).
struct NumberBox {
    state: Entity<InputState>,
    format: &'static str,
    min: f64,
    max: f64,
    increment: f64,
    value: Rc<Cell<f64>>,
    _subscription: Subscription,
}

/// A text box (`Text`): its state.
struct TextBox {
    state: Entity<InputState>,
    _subscription: Subscription,
}

/// A press on a number's label being dragged (`caption.PointerPressed`): where it started and the value then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scrub {
    id: &'static str,
    start_x: f32,
    start: f64,
    min: f64,
    max: f64,
    increment: f64,
}

/// The open popup of the bar.
enum Popup {
    /// The preset button's menu of the group's tools.
    Preset(Entity<sharex_ui::flyout::FlyoutMenu>),
    /// A combo's list.
    Combo(&'static str),
    /// A number's slider flyout.
    Slider(&'static str),
    /// A colour button's context menu ("No Color") at the pointer.
    ColorMenu(Entity<sharex_ui::flyout::FlyoutMenu>, gpui::Point<gpui::Pixels>),
}

/// The bar's controls that keep state between frames, for the tool they were made for.
#[derive(Default)]
pub(crate) struct OptionsBar {
    tool: Option<ToolId>,
    numbers: HashMap<&'static str, NumberBox>,
    texts: HashMap<&'static str, TextBox>,
    sliders: HashMap<&'static str, (controls::SliderState, gpui::FocusHandle)>,
    combo_widths: HashMap<&'static str, Rc<Cell<f32>>>,
    popup: Option<Popup>,
    scrub: Option<Scrub>,
    /// The colour button the right button went down on, whose release opens its menu.
    color_press: Option<&'static str>,
    /// The brush picker's flyout and tip pictures.
    pub(crate) brush: crate::brush_picker::BrushPickerState,
}

/// .NET's `decimal.ToString(format)` for the formats the tools use: `0` digits that always show, `#` digits that show
/// when they aren't trailing zeros; halves round away from zero.
pub(crate) fn format_number(value: f64, format: &str) -> String {
    let (required, optional) = match format.split_once('.') {
        Some((_, frac)) => (frac.chars().filter(|c| *c == '0').count(), frac.chars().filter(|c| *c == '#').count()),
        None => (0, 0),
    };
    let decimals = required + optional;
    let mut text = decimal_fixed(value, decimals);
    if optional > 0 {
        let keep = text.len() - optional;
        while text.len() > keep && text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" || text.starts_with("-0") && text.trim_start_matches(['-', '0', '.']).is_empty() {
        text = text.trim_start_matches('-').to_owned();
    }
    text
}

/// `(decimal)value` (15 significant digits) rounded to `decimals` places half away from zero, as `decimal.ToString`
/// does, in fixed notation.
fn decimal_fixed(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    // The 15 significant digits as an integer `n`, worth n x 10^(exponent - 14).
    let sci = format!("{:.14e}", value.abs());
    let (mantissa, exponent) = sci.split_once('e').unwrap_or(("0", "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let n: u128 = mantissa.replace('.', "").parse().unwrap_or(0);
    let p = exponent - 14 + decimals as i32;
    let q: u128 = if p >= 0 {
        n.saturating_mul(10u128.saturating_pow(p as u32))
    } else if -p > 38 {
        0
    } else {
        let div = 10u128.pow((-p) as u32);
        let (q, r) = (n / div, n % div);
        if r * 2 >= div { q + 1 } else { q }
    };
    let scale = 10u128.pow(decimals as u32);
    let (int, frac) = (q / scale, q % scale);
    let sign = if value < 0.0 && q != 0 { "-" } else { "" };
    if decimals == 0 { format!("{sign}{int}") } else { format!("{sign}{int}.{frac:0decimals$}") }
}


/// The value a drag of `dx` pixels on a number's label gives (`PointerMoved`): a step per 2 pixels, 1 for ranges over
/// 200 or else the box's increment, ten times that with Shift.
pub(crate) fn scrub_value(start: f64, dx: f64, min: f64, max: f64, increment: f64, shift: bool) -> f64 {
    let mut step = if max - min > 200.0 { 1.0 } else { increment };
    if shift {
        step *= 10.0;
    }
    (start + (dx / 2.0).round_ties_even() * step).clamp(min, max)
}

/// A slider's value as the box takes it (`Math.Round(NewValue / increment) * increment`).
pub(crate) fn slider_step(value: f64, increment: f64) -> f64 {
    (value / increment).round_ties_even() * increment
}

impl PhotoEditorWindow {
    /// The bar's controls are made again for another tool (`RefreshOptions` builds them anew).
    pub(crate) fn options_for(&mut self, tool: ToolId) {
        if self.options.tool != Some(tool) {
            // The tip pictures stay: they are the GPU's, and a picture made again would be a new one there. An open
            // brush flyout closes first, so the window can take the keyboard back from it.
            self.close_brush_picker();
            let pictures = self.options.brush.take_pictures();
            self.options = OptionsBar { tool: Some(tool), ..Default::default() };
            self.options.brush.put_pictures(pictures);
        }
    }

    /// Closes the bar's open popup and ends a label's drag.
    pub(crate) fn close_options_popup(&mut self) {
        self.options.popup = None;
        self.options.scrub = None;
        self.close_brush_picker();
    }

    /// Whether one of the bar's popups is open (a menu, a list, a flyout).
    pub(crate) fn options_popup_open(&self) -> bool {
        self.options.popup.is_some() || self.options.brush.open
    }

    /// Whether a number or text box of the bar has the keyboard.
    pub(crate) fn options_box_focused(&self, window: &Window, cx: &App) -> bool {
        self.options.numbers.values().any(|b| b.state.read(cx).focus_handle(cx).is_focused(window))
            || self.options.texts.values().any(|b| b.state.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Whether a number or text box of the bar has the keyboard, or a combo's list is open (`IsTextInput`).
    pub(crate) fn options_typing(&self, window: &Window, cx: &App) -> bool {
        matches!(self.options.popup, Some(Popup::Combo(_))) || self.options_box_focused(window, cx)
    }

    /// The layer under the bar's open preset menu or slider flyout: a press outside closes it and goes no further
    /// (`Popup` light dismiss). A combo's list has its own.
    pub(crate) fn options_popup_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let view = cx.entity().downgrade();
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |v, cx| {
                v.close_options_popup();
                cx.notify();
            });
        };
        // A `ContextMenu` passes the press that closes it on; the flyouts are popups, which keep it.
        if let Some(Popup::ColorMenu(menu, at)) = &self.options.popup {
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, close))
                    .child(sharex_ui::dismiss::popup(gpui::anchored().position(*at).snap_to_window_with_margin(px(4.0)).child(menu.clone())).with_priority(4))
                    .into_any_element(),
            );
        }
        if !matches!(self.options.popup, Some(Popup::Preset(_) | Popup::Slider(_))) && !self.options.brush.open {
            return None;
        }
        // The brush flyout gives the window the keyboard back as it closes.
        let view = cx.entity().downgrade();
        let close = move |window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |v, cx| {
                v.close_brush_picker_in(window, cx);
                v.close_options_popup();
                cx.notify();
            });
        };
        Some(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, close).into_any_element())
    }

    /// `button.ContextMenu` of a colour that may be none: "No Color" sets it so (`setNone`).
    fn open_color_menu(&mut self, id: &'static str, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        let weak = cx.entity().downgrade();
        let close = weak.clone();
        let handle = window.window_handle();
        // A `ContextMenu` in the editor's menu look, 26 after its text (measured: 96 wide), 2 more than the main menus.
        let mut look = (*crate::menu_bar::menu_look(cx)).clone();
        look.gesture_margin = 26.0;
        let look = Rc::new(look);
        let menu = cx.new(move |_| {
            sharex_ui::flyout::FlyoutMenu::new(
                "pe-options-color-menu",
                move |_| {
                    let weak = weak.clone();
                    vec![sharex_ui::flyout::FlyoutEntry::item(tr(s::OptionsBuilder_NoColor), "", move |cx| {
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                let _ = weak.update(cx, |v, cx| {
                                    v.options.popup = None;
                                    v.set_tool_option(id, OptionValue::Color(None), window, cx);
                                    cx.notify();
                                });
                            });
                        });
                    })]
                },
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.options.popup = None;
                        cx.notify();
                    });
                },
            )
            .look(look)
            .priority(4)
        });
        self.options.popup = Some(Popup::ColorMenu(menu, at));
        cx.notify();
    }

    /// The bar: the preset button, a divider and the options, in a row that scrolls with its bar hidden.
    pub(crate) fn options_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (tool, name, group, options) = self.tool_options();
        self.options_for(tool);
        let preset = self.preset_button(tool, name, group, cx);
        let mut row: Vec<AnyElement> = vec![preset, controls::vsep().into_any_element()];
        let mut built: Vec<AnyElement> = Vec::new();
        for option in options {
            self.option_elements(option, window, cx, &mut built);
        }
        row.push(div().flex().items_center().gap(px(4.0)).children(built).into_any_element());
        let scrubbing = self.options.scrub.is_some();
        let options_scroll = sharex_ui::focus::keyed_scroll("pe-options", window, cx);
        div()
            .id("pe-options")
            .flex()
            .items_center()
            .gap(px(4.0))
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&options_scroll)
            // `VerticalScrollBarVisibility = Disabled`: the wheel doesn't scroll the bar sideways.
            .restrict_scroll_to_axis()
            .children(row)
            // `HorizontalScrollBarVisibility = Hidden`: no bar, Shift+wheel 50px a notch.
            .child(sharex_ui::scroll_bar::horizontal(&options_scroll).wheel_only())
            .when(scrubbing, |d| d.child(self.scrub_listener(cx)))
    }

    /// While a label is dragged, the window's moves change the value and its release ends the drag, wherever the
    /// pointer is (the label captures it).
    fn scrub_listener(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let (moved, released) = (view.clone(), view);
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Capture {
                        let _ = moved.update(cx, |v, cx| {
                            // A release heard before this listener was in place (a quick tap) ends the drag here.
                            if e.pressed_button != Some(MouseButton::Left) {
                                v.options.scrub = None;
                                cx.notify();
                                return;
                            }
                            v.scrub_to(f32::from(e.position.x), e.modifiers.shift, window, cx);
                        });
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = released.update(cx, |v, cx| {
                            v.options.scrub = None;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn scrub_to(&mut self, x: f32, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sc) = self.options.scrub else { return };
        let value = scrub_value(sc.start, (x - sc.start_x) as f64, sc.min, sc.max, sc.increment, shift);
        self.set_number(sc.id, value, window, cx);
    }

    /// `box.Value = value`: the box shows it, and a change is the tool's.
    pub(crate) fn set_number(&mut self, id: &'static str, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        let Some(b) = self.options.numbers.get(id) else { return };
        let (state, held) = (b.state.clone(), b.value.clone());
        let value = value.clamp(b.min, b.max);
        let text = format_number(value, b.format);
        if state.read(cx).value().trim() != text {
            state.set_text(text, window, cx);
        }
        // `ValueChanged` only when the value changes.
        if held.replace(value) != value {
            self.number_changed(id, value, window, cx);
        }
    }

    /// Up, Down or a wheel notch: the held value one increment on (`Spin`).
    fn spin_number(&mut self, id: &'static str, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.options.numbers.get(id) else { return };
        let next = b.value.get() + if up { b.increment } else { -b.increment };
        self.set_number(id, next, window, cx);
    }

    /// The preset button (`Button.icon`, padding 5,3): the tool's icon and a small chevron; with more tools in the
    /// group, a click opens a menu of them.
    fn preset_button(&mut self, tool: ToolId, name: &'static str, group: Vec<(ToolId, &'static str)>, cx: &mut Context<Self>) -> AnyElement {
        let open = match &self.options.popup {
            Some(Popup::Preset(menu)) => Some(menu.clone()),
            _ => None,
        };
        let several = group.len() > 1;
        sharex_ui::a11y::button(div().id("pe-options-preset"), name)
            .relative()
            .flex_none()
            .px(px(5.0))
            .py(px(3.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .gap(px(3.0))
            .hover(|s| s.bg(hsla(c::HOVER)))
            .bar_tip(name)
            .when(several, |d| {
                d.on_click(cx.listener(move |v, _, window, cx| {
                    if !v.tools.busy {
                        v.open_preset_menu(group.clone(), window, cx);
                    }
                }))
            })
            .child(icon(crate::toolbar::tool_icon(tool), 20.0, c::TEXT))
            .child(icon(icons::CHEVRON_DOWN, 10.0, c::TEXT))
            .when_some(open, |d, menu| {
                // `Flyout`'s default placement, `Bottom`: centred under the button. The reference's menu is a window of
                // its own that may go past the editor's left edge; drawn inside it here, it moves right to fit.
                d.child(
                    div()
                        .absolute()
                        .top_full()
                        .left_1_2()
                        .child(sharex_ui::dismiss::popup(gpui::anchored().anchor(gpui::Anchor::TopCenter).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(4)),
                )
            })
            .into_any_element()
    }

    fn open_preset_menu(&mut self, group: Vec<(ToolId, &'static str)>, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.options.popup, Some(Popup::Preset(_))) {
            self.options.popup = None;
            cx.notify();
            return;
        }
        let weak = cx.entity().downgrade();
        let close = weak.clone();
        let look = preset_menu_look(cx);
        let handle = window.window_handle();
        let menu = cx.new(move |_| {
            sharex_ui::flyout::FlyoutMenu::new(
                "pe-options-preset-menu",
                move |_| {
                    group
                        .iter()
                        .map(|&(tool, name)| {
                            let weak = weak.clone();
                            sharex_ui::flyout::FlyoutEntry::item(name, crate::toolbar::tool_icon(tool), move |cx| {
                                let weak = weak.clone();
                                cx.defer(move |cx| {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        let _ = weak.update(cx, |v, cx| {
                                            v.options.popup = None;
                                            v.select_tool(tool, window, cx);
                                            cx.notify();
                                        });
                                    });
                                });
                            })
                        })
                        .collect()
                },
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.options.popup = None;
                        cx.notify();
                    });
                },
            )
            .look(look)
            .priority(4)
            // `ShowAt` focuses the first item, which shows highlighted.
            .focused(0)
        });
        self.options.popup = Some(Popup::Preset(menu));
        cx.notify();
    }

    /// The elements of one option.
    fn option_elements(&mut self, option: ToolOption, window: &mut Window, cx: &mut Context<Self>, out: &mut Vec<AnyElement>) {
        match option {
            ToolOption::Label { text, tooltip: tip } => out.push(label(text, tip).into_any_element()),
            ToolOption::Separator => out.push(controls::vsep().into_any_element()),
            ToolOption::Number { id, label: caption, min, max, value, format, suffix, increment, width, tooltip: tip, enabled } => {
                if !caption.is_empty() {
                    out.push(self.scrub_label(id, caption, tip.clone(), min, max, increment, value, cx));
                }
                out.push(self.number_field(id, min, max, value, format, suffix, increment, width, tip, enabled, window, cx));
            }
            ToolOption::Combo { id, label: caption, items, selected, width, tooltip: tip } => {
                if let Some(caption) = caption {
                    out.push(label(caption, None).into_any_element());
                }
                out.push(self.option_combo(id, items, selected, width, tip, window, cx));
            }
            ToolOption::Check { id, text, value, tooltip: tip } => {
                let view = cx.entity().downgrade();
                let handle = window.window_handle();
                let check = controls::check_box(ElementId::Name(format!("pe-opt-{id}").into()), text, value, move |on, _, cx| {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = view.update(cx, |v, cx| v.set_tool_option(id, OptionValue::Bool(on), window, cx));
                        });
                    });
                })
                .ml(px(4.0))
                .when_some(tip, |d, t| d.bar_tip(t));
                out.push(check.into_any_element());
            }
            ToolOption::Button { id, text, tooltip: tip } => {
                let button = controls::button(ElementId::Name(format!("pe-opt-{id}").into()), text, None)
                    .mx(px(2.0))
                    .when_some(tip, |d, t| d.bar_tip(t))
                    .on_click(cx.listener(move |v, _, window, cx| v.set_tool_option(id, OptionValue::Click, window, cx)));
                out.push(button.into_any_element());
            }
            ToolOption::IconButton { id, icon: key, tooltip: tip, active } => {
                let button = controls::icon_button(ElementId::Name(format!("pe-opt-{id}").into()), tip.clone(), key, 16.0, (26.0, 24.0), active)
                    .bar_tip(tip)
                    .on_click(cx.listener(move |v, _, window, cx| v.set_tool_option(id, OptionValue::Click, window, cx)));
                out.push(button.into_any_element());
            }
            ToolOption::Text { id, label: caption, value, width } => {
                if let Some(caption) = caption {
                    out.push(label(caption, None).into_any_element());
                }
                out.push(self.text_field(id, value, width, window, cx));
            }
            ToolOption::ColorButton { id, tooltip: tip, value, allow_none, none } => {
                let swatch = div()
                    .size(px(20.0))
                    .rounded(px(2.0))
                    .scaled_border(1.0)
                    .border_color(hsla(Rgba8::rgb(0x9A9A9A)))
                    .when(!none, |d| d.bg(hsla(Rgba8 { r: value.r, g: value.g, b: value.b, a: value.a })))
                    .when(none, |d| d.bg(hsla(Rgba8::rgb(0xFFFFFF))).child(no_color_stripe()));
                let button = sharex_ui::a11y::button(div().id(ElementId::Name(format!("pe-opt-{id}").into())), tip.clone())
                    .flex_none()
                    .p(px(2.0))
                    .rounded(px(3.0))
                    .hover(|s| s.bg(hsla(c::HOVER)))
                    .bar_tip(tip.clone())
                    // `ColorPickerDialog.ShowAsync(get(), tooltip)`; the chosen colour is `set`.
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.pick_color(value, &tip, move |v, color, window, cx| v.set_tool_option(id, OptionValue::Color(Some(color)), window, cx), window, cx);
                    }))
                    .when(allow_none, |d| {
                        // `ContextRequested` comes with the right button's release, after its press on the swatch (a
                        // press another popup's dismissal took doesn't count).
                        d.on_mouse_down(MouseButton::Right, cx.listener(move |v, _: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.options.color_press = Some(id);
                        }))
                        .on_mouse_up(MouseButton::Right, cx.listener(move |v, e: &gpui::MouseUpEvent, window, cx| {
                            cx.stop_propagation();
                            if v.options.color_press.take() == Some(id) {
                                v.open_color_menu(id, e.position, window, cx);
                            }
                        }))
                        // A release elsewhere forgets this swatch's press only (another swatch's release is its own).
                        .on_mouse_up_out(MouseButton::Right, cx.listener(move |v, _: &gpui::MouseUpEvent, _, _| {
                            if v.options.color_press == Some(id) {
                                v.options.color_press = None;
                            }
                        }))
                    })
                    .child(swatch);
                out.push(button.into_any_element());
            }
            ToolOption::SelectionMode { id, value } => {
                let modes = [
                    (SelectionMode::Replace, icons::SELECTION_NEW, s::OptionsBuilder_NewSelectionTip),
                    (SelectionMode::Add, icons::SELECTION_ADD, s::OptionsBuilder_AddToSelectionTip),
                    (SelectionMode::Subtract, icons::SELECTION_SUBTRACT, s::OptionsBuilder_SubtractFromSelectionTip),
                    (SelectionMode::Intersect, icons::SELECTION_INTERSECT, s::OptionsBuilder_IntersectWithSelectionTip),
                ];
                let buttons = modes.into_iter().enumerate().map(|(n, (mode, key, tip))| {
                    controls::icon_button(ElementId::named_usize(format!("pe-opt-{id}"), n), tr(tip), key, 16.0, (26.0, 24.0), mode == value)
                        .bar_tip(tr(tip))
                        .on_click(cx.listener(move |v, _, window, cx| v.set_tool_option(id, OptionValue::Selection(mode), window, cx)))
                });
                out.push(div().flex_none().flex().items_center().children(buttons).into_any_element());
            }
            ToolOption::BrushPicker { preset, size, .. } => out.push(self.brush_picker(preset, size, window, cx)),
        }
    }

    /// A number's caption: the label's look with the left-right cursor; a press and drag changes the value.
    #[allow(clippy::too_many_arguments)]
    fn scrub_label(&mut self, id: &'static str, caption: String, tip: Option<String>, min: f64, max: f64, increment: f64, value: f64, cx: &mut Context<Self>) -> AnyElement {
        label(caption, tip)
            .id(ElementId::Name(format!("pe-opt-{id}-label").into()))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, e: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if v.tools.busy {
                    return;
                }
                v.options.scrub = Some(Scrub { id, start_x: f32::from(e.position.x), start: value, min, max, increment });
                cx.notify();
            }))
            .into_any_element()
    }

    /// A `NumericUpDown` without its spinner: the field at the given width (padding 6,0, at least 22 high), the dim
    /// suffix 2 after it, and for ranges up to 5000 a chevron that opens a 180 wide slider under it.
    #[allow(clippy::too_many_arguments)]
    fn number_field(
        &mut self,
        id: &'static str,
        min: f64,
        max: f64,
        value: f64,
        format: &'static str,
        suffix: Option<String>,
        increment: f64,
        width: f64,
        tip: Option<String>,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = self.number_box(id, min, max, value, format, increment, width, enabled, "", window, cx).when_some(tip, |d, t| d.bar_tip(t));
        let slider = (max - min <= 5000.0).then(|| self.slider_drop(id, min, max, value, increment, window, cx));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(field)
            .when_some(suffix, |d, s| d.child(div().text_color(hsla(c::TEXT_DIM)).whitespace_nowrap().child(s)))
            .children(slider)
            .into_any_element()
    }

    /// A `NumericUpDown` without its spinner, `width` wide (padding 6,0, 22 high), holding `value` clamped to its range
    /// (`Value = Math.Clamp(get(), min, max)`): typed numbers in the range, Up, Down, the focused box's wheel and Enter
    /// as [`Self::number_state`] and [`Self::spin_number`] take them. `name` is for screen readers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn number_box(
        &mut self,
        id: &'static str,
        min: f64,
        max: f64,
        value: f64,
        format: &'static str,
        increment: f64,
        width: f64,
        enabled: bool,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let value = value.clamp(min, max);
        let state = self.number_state(id, min, max, increment, format, value, window, cx);
        // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
        sharex_ui::text_undo::number_box(&state, cx);
        // The tool's value is the box's (`Value = get()` when the bar is built).
        if let Some(b) = self.options.numbers.get(id) {
            b.value.set(value);
        }
        let text = format_number(value, format);
        let focus = state.read(cx).focus_handle(cx);
        if !focus.is_focused(window) && state.read(cx).value().trim() != text {
            state.set_text(text, window, cx);
        }
        sharex_ui::focus::skip_input(&state, !enabled, cx);
        let step = cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
            let up = match e.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                _ => return,
            };
            cx.stop_propagation();
            v.spin_number(id, up, window, cx);
        });
        controls::field(&focus, window, cx)
            .id(ElementId::Name(format!("pe-opt-{id}").into()))
            .flex_none()
            .w(px(width as f32))
            .h(px(22.0))
            // Padding 6,0 from the outer edge (measured: the text starts 5 after the border).
            .pl(px(5.0))
            .pr(px(6.0))
            .overflow_hidden()
            .capture_key_down(step)
            .on_scroll(cx.listener(move |v, e: &gpui::ScrollEvent, window, cx| {
                // The wheel spins the box that has the keyboard.
                let Some(b) = v.options.numbers.get(id) else { return };
                if !b.state.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                let (_, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
                if dy != 0.0 {
                    cx.stop_propagation();
                    v.spin_number(id, dy > 0.0, window, cx);
                }
            }))
            .child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0().h(px(20.0)).text_size(px(12.0)).disabled(!enabled), name.to_owned()),
                &state,
            ))
    }

    /// A number box's keyboard handle.
    pub(crate) fn number_box_focus(&self, id: &str, cx: &App) -> Option<gpui::FocusHandle> {
        self.options.numbers.get(id).map(|b| b.state.read(cx).focus_handle(cx))
    }

    /// A `Form()` row of `SliderNumber` (`DialogBuilder.SliderNumber`, step 1): the label in a `label_width` column, 10
    /// before a slider (6 in, at least 100 wide) and a 58 wide number box 8 after it, both on the box `id`'s value.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn slider_number_row(
        &mut self,
        id: &'static str,
        label: &str,
        label_width: f32,
        value: f64,
        min: f64,
        max: f64,
        slider_state: &controls::SliderState,
        slider_focus: &gpui::FocusHandle,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let controls = self.slider_number(id, label, value, min, max, 1.0, "0", slider_state, slider_focus, enabled, window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_none().w(px(label_width)).whitespace_nowrap().child(label.to_owned()))
            .child(controls)
            .into_any_element()
    }

    /// `DialogBuilder.SliderNumber` without a label: a slider (6 in, at least 100 wide) and a 58 wide number box 8
    /// after it, both on the box `id`'s value, the box stepping by `step` in `format`. The slider rounds to whole numbers
    /// for a step of 1 or more, else to multiples of `step`. `name` names the box for screen readers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn slider_number(
        &mut self,
        id: &'static str,
        name: &str,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        format: &'static str,
        slider_state: &controls::SliderState,
        slider_focus: &gpui::FocusHandle,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let number = self.number_box(id, min, max, value, format, step, 58.0, enabled, name, window, cx);
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        let slider = controls::slider(ElementId::Name(format!("{id}-slider").into()), slider_focus, slider_state, value.clamp(min, max) as f32, min as f32, max as f32, move |v, _, cx| {
            // `SliderNumber`: `step >= 1 ? Math.Round(v) : Math.Round(v / step) * step` (halves to even), which the
            // box shows.
            let v = slider_step(v as f64, if step >= 1.0 { 1.0 } else { step });
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |w, cx| w.set_number(id, v, window, cx));
                });
            });
        }, cx);
        div()
            .flex_1()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(100.0))
                            .ml(px(6.0))
                            .child(slider)
                            // Disabled (the busy overlay is modal): a press doesn't reach the slider.
                            .when(!enabled, |d| d.child(div().id(ElementId::Name(format!("{id}-off").into())).absolute().inset_0().occlude())),
                    )
                    .child(number),
            )
            .into_any_element()
    }

    /// Forgets number boxes (a flyout's, when it closes), so they are made again with the tool's values.
    pub(crate) fn drop_number_boxes(&mut self, ids: &[&str]) {
        self.options.numbers.retain(|id, _| !ids.contains(id));
    }

    /// The number box's state, made with the subscription that hands typed numbers in the range to the tool.
    #[allow(clippy::too_many_arguments)]
    fn number_state(&mut self, id: &'static str, min: f64, max: f64, increment: f64, format: &'static str, value: f64, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(b) = self.options.numbers.get(id) {
            return b.state.clone();
        }
        let state = cx.new(|cx| InputState::new(window, cx));
        let held = Rc::new(Cell::new(value));
        let subscription = cx.subscribe_in(&state, window, {
            let held = held.clone();
            move |v, state, e: &InputEvent, window, cx| match e {
                // `NumericUpDown`: text that is a number in the range is the value at once, a change passed on.
                InputEvent::Change => {
                    if let Ok(n) = state.read(cx).value().trim().parse::<f64>()
                        && (min..=max).contains(&n)
                        && !v.tools.busy
                        && held.replace(n) != n
                    {
                        v.number_changed(id, n, window, cx);
                    }
                }
                // Enter commits the text (`CommitInput`): the box shows its value in its format.
                InputEvent::PressEnter { .. } => {
                    let text = format_number(held.get(), format);
                    if state.read(cx).value().trim() != text {
                        state.set_text(text, window, cx);
                    }
                }
                // Losing the keyboard shows the value again.
                InputEvent::Blur => cx.notify(),
                _ => {}
            }
        });
        self.options.numbers.insert(id, NumberBox { state: state.clone(), format, min, max, increment, value: held, _subscription: subscription });
        state
    }

    /// The chevron (`Button.icon`, padding 2,4) and, while open, its flyout with a 180 wide slider placed under it
    /// from its right edge.
    #[allow(clippy::too_many_arguments)]
    fn slider_drop(&mut self, id: &'static str, min: f64, max: f64, value: f64, increment: f64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = matches!(self.options.popup, Some(Popup::Slider(o)) if o == id);
        let (state, focus) = self.options.sliders.entry(id).or_insert_with(|| (controls::SliderState::default(), cx.focus_handle())).clone();
        let key: SharedString = format!("pe-opt-{id}-slider").into();
        let flyout = open.then(|| {
            let view = cx.entity().downgrade();
            let handle = window.window_handle();
            let slider = controls::slider(
                ElementId::Name(format!("{key}-track").into()),
                &focus,
                &state,
                value as f32,
                min as f32,
                max.min(min + 5000.0) as f32,
                move |v, _, cx| {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = view.update(cx, |w, cx| w.set_number(id, slider_step(v as f64, increment), window, cx));
                        });
                    });
                },
                cx,
            );
            div().absolute().top_full().right_0().child(
                sharex_ui::dismiss::popup(
                    gpui::anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(4.0)).child(
                        div()
                            .id(ElementId::Name(format!("{key}-flyout").into()))
                            .occlude()
                            .p(px(FLYOUT_PADDING))
                            .rounded(px(3.0))
                            .scaled_border(1.0)
                            .border_color(hsla(c::GUTTER))
                            .bg(hsla(c::MENU))
                            // The presenter's content row is 22 high, the 18 high slider centred in it.
                            .child(div().w(px(180.0)).h(px(22.0)).flex().items_center().child(div().w_full().child(slider))),
                    ),
                )
                .with_priority(4),
            )
        });
        sharex_ui::a11y::button(div().id(ElementId::Name(key)), "")
            .relative()
            .flex_none()
            .px(px(2.0))
            .py(px(4.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(hsla(c::HOVER)))
            // While open, the bar's dismiss layer is over the chevron: a press on it closes the flyout.
            .on_click(cx.listener(move |v, _, _, cx| {
                if !v.tools.busy {
                    v.options.popup = Some(Popup::Slider(id));
                    cx.notify();
                }
            }))
            .child(icon(icons::CHEVRON_DOWN, 10.0, c::TEXT))
            .children(flyout)
            .into_any_element()
    }

    /// A `Combo` at its width.
    #[allow(clippy::too_many_arguments)]
    fn option_combo(&mut self, id: &'static str, items: Vec<String>, selected: usize, width: f64, tip: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = matches!(self.options.popup, Some(Popup::Combo(o)) if o == id);
        let names: Vec<SharedString> = items.iter().map(|i| SharedString::from(i.clone())).collect();
        let text = names.get(selected).cloned().unwrap_or_default();
        let set_open = sharex_ui::fields::by_value(cx, move |v: &mut Self, open: bool, _, cx| {
            if open && v.tools.busy {
                return;
            }
            v.options.popup = open.then_some(Popup::Combo(id));
            cx.notify();
        });
        let select: crate::combo_list::Select = Rc::new(sharex_ui::fields::by_value(cx, move |v: &mut Self, j: usize, window, cx| {
            v.options.popup = None;
            if j != selected {
                v.set_tool_option(id, OptionValue::Index(j), window, cx);
            }
            cx.notify();
        }));
        let spec = crate::combo_list::Combo {
            key: format!("pe-opt-{id}").into(),
            items: names,
            selected: Some(selected),
            text,
            open,
            enabled: true,
            min_width: 0.0,
            // The theme's glyph style doesn't take in the C# app: every combo shows Fluent's `ComboBoxIcon`.
        };
        let width_store = self.options.combo_widths.entry(id).or_default().clone();
        let combo = crate::combo_list::element(spec, width_store, set_open, select, window, cx).w_full();
        div()
            .id(ElementId::Name(format!("pe-opt-{id}-box").into()))
            .flex_none()
            .w(px(width as f32))
            .child(combo)
            .when_some(tip, |d, t| d.bar_tip(t))
            .into_any_element()
    }

    /// A `TextBox` at its width; every change is the tool's.
    fn text_field(&mut self, id: &'static str, value: String, width: f64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = match self.options.texts.get(id) {
            Some(b) => b.state.clone(),
            None => {
                let state = cx.new(|cx| InputState::new(window, cx));
                state.set_text(value.clone(), window, cx);
                let subscription = cx.subscribe_in(&state, window, move |v, state, e: &InputEvent, window, cx| {
                    if let InputEvent::Change = e {
                        let text = state.read(cx).value().to_string();
                        v.set_tool_option(id, OptionValue::Text(text), window, cx);
                    }
                });
                self.options.texts.insert(id, TextBox { state: state.clone(), _subscription: subscription });
                state
            }
        };
        let focus = state.read(cx).focus_handle(cx);
        if !focus.is_focused(window) && state.read(cx).value() != value {
            state.set_text(value, window, cx);
        }
        controls::field(&focus, window, cx)
            .id(ElementId::Name(format!("pe-opt-{id}").into()))
            .flex_none()
            .w(px(width as f32))
            .h(px(22.0))
            .px(px(5.0))
            .overflow_hidden()
            .child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0().h(px(20.0)).text_size(px(12.0)), ""),
                &state,
            ))
            .into_any_element()
    }
}

/// The preset menu's look (a `MenuFlyout` of `MenuItem`s with a 16px icon, 24 high with the presenter's 6,2
/// margins), measured on the C# menu: its text and its width (244 for the marquee tools).
fn preset_menu_look(cx: &App) -> Rc<sharex_ui::flyout::MenuLook> {
    let mut look = (*crate::menu_bar::menu_look(cx)).clone();
    look.item_margin = (6.0, 2.0);
    look.check_column = 0.0;
    look.check_gap = 0.0;
    look.icon_column = 16.0;
    look.icon_size = 16.0;
    look.icon_gap = 8.0;
    look.gesture_margin = 0.0;
    look.trailing_space = 30.0;
    look.padding_y = 0.0;
    Rc::new(look)
}

/// A `Flyout`'s presenter padding inside its 1px border, measured on the C# flyouts (the slider's 198 by 40, the brush
/// picker's 288 by 191), each right under its button.
pub(crate) const FLYOUT_PADDING: f32 = 8.0;

/// `Label`: a text block 4 from what's before it, with its tooltip.
fn label(text: String, tip: Option<String>) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = format!("pe-opt-label-{text}").into();
    div()
        .id(ElementId::Name(id))
        .flex_none()
        .ml(px(4.0))
        .whitespace_nowrap()
        .child(text)
        .when_some(tip, |d, t| d.bar_tip(t))
}

/// The "no colour" look: a `LinearGradientBrush` from the bottom left to the top right, white to red at the middle
/// (0.44, 0.5, 0.56) and back. Its lines run across that axis, so the red band goes from the top left to the bottom
/// right, fading to white 6% of the axis's length either side. Painted on the swatch's 20 square, as the brush fills
/// the border's background.
fn no_color_stripe() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            // The child sits inside the 1px border: the gradient spans the 20 square round it.
            let outer = bounds.dilate(px(1.0));
            let (o, w, h) = (outer.origin, f32::from(outer.size.width), f32::from(outer.size.height));
            let half_band = 0.06 * (w * w + h * h).sqrt();
            let (nx, ny) = (std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2);
            let red = Rgba8::rgb(0xE03030);
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                let steps = 8;
                for k in -steps..=steps {
                    let d = k as f32 / steps as f32 * half_band;
                    let t = 1.0 - d.abs() / half_band;
                    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
                    let color = Rgba8 { r: mix(255, red.r), g: mix(255, red.g), b: mix(255, red.b), a: 255 };
                    let (dx, dy) = (nx * d, ny * d);
                    let mut path = gpui::PathBuilder::stroke(px(half_band / steps as f32 + 0.05));
                    path.move_to(gpui::point(o.x + px(dx), o.y + px(dy)));
                    path.line_to(gpui::point(o.x + px(w + dx), o.y + px(h + dy)));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, hsla(color));
                    }
                }
            });
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_show_as_dotnet_formats_them() {
        assert_eq!(format_number(12.0, "0"), "12");
        assert_eq!(format_number(2.5, "0"), "3");
        assert_eq!(format_number(0.25, "0.#"), "0.3");
        assert_eq!(format_number(1.0, "0.#"), "1");
        assert_eq!(format_number(1.5, "0.##"), "1.5");
        assert_eq!(format_number(1.0, "0.00"), "1.00");
        assert_eq!(format_number(0.1, "0.0"), "0.1");
        assert_eq!(format_number(-0.2, "0"), "0");
        // One rounding, on the value's 15 digits: 12.4996 is under the half.
        assert_eq!(format_number(12.4996, "0"), "12");
        assert_eq!(format_number(12.5, "0"), "13");
        assert_eq!(format_number(-12.5, "0"), "-13");
        assert_eq!(format_number(0.125, "0.##"), "0.13");
        assert_eq!(format_number(2500.0, "0"), "2500");
    }

    #[test]
    fn a_label_drag_steps_every_two_pixels() {
        // A small range steps by the increment, a large one by 1; Shift takes ten steps.
        assert_eq!(scrub_value(10.0, 6.0, 0.0, 100.0, 1.0, false), 13.0);
        assert_eq!(scrub_value(10.0, 6.0, 0.0, 1000.0, 5.0, false), 13.0);
        assert_eq!(scrub_value(1.0, 4.0, 0.0, 10.0, 0.5, false), 2.0);
        assert_eq!(scrub_value(10.0, 6.0, 0.0, 100.0, 1.0, true), 40.0);
        assert_eq!(scrub_value(10.0, -100.0, 0.0, 100.0, 1.0, false), 0.0);
        // Half steps go to the even count: 3 px is 1.5 steps, so 2.
        assert_eq!(scrub_value(0.0, 3.0, 0.0, 100.0, 1.0, false), 2.0);
        assert_eq!(scrub_value(0.0, 5.0, 0.0, 100.0, 1.0, false), 2.0);
    }

    #[test]
    fn the_slider_rounds_to_the_increment() {
        assert_eq!(slider_step(12.4, 1.0), 12.0);
        assert_eq!(slider_step(12.6, 0.5), 12.5);
        assert_eq!(slider_step(2.5, 1.0), 2.0);
    }
}
