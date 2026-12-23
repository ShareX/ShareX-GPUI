//! Layer > Layer Style (#122 part 7c1, `LayerStyleDialog.cs`): the styles listed on the left, each but Blending
//! Options with its check, and the chosen one's settings on the right, every change shown on the canvas at once;
//! OK records "Layer Style", Cancel puts the layer back. Also Layer > New Fill Layer > Solid Color and Pattern.

use sharex_ui::border::ScaledBorder;
use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, WindowHandle,
};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::kinds::{FillContent, FillKind};
use sharex_photo_editor::layer::Layer;
use sharex_photo_editor::shape::StrokePosition;
use sharex_photo_editor::style::LayerStyle;
use sharex_photo_editor::{blend, LayerBlendMode};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::hsla;

use crate::dialogs;
use crate::form::{FormView, cell};
use crate::window::PhotoEditorWindow;

/// A value the dialog edits, with whether its control changed it: only those are written to the layer, as each
/// control's `ValueChanged` sets just its own property (a group's Pass Through, which the blend list lacks, stays).
#[derive(Clone)]
struct Tracked<T: Copy> {
    cell: Rc<Cell<T>>,
    dirty: Rc<Cell<bool>>,
}

impl<T: Copy> Tracked<T> {
    fn new(value: T) -> Self {
        Tracked { cell: cell(value), dirty: cell(false) }
    }

    /// The control's value, if it changed it.
    fn changed(&self) -> Option<T> {
        self.dirty.get().then(|| self.cell.get())
    }

    fn set(&self, value: T) {
        self.cell.set(value);
        self.dirty.set(true);
    }
}

/// A 0..1 amount as its box shows it (`value * 100` in floats).
fn percent(v: f32) -> Tracked<f64> {
    Tracked::new((v * 100.0) as f64)
}

fn plain(v: f32) -> Tracked<f64> {
    Tracked::new(v as f64)
}

/// `(float)v / 100`.
fn fraction(v: f64) -> f32 {
    v as f32 / 100.0
}

/// The stroke position's name (`EnumNames.Get`).
fn position_name(p: StrokePosition) -> &'static str {
    tr(match p {
        StrokePosition::Outside => s::Enum_StrokePosition_Outside,
        StrokePosition::Inside => s::Enum_StrokePosition_Inside,
        StrokePosition::Center => s::Enum_StrokePosition_Center,
    })
}

/// Every value the dialog edits, as its controls hold them.
#[derive(Clone)]
struct Cells {
    mode: Tracked<usize>,
    opacity: Tracked<f64>,
    fill: Tracked<f64>,
    drop_shadow: Tracked<bool>,
    shadow_color: Tracked<Color>,
    shadow_opacity: Tracked<f64>,
    shadow_angle: Tracked<f64>,
    shadow_distance: Tracked<f64>,
    shadow_size: Tracked<f64>,
    inner_shadow: Tracked<bool>,
    inner_color: Tracked<Color>,
    inner_opacity: Tracked<f64>,
    inner_distance: Tracked<f64>,
    inner_size: Tracked<f64>,
    outer_glow: Tracked<bool>,
    glow_color: Tracked<Color>,
    glow_opacity: Tracked<f64>,
    glow_size: Tracked<f64>,
    stroke: Tracked<bool>,
    stroke_size: Tracked<f64>,
    stroke_position: Tracked<usize>,
    stroke_opacity: Tracked<f64>,
    stroke_color: Tracked<Color>,
    color_overlay: Tracked<bool>,
    overlay_color: Tracked<Color>,
    overlay_opacity: Tracked<f64>,
}

impl Cells {
    fn new(layer: &Layer, style: &LayerStyle, modes: &[LayerBlendMode]) -> Self {
        Cells {
            // `Combo` shows the first mode for one the list lacks (Pass Through), without changing the layer.
            mode: Tracked::new(modes.iter().position(|m| *m == layer.blend_mode).unwrap_or(0)),
            opacity: percent(layer.opacity),
            fill: percent(layer.fill_opacity),
            drop_shadow: Tracked::new(style.drop_shadow),
            shadow_color: Tracked::new(style.shadow_color),
            shadow_opacity: percent(style.shadow_opacity),
            shadow_angle: plain(style.shadow_angle),
            shadow_distance: plain(style.shadow_distance),
            shadow_size: plain(style.shadow_size),
            inner_shadow: Tracked::new(style.inner_shadow),
            inner_color: Tracked::new(style.inner_shadow_color),
            inner_opacity: percent(style.inner_shadow_opacity),
            inner_distance: plain(style.inner_shadow_distance),
            inner_size: plain(style.inner_shadow_size),
            outer_glow: Tracked::new(style.outer_glow),
            glow_color: Tracked::new(style.glow_color),
            glow_opacity: percent(style.glow_opacity),
            glow_size: plain(style.glow_size),
            stroke: Tracked::new(style.stroke),
            stroke_size: plain(style.stroke_size),
            stroke_position: Tracked::new(StrokePosition::ALL.iter().position(|p| *p == style.stroke_position).unwrap_or(0)),
            stroke_opacity: percent(style.stroke_opacity),
            stroke_color: Tracked::new(style.stroke_color),
            color_overlay: Tracked::new(style.color_overlay),
            overlay_color: Tracked::new(style.overlay_color),
            overlay_opacity: percent(style.overlay_opacity),
        }
    }

    /// The values the controls changed onto the layer and its style; the rest stay as they are.
    fn write(&self, layer: &mut Layer, modes: &[LayerBlendMode]) {
        if let Some(m) = self.mode.changed() {
            layer.blend_mode = modes[m.min(modes.len() - 1)];
        }
        if let Some(v) = self.opacity.changed() {
            layer.opacity = fraction(v);
        }
        if let Some(v) = self.fill.changed() {
            layer.fill_opacity = fraction(v);
        }
        let style = layer.style.get_or_insert_with(LayerStyle::default);
        let set_f = |target: &mut f32, t: &Tracked<f64>, percent: bool| {
            if let Some(v) = t.changed() {
                *target = if percent { fraction(v) } else { v as f32 };
            }
        };
        let set_b = |target: &mut bool, t: &Tracked<bool>| {
            if let Some(v) = t.changed() {
                *target = v;
            }
        };
        let set_c = |target: &mut Color, t: &Tracked<Color>| {
            if let Some(v) = t.changed() {
                *target = v;
            }
        };
        set_b(&mut style.drop_shadow, &self.drop_shadow);
        set_c(&mut style.shadow_color, &self.shadow_color);
        set_f(&mut style.shadow_opacity, &self.shadow_opacity, true);
        set_f(&mut style.shadow_angle, &self.shadow_angle, false);
        set_f(&mut style.shadow_distance, &self.shadow_distance, false);
        set_f(&mut style.shadow_size, &self.shadow_size, false);
        set_b(&mut style.inner_shadow, &self.inner_shadow);
        set_c(&mut style.inner_shadow_color, &self.inner_color);
        set_f(&mut style.inner_shadow_opacity, &self.inner_opacity, true);
        set_f(&mut style.inner_shadow_distance, &self.inner_distance, false);
        set_f(&mut style.inner_shadow_size, &self.inner_size, false);
        set_b(&mut style.outer_glow, &self.outer_glow);
        set_c(&mut style.glow_color, &self.glow_color);
        set_f(&mut style.glow_opacity, &self.glow_opacity, true);
        set_f(&mut style.glow_size, &self.glow_size, false);
        set_b(&mut style.stroke, &self.stroke);
        set_f(&mut style.stroke_size, &self.stroke_size, false);
        if let Some(p) = self.stroke_position.changed() {
            style.stroke_position = StrokePosition::ALL[p.min(2)];
        }
        set_f(&mut style.stroke_opacity, &self.stroke_opacity, true);
        set_c(&mut style.stroke_color, &self.stroke_color);
        set_b(&mut style.color_overlay, &self.color_overlay);
        set_c(&mut style.overlay_color, &self.overlay_color);
        set_f(&mut style.overlay_opacity, &self.overlay_opacity, true);
    }
}

/// A slider row whose changes mark its value changed.
fn tracked_slider(form: &mut FormView, label: &'static str, min: f64, max: f64, t: &Tracked<f64>, window: &mut Window, cx: &mut Context<FormView>) {
    let row = form.slider_decimal(label, min, max, t.cell.clone(), 1.0, "0", window, cx);
    let dirty = t.dirty.clone();
    form.on_change(row, move |_, _, _| dirty.set(true));
}

/// A combo row whose changes mark its value changed.
fn tracked_combo(form: &mut FormView, label: &'static str, items: Vec<SharedString>, t: &Tracked<usize>) {
    let row = form.combo(label, items, t.cell.clone());
    let dirty = t.dirty.clone();
    form.on_change(row, move |_, _, _| dirty.set(true));
}

/// One entry of the list: its title, its check (none for Blending Options) and its settings.
struct Section {
    title: SharedString,
    enabled: Option<Tracked<bool>>,
    form: Entity<FormView>,
}

/// The dialog's content: the 180 wide list and the chosen section's title and settings.
pub(crate) struct LayerStyleView {
    sections: Vec<Section>,
    selected: usize,
    changed: Rc<dyn Fn(&mut App)>,
}

/// The list's fill.
const SIDEBAR: Rgba8 = Rgba8::rgb(0x282828);

impl Render for LayerStyleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let rows = self.sections.iter().enumerate().map(|(i, section)| {
            let selected = i == self.selected;
            let label: AnyElement = match &section.enabled {
                Some(enabled) => {
                    let (enabled, view, changed) = (enabled.clone(), cx.entity().downgrade(), self.changed.clone());
                    crate::controls::check_box(SharedString::from(format!("pe-style-check-{i}")), section.title.clone(), enabled.cell.get(), move |now, _, cx| {
                        enabled.set(now);
                        changed(cx);
                        let _ = view.update(cx, |v, cx| {
                            v.selected = i;
                            cx.notify();
                        });
                    })
                    .into_any_element()
                }
                None => div().ml(px(4.0)).font_weight(FontWeight::SEMIBOLD).child(section.title.clone()).into_any_element(),
            };
            div()
                .id(SharedString::from(format!("pe-style-row-{i}")))
                // `Height = 30`, rounded up to whole device pixels (38 at 125%, where GPUI's 37 drew the rows closer).
                .h(crate::controls::up(30.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .when(selected, |d| d.bg(hsla(c::ROW_SELECTED)))
                .on_any_mouse_down(cx.listener(move |v, _, _, cx| {
                    v.selected = i;
                    cx.notify();
                }))
                .child(label)
        });
        let sidebar = div().flex_none().w(px(180.0)).py(px(4.0)).bg(hsla(SIDEBAR)).scaled_border(1.0).border_color(hsla(c::GUTTER)).flex().flex_col().children(rows);
        let section = &self.sections[self.selected];
        let detail = div()
            .flex_1()
            .min_w(px(380.0))
            .ml(px(16.0))
            .mt(px(4.0))
            .mr(px(4.0))
            .mb(px(4.0))
            .flex()
            .flex_col()
            // 13px Segoe UI's line (17.3) rounded up by layout to 18.
            .child(div().h(px(18.0)).mb(px(10.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(c::HEADER_TEXT)).child(section.title.clone()))
            .child(section.form.clone());
        div().min_h(px(340.0)).flex().child(sidebar).child(detail)
    }
}

impl PhotoEditorWindow {
    /// `LayerStyle`: the active layer's style edited live; OK records "Layer Style" (dropping a style with nothing
    /// on), Cancel puts the style, opacity, fill opacity and blend mode back.
    pub(crate) fn layer_style(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let doc_id = self.docs[i].id;
        let doc = &mut self.docs[i].doc;
        let Some(layer) = doc.active_mut() else { return };
        if layer.is_background {
            return self.show_message(tr(s::EditorCommands_BackgroundCannotHaveStyles).to_string(), window, cx);
        }
        let layer_id = layer.id();
        let original = (layer.style.clone(), layer.opacity, layer.fill_opacity, layer.blend_mode);
        let style = layer.style.get_or_insert_with(LayerStyle::default).clone();
        let modes = blend::layer_modes();
        let cells = Cells::new(layer, &style, &modes);
        let for_view = (cells, modes);
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_LayerStyle).to_string(),
            move |window, cx| {
                let (cells, modes) = for_view;
                // `Changed`: the values onto the layer and the canvas redrawn.
                let changed: Rc<dyn Fn(&mut App)> = {
                    let (cells, modes) = (cells.clone(), modes.clone());
                    Rc::new(move |cx: &mut App| {
                        let _ = handle.update(cx, |v, _, cx| {
                            if let Some(doc) = v.docs.iter_mut().find(|e| e.id == doc_id).map(|e| &mut e.doc) {
                                if let Some(layer) = doc.find_layer_mut(layer_id) {
                                    cells.write(layer, &modes);
                                }
                                doc.invalidate(None);
                            }
                            cx.notify();
                        });
                    })
                };
                LayerStyleView::build(cells, modes, handle, changed, window, cx).into()
            },
            640.0,
            None,
            move |ok, cx| {
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(doc) = v.docs.iter_mut().find(|e| e.id == doc_id).map(|e| &mut e.doc) else { return };
                    if let Some(layer) = doc.find_layer_mut(layer_id) {
                        if ok {
                            if layer.style.as_ref().is_some_and(|s| !s.has_any()) {
                                layer.style = None;
                            }
                        } else {
                            (layer.style, layer.opacity, layer.fill_opacity, layer.blend_mode) = original;
                        }
                    }
                    if ok {
                        doc.commit(tr(s::EditorCommands_LayerStyle));
                    }
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `NewFillLayerAsync` for a solid colour (picked first) or the current pattern: a fill layer above the active
    /// one, masked by the selection, recorded as "New Fill Layer", with the Properties panel shown.
    pub(crate) fn new_fill_layer(&mut self, kind: FillKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let id = self.docs[i].id;
        match kind {
            FillKind::SolidColor => {
                let foreground = self.foreground;
                self.pick_color(foreground, tr(s::EditorCommands_SolidColor), move |v, c, _, cx| {
                    v.add_fill_layer(id, FillContent { fill_kind: FillKind::SolidColor, color: c, ..FillContent::default() }, cx);
                }, window, cx);
            }
            FillKind::Pattern => {
                let pattern = self.pattern().or_else(|| self.patterns().first().cloned());
                self.add_fill_layer(id, FillContent { fill_kind: FillKind::Pattern, pattern, ..FillContent::default() }, cx);
            }
            FillKind::Gradient => {
                let initial = self.tools_gradient();
                self.edit_gradient(initial, window, cx, move |v, gradient, _, cx| {
                    v.add_fill_layer(id, FillContent { fill_kind: FillKind::Gradient, gradient, ..FillContent::default() }, cx);
                });
            }
        }
    }

    fn add_fill_layer(&mut self, id: u64, content: FillContent, cx: &mut Context<Self>) {
        let Some(i) = self.doc_index(id) else { return };
        let name = tr(match content.fill_kind {
            FillKind::Gradient => s::EditorCommands_GradientFill,
            FillKind::Pattern => s::EditorCommands_PatternFill,
            FillKind::SolidColor => s::EditorCommands_ColorFill,
        });
        let doc = &mut self.docs[i].doc;
        let mut layer = Layer::fill(name, content);
        layer.mask = doc.selection().map(|m| m.deep_clone());
        doc.add_layer(layer, None);
        doc.commit(tr(s::EditorCommands_NewFillLayer));
        doc.invalidate(None);
        crate::dock::show(&mut self.dock.layout, "properties");
        self.dock.changed();
        cx.notify();
    }
}

impl LayerStyleView {
    fn build(cells: Cells, modes: Vec<LayerBlendMode>, editor: WindowHandle<PhotoEditorWindow>, changed: Rc<dyn Fn(&mut App)>, window: &mut Window, cx: &mut App) -> Entity<LayerStyleView> {
        let form = |build: Box<dyn FnOnce(&mut FormView, &mut Window, &mut Context<FormView>)>, window: &mut Window, cx: &mut App| {
            let changed = changed.clone();
            FormView::build(window, cx, move |form, window, cx| {
                build(form, window, cx);
                form.on_any_change(move |_, _, cx| changed(cx));
            })
        };
        let color_row = |form: &mut FormView, id: &'static str, color: Tracked<Color>, title: sharex_l10n::Key| {
            let title: SharedString = tr(title).into();
            let (dirty, apply) = (color.dirty.clone(), changed.clone());
            let changed: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                dirty.set(true);
                apply(cx);
            });
            form.row(tr(s::EditorCommands_ColorColon), move |_, _, cx| {
                div().flex().child(crate::edit_dialogs::color_button(id, color.cell.clone(), title.clone(), editor, Some(changed.clone()), cx)).into_any_element()
            });
        };
        let c = cells.clone();
        let blending = form(
            Box::new(move |form, window, cx| {
                tracked_combo(form, tr(s::LayerStyleDialog_BlendModeColon), modes.iter().map(|m| m.name().into()).collect(), &c.mode);
                tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.opacity, window, cx);
                tracked_slider(form, tr(s::LayerStyleDialog_FillOpacityColon), 0.0, 100.0, &c.fill, window, cx);
            }),
            window,
            cx,
        );
        let c = cells.clone();
        let stroke = {
            form(
                Box::new(move |form, window, cx| {
                    tracked_slider(form, tr(s::PropertiesPanel_SizeColon), 1.0, 250.0, &c.stroke_size, window, cx);
                    tracked_combo(form, tr(s::LayerStyleDialog_PositionColon), StrokePosition::ALL.iter().map(|p| position_name(*p).into()).collect(), &c.stroke_position);
                    tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.stroke_opacity, window, cx);
                    color_row(form, "pe-style-stroke-color", c.stroke_color.clone(), s::EditorCommands_StrokeColor);
                }),
                window,
                cx,
            )
        };
        let c = cells.clone();
        let inner = {
            form(
                Box::new(move |form, window, cx| {
                    color_row(form, "pe-style-inner-color", c.inner_color.clone(), s::LayerStyleDialog_InnerShadowColor);
                    tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.inner_opacity, window, cx);
                    tracked_slider(form, tr(s::LayerStyleDialog_DistanceColon), 0.0, 300.0, &c.inner_distance, window, cx);
                    tracked_slider(form, tr(s::PropertiesPanel_SizeColon), 0.0, 250.0, &c.inner_size, window, cx);
                }),
                window,
                cx,
            )
        };
        let c = cells.clone();
        let overlay = {
            form(
                Box::new(move |form, window, cx| {
                    color_row(form, "pe-style-overlay-color", c.overlay_color.clone(), s::LayerStyleDialog_OverlayColor);
                    tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.overlay_opacity, window, cx);
                }),
                window,
                cx,
            )
        };
        let c = cells.clone();
        let glow = {
            form(
                Box::new(move |form, window, cx| {
                    color_row(form, "pe-style-glow-color", c.glow_color.clone(), s::LayerStyleDialog_GlowColor);
                    tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.glow_opacity, window, cx);
                    tracked_slider(form, tr(s::PropertiesPanel_SizeColon), 0.0, 250.0, &c.glow_size, window, cx);
                }),
                window,
                cx,
            )
        };
        let c = cells.clone();
        let shadow = form(
            Box::new(move |form, window, cx| {
                color_row(form, "pe-style-shadow-color", c.shadow_color.clone(), s::LayerStyleDialog_ShadowColor);
                tracked_slider(form, tr(s::EditorCommands_OpacityColon), 0.0, 100.0, &c.shadow_opacity, window, cx);
                tracked_slider(form, tr(s::LayerStyleDialog_AngleColon), -180.0, 180.0, &c.shadow_angle, window, cx);
                tracked_slider(form, tr(s::LayerStyleDialog_DistanceColon), 0.0, 300.0, &c.shadow_distance, window, cx);
                tracked_slider(form, tr(s::PropertiesPanel_SizeColon), 0.0, 250.0, &c.shadow_size, window, cx);
            }),
            window,
            cx,
        );
        let section = |title: sharex_l10n::Key, enabled: Option<Tracked<bool>>, form: Entity<FormView>| Section { title: tr(title).into(), enabled, form };
        let sections = vec![
            section(s::LayerStyleDialog_BlendingOptions, None, blending),
            section(s::EditorCommands_Stroke, Some(cells.stroke.clone()), stroke),
            section(s::LayerStyleDialog_InnerShadow, Some(cells.inner_shadow.clone()), inner),
            section(s::LayerStyleDialog_ColorOverlay, Some(cells.color_overlay.clone()), overlay),
            section(s::LayerStyleDialog_OuterGlow, Some(cells.outer_glow.clone()), glow),
            section(s::LayerStyleDialog_DropShadow, Some(cells.drop_shadow), shadow),
        ];
        cx.new(|_| LayerStyleView { sections, selected: 0, changed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_round_trip_a_layer_and_its_style() {
        let mut layer = Layer::group("L");
        layer.opacity = 0.75;
        layer.fill_opacity = 0.5;
        layer.blend_mode = LayerBlendMode::Multiply;
        let style = LayerStyle { drop_shadow: true, shadow_angle: 45.0, stroke_position: StrokePosition::Center, ..LayerStyle::default() };
        let modes = blend::layer_modes();
        let cells = Cells::new(&layer, &style, &modes);
        assert_eq!(cells.opacity.cell.get(), 75.0);
        // Only what a control changed is written: here the opacity and the drop shadow's angle.
        cells.opacity.set(40.0);
        cells.shadow_angle.set(30.0);
        let mut copy = Layer::group("C");
        copy.opacity = 0.9;
        cells.write(&mut copy, &modes);
        assert_eq!((copy.opacity, copy.blend_mode), (0.4, LayerBlendMode::PassThrough));
        let written = copy.style.unwrap();
        assert_eq!(written.shadow_angle, 30.0);
        assert!(!written.drop_shadow);
        assert_eq!(written.stroke_position, StrokePosition::Outside);
        assert_eq!(position_name(StrokePosition::Outside), tr(s::Enum_StrokePosition_Outside));
    }
}
