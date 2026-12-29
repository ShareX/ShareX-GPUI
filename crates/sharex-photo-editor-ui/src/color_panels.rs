//! The Color, Swatches, Adjustments and Brushes panels (`UI/Panels/ColorPanel.cs`, `SwatchesPanel.cs`,
//! `AdjustmentsPanel.cs`, `BrushesPanel.cs`). With no painting tool active the Brushes panel shows what the reference
//! shows then; with one, `brushes_panel.rs` edits its tip.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use crate::controls;
use crate::window::PhotoEditorWindow;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, linear_color_stop, linear_gradient, px, AnyElement, AppContext, Bounds, Context, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::adjustment::AdjustmentKind;
use sharex_photo_editor::color::Color;
use sharex_photo_editor::imaging::color_math;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use std::cell::Cell;
use std::rc::Rc;
use sharex_ui::form::SpinKeys as _;
use sharex_ui::text_undo::SetText as _;

/// `SwatchesPanel.DefaultSwatches`.
pub const DEFAULT_SWATCHES: [&str; 45] = [
    "#000000", "#404040", "#808080", "#C0C0C0", "#FFFFFF", "#FF0000", "#FF8000", "#FFFF00", "#80FF00", "#00FF00", "#00FF80", "#00FFFF", "#0080FF",
    "#0000FF", "#8000FF", "#FF00FF", "#FF0080", "#800000", "#804000", "#808000", "#408000", "#008000", "#008040", "#008080", "#004080", "#000080",
    "#400080", "#800080", "#800040", "#F4CCCC", "#FCE5CD", "#FFF2CC", "#D9EAD3", "#D0E0E3", "#CFE2F3", "#D9D2E9", "#EAD1DC", "#E06666", "#F6B26B",
    "#FFD966", "#93C47D", "#76A5AF", "#6FA8DC", "#8E7CC3", "#C27BA0",
];

/// The active swatch's outline, and the other's.
const SWATCH_ACTIVE: Rgba8 = Rgba8::rgb(0xE0E0E0);
const SWATCH_INACTIVE: Rgba8 = Rgba8::rgb(0x707070);

/// `IconMap.ForAdjustment`.
pub fn adjustment_icon(kind: AdjustmentKind) -> &'static str {
    match kind.id() {
        "BrightnessContrast" => icons::ADJUSTMENT_BRIGHTNESS_CONTRAST,
        "Levels" => icons::ADJUSTMENT_LEVELS,
        "Curves" => icons::ADJUSTMENT_CURVES,
        "Exposure" => icons::ADJUSTMENT_EXPOSURE,
        "Vibrance" => icons::ADJUSTMENT_VIBRANCE,
        "HueSaturation" => icons::ADJUSTMENT_HUE_SATURATION,
        "ColorBalance" => icons::ADJUSTMENT_COLOR_BALANCE,
        "BlackAndWhite" => icons::ADJUSTMENT_BLACK_AND_WHITE,
        "PhotoFilter" => icons::ADJUSTMENT_PHOTO_FILTER,
        "ChannelMixer" => icons::ADJUSTMENT_CHANNEL_MIXER,
        "ColorLookup" => icons::ADJUSTMENT_COLOR_LOOKUP,
        "Invert" => icons::ADJUSTMENT_INVERT,
        "Posterize" => icons::ADJUSTMENT_POSTERIZE,
        "Threshold" => icons::ADJUSTMENT_THRESHOLD,
        "GradientMap" => icons::ADJUSTMENT_GRADIENT_MAP,
        "SelectiveColor" => icons::ADJUSTMENT_SELECTIVE_COLOR,
        "Desaturate" => icons::ADJUSTMENT_DESATURATE,
        _ => icons::ADJUSTMENT,
    }
}

/// When the hex box's text becomes the colour (`FromHex`, on Enter and when the box loses the keyboard). GPUI gives
/// the keyboard to the window on any press, after the press has acted, so text typed and not yet applied would land on
/// the colour after the press and throw its pick away: it is applied before a press outside the box instead, and the
/// blur that follows that press changes nothing (D084).
#[derive(Debug, Default)]
pub struct HexEdit {
    typed: bool,
    skip_blur: bool,
}

impl HexEdit {
    /// The text changed by typing.
    pub fn typed(&mut self) {
        self.typed = true;
        self.skip_blur = false;
    }

    /// The text changed: typed while the box has the keyboard. A change without it (a paste from the box's menu,
    /// which hands the keyboard back at once) is no typing; as in the reference, the next refresh shows the colour.
    pub fn changed(&mut self, focused: bool) {
        if focused {
            self.typed();
        }
    }

    /// Whether there is typed text a press outside the box applies.
    pub fn pending(&self) -> bool {
        self.typed
    }

    /// Whether the panel may show the colour's hex in the box: not while it has the keyboard, and not while it holds
    /// typed text (GPUI draws the frame that moves the keyboard away before the box hears its blur, which then applies
    /// that text).
    pub fn resync(&self, focused: bool) -> bool {
        !focused && !self.typed
    }

    /// A press outside the box while it has the keyboard: whether to apply the text now.
    pub fn press_outside(&mut self) -> bool {
        let apply = std::mem::take(&mut self.typed);
        self.skip_blur = apply;
        apply
    }

    /// Enter: the text applies.
    pub fn enter(&mut self) -> bool {
        self.typed = false;
        self.skip_blur = false;
        true
    }

    /// The box lost the keyboard: the text applies, unless a press just applied it.
    pub fn blur(&mut self) -> bool {
        self.typed = false;
        !std::mem::take(&mut self.skip_blur)
    }
}

/// The colour picker's state (`ColorPanel`): hue, saturation and brightness as last picked (the hue is kept where a
/// grey can't tell it), which colour it edits, and its number and hex boxes.
pub(crate) struct ColorPanels {
    hsv: (f32, f32, f32),
    edit_background: bool,
    boxes: [Entity<InputState>; 3],
    hex: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    /// The saturation/brightness field and the hue strip as drawn, and which one a press is dragging in.
    field: Rc<Cell<Bounds<Pixels>>>,
    hue: Rc<Cell<Bounds<Pixels>>>,
    dragging: Option<bool>,
    /// The adjustment under the pointer, named in the Adjustments panel's hint.
    hovered_adjustment: Option<AdjustmentKind>,
    brushes_scroll: gpui::ScrollHandle,
    swatches_scroll: gpui::ScrollHandle,
    adjustments_scroll: gpui::ScrollHandle,
    /// When the hex box's text applies, and the box as drawn.
    hex_edit: HexEdit,
    hex_box: Rc<Cell<Bounds<Pixels>>>,
}

impl ColorPanels {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<PhotoEditorWindow>) -> Self {
        let boxes = [(); 3].map(|_| cx.new(|cx| InputState::new(window, cx)));
        // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
        boxes.iter().for_each(|state| sharex_ui::text_undo::number_box(state, cx));
        let hex = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions: Vec<Subscription> = boxes
            .iter()
            .map(|state| {
                cx.subscribe_in(state, window, |v, _, e: &InputEvent, _, cx| {
                    // `FromRgb`: each box that holds a number in its range is the colour at once.
                    if let InputEvent::Change = e {
                        v.color_from_rgb(cx);
                    }
                })
            })
            .collect();
        subscriptions.push(cx.subscribe_in(&hex, window, |v, _, e: &InputEvent, window, cx| match e {
            InputEvent::Change => {
                let focused = v.colors.hex.read(cx).focus_handle(cx).is_focused(window);
                v.colors.hex_edit.changed(focused);
            }
            InputEvent::PressEnter { .. } => {
                if v.colors.hex_edit.enter() {
                    v.color_from_hex(cx);
                }
            }
            InputEvent::Blur => {
                if v.colors.hex_edit.blur() {
                    v.color_from_hex(cx);
                }
            }
            _ => {}
        }));
        ColorPanels {
            hsv: (0.0, 0.0, 0.0),
            edit_background: false,
            boxes,
            hex,
            _subscriptions: subscriptions,
            field: Default::default(),
            hue: Default::default(),
            dragging: None,
            hovered_adjustment: None,
            brushes_scroll: gpui::ScrollHandle::new(),
            swatches_scroll: gpui::ScrollHandle::new(),
            adjustments_scroll: gpui::ScrollHandle::new(),
            hex_edit: HexEdit::default(),
            hex_box: Default::default(),
        }
    }

    /// Whether one of the panel's boxes has the keyboard.
    pub(crate) fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.boxes.iter().chain(std::iter::once(&self.hex)).any(|b| b.read(cx).focus_handle(cx).is_focused(window))
    }
}

/// The color picker's Add to Swatches: adds the colour to `editor`'s swatches and refreshes its panels
/// (`RefreshPanels`).
pub(crate) fn add_to_swatches(editor: gpui::WindowHandle<PhotoEditorWindow>) -> Rc<dyn Fn(Color, &mut gpui::App)> {
    Rc::new(move |c, cx| {
        let _ = editor.update(cx, |v, _, cx| {
            v.settings.swatches.push(setting_hex(c));
            v.panels_refreshed(crate::text_editing::Refresh::All);
            cx.notify();
        });
    })
}

/// `"#" + ColorMath.ToHex(color)`, as the settings keep a colour.
pub(crate) fn setting_hex(color: Color) -> String {
    format!("#{}", color_math::to_hex(color, false))
}

impl ColorPanels {
    /// The Brushes panel's scroller.
    pub(crate) fn brushes_scroll(&self) -> gpui::ScrollHandle {
        self.brushes_scroll.clone()
    }
}

impl PhotoEditorWindow {
    /// The colour the Color panel edits (`Current`).
    fn panel_color(&self) -> Color {
        if self.colors.edit_background { self.background_color() } else { self.foreground_color() }
    }

    /// `Set`: the foreground or background colour.
    fn set_panel_color(&mut self, color: Color, cx: &mut Context<Self>) {
        if self.colors.edit_background {
            self.set_background(color);
        } else {
            self.set_foreground(color);
        }
        cx.notify();
    }

    fn color_from_rgb(&mut self, cx: &mut Context<Self>) {
        let [r, g, b] = self.colors.boxes.each_ref().map(|b| self.channel_value(b, cx));
        let (Some(r), Some(g), Some(b)) = (r, g, b) else { return };
        let now = self.panel_color();
        if (now.r, now.g, now.b, now.a) != (r, g, b, 255) {
            self.set_panel_color(Color::rgb(r, g, b), cx);
        }
    }

    /// The value typed in a channel's box, if it is one.
    fn channel_value(&self, state: &Entity<InputState>, cx: &gpui::App) -> Option<u8> {
        state.read(cx).value().trim().parse::<f64>().ok().filter(|n| (0.0..=255.0).contains(n)).map(|n| n as u8)
    }

    /// `FromHex`: the box's text, when it is a colour other than the one shown. (The reference's blur re-applies the
    /// same hex too, which makes a translucent colour opaque; GPUI blurs the box on every press, so the same text is
    /// left alone.)
    fn color_from_hex(&mut self, cx: &mut Context<Self>) {
        let text = self.colors.hex.read(cx).value().to_string();
        if text.trim().eq_ignore_ascii_case(&color_math::to_hex(self.panel_color(), false)) {
            return;
        }
        if let Some(color) = color_math::try_parse_hex(&text) {
            self.set_panel_color(color, cx);
            // Setting the colour refreshes the panel (`Refresh`), so a press that follows picks in its hue.
            self.refresh_hsv(color);
        }
    }

    /// `Refresh`'s hue, saturation and brightness: the hue kept where the colour is grey or black.
    fn refresh_hsv(&mut self, color: Color) {
        let (h, sat, v) = color_math::rgb_to_hsv(color.r as f32 / 255.0, color.g as f32 / 255.0, color.b as f32 / 255.0);
        let hue = if sat > 0.001 && v > 0.001 { h } else { self.colors.hsv.0 };
        self.colors.hsv = (hue, sat, v);
    }

    /// `Refresh`: the hue kept where the colour is grey or black, the boxes set unless typed in.
    fn sync_color_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let color = self.panel_color();
        self.refresh_hsv(color);
        for (state, value) in self.colors.boxes.clone().iter().zip([color.r, color.g, color.b]) {
            if !state.read(cx).focus_handle(cx).is_focused(window) && state.read(cx).value().trim() != value.to_string() {
                state.set_text(value.to_string(), window, cx);
            }
        }
        let hex = color_math::to_hex(color, false);
        let state = self.colors.hex.clone();
        if self.colors.hex_edit.resync(state.read(cx).focus_handle(cx).is_focused(window)) && state.read(cx).value() != hex {
            state.set_text(hex, window, cx);
        }
    }

    /// `PickField`: saturation along, brightness up.
    fn pick_field(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let b = self.colors.field.get();
        let s = ((f32::from(p.x - b.origin.x)) / f32::from(b.size.width).max(1.0)).clamp(0.0, 1.0);
        let v = (1.0 - f32::from(p.y - b.origin.y) / f32::from(b.size.height).max(1.0)).clamp(0.0, 1.0);
        self.colors.hsv.1 = s;
        self.colors.hsv.2 = v;
        let h = self.colors.hsv.0;
        self.set_panel_color(color_math::from_hsv(h, s, v, 255), cx);
    }

    /// `PickHue`: 360 at the top to 0 at the bottom.
    fn pick_hue(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let b = self.colors.hue.get();
        let h = (360.0 - f32::from(y - b.origin.y) / f32::from(b.size.height).max(1.0) * 360.0).clamp(0.0, 359.9);
        self.colors.hsv.0 = h;
        let (_, s, v) = self.colors.hsv;
        self.set_panel_color(color_math::from_hsv(h, s, v, 255), cx);
    }

    /// A number or hex box of the Color panel: 22 high, padding 5,1, `width` wide.
    fn color_box(&self, state: &Entity<InputState>, id: &'static str, width: f32, name: &'static str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let focus = state.read(cx).focus_handle(cx);
        controls::field(&focus, window, cx)
            .id(id)
            .flex_none()
            .w(px(width))
            .h(px(22.0))
            .px(px(5.0))
            .overflow_hidden()
            .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0().h(px(20.0)).text_size(px(12.0)), name), state))
    }

    /// The box of a channel (`Channel()`): [`color_box`](Self::color_box) whose value Up, Down and the wheel step by 1.
    fn channel_box(&self, index: usize, id: &'static str, name: &'static str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.colors.boxes[index].clone();
        let step = |delta: i32| {
            let state = state.clone();
            cx.listener(move |v: &mut Self, _: &gpui::ClickEvent, window, cx| {
                // Text that isn't a value stops the spinner.
                if let Some(value) = v.channel_value(&state, cx) {
                    state.set_text_if_changed((i32::from(value) + delta).clamp(0, 255).to_string(), window, cx);
                    v.color_from_rgb(cx);
                }
            })
        };
        let (up, down) = (step(1), step(-1));
        self.color_box(&state, id, 40.0, name, window, cx).spin_keys(&state, Some(up), Some(down)).into_any_element()
    }

    /// `ColorPanel`: the foreground and background swatches, the saturation/brightness field and the hue strip with
    /// their markers, and R, G, B and hex boxes under them (margin 8,8,10,6).
    pub(crate) fn color_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.sync_color_panel(window, cx);
        let (h, sat, v) = self.colors.hsv;
        let (fg, bg) = (self.foreground_color(), self.background_color());
        let edit_bg = self.colors.edit_background;
        let opaque = |c: Color| hsla(Rgba8::rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32));
        let swatch = |id: &'static str, color: Color, active: bool, tip: sharex_l10n::Key, background: bool, cx: &mut Context<Self>| {
            sharex_ui::a11y::on_press_request(sharex_ui::a11y::ControlA11y::radio_button(tr(tip), active).apply(div().id(id)), {
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |v, cx| {
                        v.colors.edit_background = background;
                        cx.notify();
                    });
                }
            })
                .absolute()
                .size(px(26.0))
                .scaled_border(1.0)
                .border_color(hsla(if active { SWATCH_ACTIVE } else { SWATCH_INACTIVE }))
                .bg(opaque(color))
                .cursor_pointer()
                .tip_styled(tr(tip), crate::window::tooltip_style())
                // A double click opens the colour picker on that colour (the editor's, with Add to Swatches);
                // a single press picks which colour the panel edits.
                .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                    if e.click_count >= 2 {
                        let (initial, title) = if background {
                            (v.background_color(), tr(s::ColorPanel_BackgroundColor))
                        } else {
                            (v.foreground_color(), tr(s::ColorPanel_ForegroundColor))
                        };
                        v.pick_color(initial, title, move |v, c, _, cx| {
                            if background {
                                v.set_background(c);
                            } else {
                                v.set_foreground(c);
                            }
                            cx.notify();
                        }, window, cx);
                        return;
                    }
                    v.colors.edit_background = background;
                    cx.notify();
                }))
        };
        let fg_swatch = swatch("pe-color-fg", fg, !edit_bg, s::ColorPanel_ForegroundTip, false, cx).left_0().top_0();
        let bg_swatch = swatch("pe-color-bg", bg, edit_bg, s::ColorPanel_BackgroundTip, true, cx).left(px(13.0)).top(px(13.0));
        // The edited swatch on top (`ZIndex`).
        let swatches = div().flex_none().relative().size(px(40.0)).map(|d| if edit_bg { d.child(fg_swatch).child(bg_swatch) } else { d.child(bg_swatch).child(fg_swatch) });
        let pure = color_math::from_hsv(h, 1.0, 1.0, 255);
        let field_store = self.colors.field.clone();
        let ring = if v > 0.55 && sat < 0.5 { Rgba8::rgb(0x000000) } else { Rgba8::rgb(0xFFFFFF) };
        let field = div()
            .id("pe-color-field")
            .flex_1()
            .min_w_0()
            .min_h(px(90.0))
            .relative()
            .overflow_hidden()
            .cursor_crosshair()
            .bg(opaque(pure))
            .child(div().absolute().inset_0().bg(linear_gradient(90.0, linear_color_stop(gpui::white(), 0.0), linear_color_stop(gpui::white().opacity(0.0), 1.0))))
            .child(div().absolute().inset_0().bg(linear_gradient(180.0, linear_color_stop(gpui::black().opacity(0.0), 0.0), linear_color_stop(gpui::black(), 1.0))))
            .child(
                canvas(
                    move |b, _, _| {
                        field_store.set(b);
                        b
                    },
                    move |_, b, window, _| {
                        // The 10px ring, a 1.5 stroke, centred on the picked point.
                        let x = f32::from(b.origin.x) + sat * f32::from(b.size.width);
                        let y = f32::from(b.origin.y) + (1.0 - v) * f32::from(b.size.height);
                        let mut path = gpui::PathBuilder::stroke(px(1.5));
                        let steps = 32;
                        for i in 0..=steps {
                            let a = i as f32 / steps as f32 * std::f32::consts::TAU;
                            let p = gpui::point(px(x + 4.25 * a.cos()), px(y + 4.25 * a.sin()));
                            if i == 0 { path.move_to(p) } else { path.line_to(p) }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, hsla(ring));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_any_mouse_down(cx.listener(|v, e: &MouseDownEvent, _, cx| {
                v.colors.dragging = Some(false);
                v.pick_field(e.position, cx);
            }));
        // The spectrum from red at the top through magenta, blue, cyan, green and yellow to red, in six bands.
        let hue_store = self.colors.hue.clone();
        let bands = (0..6).map(|i| {
            let top = color_math::from_hsv(360.0 - i as f32 * 60.0, 1.0, 1.0, 255);
            let bottom = color_math::from_hsv(360.0 - (i + 1) as f32 * 60.0, 1.0, 1.0, 255);
            div().flex_1().bg(linear_gradient(180.0, linear_color_stop(opaque(top), 0.0), linear_color_stop(opaque(bottom), 1.0)))
        });
        let hue_strip = div()
            .id("pe-color-hue")
            .flex_none()
            .w(px(14.0))
            .relative()
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .flex()
            .flex_col()
            .children(bands)
            .child(
                canvas(
                    move |b, _, _| {
                        hue_store.set(b);
                        b
                    },
                    move |_, b, window, _| {
                        // White arrows either side at the hue, on a whole pixel.
                        let y = f32::from(b.origin.y) + ((1.0 - h / 360.0) * f32::from(b.size.height)).round();
                        let x0 = f32::from(b.origin.x);
                        for points in [[(x0 - 4.0, y - 3.0), (x0, y + 0.5), (x0 - 4.0, y + 4.0)], [(x0 + 18.0, y - 3.0), (x0 + 14.0, y + 0.5), (x0 + 18.0, y + 4.0)]] {
                            sharex_ui::hairline::fill_polygon(window, &points.map(|(x, y)| gpui::point(px(x), px(y))), gpui::white());
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_any_mouse_down(cx.listener(|v, e: &MouseDownEvent, _, cx| {
                v.colors.dragging = Some(true);
                v.pick_hue(e.position.y, cx);
            }));
        let dragging = self.colors.dragging.is_some();
        let picker = div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(px(8.0))
            .child(swatches)
            .child(field)
            .child(hue_strip)
            // A press keeps the pointer (`Pointer.Capture`): the window's moves go on picking until the button is up.
            .when(dragging, |d| {
                d.child(sharex_ui::pointer::on_move(cx, gpui::DispatchPhase::Bubble, |v, e, _, cx| match (v.colors.dragging, e.pressed_button) {
                    (Some(true), Some(MouseButton::Left)) => v.pick_hue(e.position.y, cx),
                    (Some(false), Some(MouseButton::Left)) => v.pick_field(e.position, cx),
                    _ => {
                        v.colors.dragging = None;
                        cx.notify();
                    }
                }))
                .child(sharex_ui::pointer::on_release(cx, gpui::DispatchPhase::Bubble, |v, _, _, cx| {
                    v.colors.dragging = None;
                    cx.notify();
                }))
            });
        let hex_pending = self.colors.hex_edit.pending() && self.colors.hex.read(cx).focus_handle(cx).is_focused(window);
        let hex_box = self.colors.hex_box.clone();
        let picker = picker.when(hex_pending, |d| {
            let view = cx.entity().downgrade();
            d.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let (view, hex_box) = (view.clone(), hex_box);
                        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                            // A press in the box itself leaves the keyboard there.
                            if phase == gpui::DispatchPhase::Capture && !hex_box.get().contains(&e.position) {
                                let _ = view.update(cx, |v, cx| {
                                    if v.colors.hex_edit.press_outside() {
                                        v.color_from_hex(cx);
                                    }
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
        });
        let dim = |t: &'static str| div().flex_none().ml(px(4.0)).text_color(hsla(c::TEXT_DIM)).child(t);
        let hex = self.colors.hex.clone();
        let values = div()
            .flex_none()
            .ml(px(44.0))
            .mt(px(6.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(dim("R"))
            .child(self.channel_box(0, "pe-color-r", "R", window, cx))
            .child(dim("G"))
            .child(self.channel_box(1, "pe-color-g", "G", window, cx))
            .child(dim("B"))
            .child(self.channel_box(2, "pe-color-b", "B", window, cx))
            .child(dim("#"))
            .child({
                let store = self.colors.hex_box.clone();
                div().relative().child(self.color_box(&hex, "pe-color-hex", 64.0, "#", window, cx)).child(
                    canvas(move |b, _, _| store.set(b), |_, _, _, _| {}).absolute().inset_0(),
                )
            });
        div()
            .flex_1()
            .min_h_0()
            .mt(px(8.0))
            .ml(px(8.0))
            .mr(px(10.0))
            .mb(px(6.0))
            .flex()
            .flex_col()
            .child(picker)
            .child(values)
            .into_any_element()
    }

    /// `SwatchesPanel`: the swatches in a wrap (18 square, 1 apart, a thin black edge; the defaults when the list is
    /// empty), a click picking the foreground, Alt or Ctrl the background, a right click removing it; New Swatch adds
    /// the foreground.
    pub(crate) fn swatches_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // `BorderThickness = 0.5`, rounded to device pixels as layout rounding does (halves to even): none at 100%,
        // one device pixel from 150%.
        let scale = window.scale_factor();
        let edge = (0.5 * scale).round_ties_even() / scale;
        if self.settings.swatches.is_empty() {
            self.settings.swatches.extend(DEFAULT_SWATCHES.iter().map(|s| s.to_string()));
        }
        let swatches = self.settings.swatches.clone().into_iter().enumerate().filter_map(|(n, hex)| {
            let color = color_math::try_parse_hex(&hex)?;
            let tip = tr(s::SwatchesPanel_SwatchTip).replacen("{0}", &color_math::to_hex(color, false), 1);
            Some(
                sharex_ui::a11y::on_press_request(sharex_ui::a11y::button(div().id(("pe-swatch", n)), format!("#{}", color_math::to_hex(color, false))), {
                    let view = cx.entity().downgrade();
                    move |_, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.set_foreground(color);
                            cx.notify();
                        });
                    }
                })
                    .flex_none()
                    .size(px(18.0))
                    .m(px(1.0))
                    // `DialogBuilder.ToBrush`: with the colour's alpha.
                    .bg(gpui::rgba(((color.r as u32) << 24) | ((color.g as u32) << 16) | ((color.b as u32) << 8) | color.a as u32))
                    .border(px(edge))
                    .border_color(gpui::black())
                    .cursor_pointer()
                    .tip_styled(tip, crate::window::tooltip_style())
                    .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if e.button == MouseButton::Right {
                            if let Some(i) = v.settings.swatches.iter().position(|h| *h == hex) {
                                v.settings.swatches.remove(i);
                            }
                        } else if e.modifiers.alt || crate::menu_bar::ctrl_held(&e.modifiers) {
                            v.set_background(color);
                        } else {
                            v.set_foreground(color);
                        }
                        cx.notify();
                    })),
            )
        });
        let footer = div().flex_none().m(px(4.0)).flex().justify_end().child(
            controls::icon_button("pe-swatch-new", tr(s::SwatchesPanel_NewSwatchTip), icons::PLUS, 16.0, (28.0, 26.0), false)
                .tip_styled(tr(s::SwatchesPanel_NewSwatchTip), crate::window::tooltip_style())
                .on_click(cx.listener(|v, _, _, cx| {
                    let hex = setting_hex(v.foreground_color());
                    v.settings.swatches.push(hex);
                    cx.notify();
                })),
        );
        let scroll = self.colors.swatches_scroll.clone();
        let list = div()
            .id("pe-swatches")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(div().m(px(6.0)).flex().flex_wrap().children(swatches))
            .vertical_scroll_bar(&scroll, cx);
        div().flex_1().min_h_0().flex().flex_col().child(list).child(footer).into_any_element()
    }

    /// `AdjustmentsPanel`: a hint naming the adjustment under the pointer, then a row of 30px buttons per group of the
    /// New Adjustment Layer menu, each adding that adjustment layer.
    pub(crate) fn adjustments_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let hint = self.colors.hovered_adjustment.map(|k| tr(k.name_key()).to_string()).unwrap_or_else(|| tr(s::AdjustmentsPanel_AddAdjustment).to_string());
        let rows: Vec<AnyElement> = crate::commands::ADJUSTMENT_LAYER_GROUPS
            .iter()
            .enumerate()
            .map(|(r, group)| {
                div()
                    .mx(px(8.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(2.0))
                    .children(group.iter().enumerate().map(|(n, kind)| {
                        let kind = *kind;
                        let name = tr(kind.name_key()).to_string();
                        let tip = tr(s::AdjustmentsPanel_CreateAdjustmentLayerTip).replacen("{0}", &name, 1);
                        let id = format!("layer.adjust.{}", crate::commands::kind_id(kind));
                        controls::icon_button(("pe-adjustment", r * 16 + n), tip.clone(), adjustment_icon(kind), 16.0, (30.0, 30.0), false)
                            .tip_styled(tip, crate::window::tooltip_style())
                            .on_hover(cx.listener(move |v, hovered: &bool, _, cx| {
                                v.colors.hovered_adjustment = if *hovered { Some(kind) } else { v.colors.hovered_adjustment.filter(|k| *k != kind) };
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |v, _, window, cx| v.execute(&id, window, cx)))
                    }))
                    .into_any_element()
            })
            .collect();
        let scroll = self.colors.adjustments_scroll.clone();
        div()
            .id("pe-adjustments")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().mx(px(10.0)).mt(px(8.0)).mb(px(4.0)).text_color(hsla(c::TEXT_DIM)).child(hint))
                    .children(rows),
            )
            .vertical_scroll_bar(&scroll, cx)
            .into_any_element()
    }

    /// `BrushesPanel` with no painting tool active: the hint, then the brush presets (at most 260 high).
    pub(crate) fn brushes_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let presets = self.brush_preset_list(false, cx);
        let scroll = self.colors.brushes_scroll.clone();
        let content = div()
            .id("pe-brushes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                // `Margin = 8` of the scroller's content: as padding, so the scroller's extent counts it (GPUI leaves
                // a child's margin out and would stop short of the last row).
                div()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().child(sharex_ui::line_text::wrapping(tr(s::BrushesPanel_SelectPaintingTool).to_string())))
                    .child(presets),
            );
        // The `ScrollViewer`'s bar.
        sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(content), &scroll, cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adjustment_of_the_panel_has_its_icon() {
        for group in crate::commands::ADJUSTMENT_LAYER_GROUPS {
            for kind in group.iter() {
                assert_ne!(adjustment_icon(*kind), icons::ADJUSTMENT, "{}", kind.id());
            }
        }
    }

    #[test]
    fn a_typed_hex_applies_before_a_press_elsewhere_and_once() {
        let mut edit = HexEdit::default();
        // Nothing typed: a press doesn't apply the box, losing the keyboard does (`FromHex` on `LostFocus`).
        assert!(!edit.press_outside());
        assert!(edit.blur());
        // Typed, then a press elsewhere: applied before the press acts, and the blur after it does nothing.
        edit.typed();
        assert!(edit.pending());
        assert!(edit.press_outside());
        assert!(!edit.blur());
        // Typed, then Enter: applied; a later blur applies again, as the reference's does.
        edit.typed();
        assert!(edit.enter());
        assert!(edit.blur());
        // A change without the keyboard (a paste from the box's menu) is no typing.
        let mut edit = HexEdit::default();
        edit.changed(false);
        assert!(!edit.pending());
        assert!(edit.resync(false));
        // Typed, then Tab: the box keeps the typed text until its blur applies it.
        edit.typed();
        assert!(!edit.resync(false));
        assert!(edit.blur());
        assert!(edit.resync(false));
        assert!(!edit.resync(true));
    }

    #[test]
    fn colours_are_kept_as_the_settings_keep_them() {
        assert_eq!(setting_hex(Color::rgb(0x12, 0xAB, 0xFF)), "#12ABFF");
        assert_eq!(DEFAULT_SWATCHES.len(), 45);
    }
}
