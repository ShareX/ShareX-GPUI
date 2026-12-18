//! `BrushesPanel` with a painting tool active: the tool's name, its brush in a `Form()` (Size, Hardness, Spacing,
//! Angle, Roundness, Size Jitter and Scatter as `SliderNumber`s), Square Tip and the pressure checks, New Brush
//! Preset and the presets, which a click puts on the tool.

use sharex_ui::border::ScaledBorder;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, Context, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::resources::BrushTipShape;
use sharex_photo_editor::tools::{BrushBase, OptionValue, ToolId};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt as _;

use crate::controls;
use crate::window::PhotoEditorWindow;

/// The form's rows: their number boxes' ids, labels and ranges.
const ROWS: [(&str, sharex_l10n::Key, f64, f64); 7] = [
    ("panel-brush-size", s::BrushesPanel_Size, 1.0, 2500.0),
    ("panel-brush-hardness", s::BrushesPanel_Hardness, 0.0, 100.0),
    ("panel-brush-spacing", s::BrushesPanel_Spacing, 1.0, 1000.0),
    ("panel-brush-angle", s::BrushesPanel_Angle, -180.0, 180.0),
    ("panel-brush-roundness", s::BrushesPanel_Roundness, 5.0, 100.0),
    ("panel-brush-jitter", s::BrushesPanel_SizeJitter, 0.0, 100.0),
    ("panel-brush-scatter", s::BrushesPanel_Scatter, 0.0, 1000.0),
];

/// A check of the panel: its id, its text, whether it is on, and what it sets on the brush.
type CheckRow = (&'static str, &'static str, bool, fn(&mut BrushBase, bool));

/// What the panel shows of the active painting tool.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrushView {
    pub tool: ToolId,
    pub name: &'static str,
    pub values: [f64; 7],
    pub square: bool,
    pub pressure_size: bool,
    pub pressure_opacity: bool,
}

/// The rows' values of a brush as `SliderNumber` takes them (`tool.Size`, `tool.Tip.Hardness * 100`, ...): the
/// fractions in percent, the angle in degrees, unrounded.
pub(crate) fn row_values(b: &BrushBase) -> [f64; 7] {
    let pct = |v: f32| (v * 100.0) as f64;
    [b.size as f64, pct(b.tip.hardness), pct(b.tip.spacing), b.tip.angle as f64, pct(b.tip.roundness), pct(b.tip.size_jitter), pct(b.tip.scatter)]
}

/// A row's value put on the brush (`tool.Size = (float)v`, `tool.Tip.Hardness = (float)v / 100`, ...).
pub(crate) fn apply_row(b: &mut BrushBase, row: usize, v: f64) {
    let f = v as f32;
    match row {
        0 => b.size = f,
        1 => b.tip.hardness = f / 100.0,
        2 => b.tip.spacing = f / 100.0,
        3 => b.tip.angle = f,
        4 => b.tip.roundness = f / 100.0,
        5 => b.tip.size_jitter = f / 100.0,
        6 => b.tip.scatter = f / 100.0,
        _ => {}
    }
}

/// The panel's controls for the tool it was made for: a drag or a key still going when the tool changes is the old
/// tool's, so it is dropped with them.
#[derive(Default)]
pub(crate) struct BrushesPanel {
    tool: Option<ToolId>,
    sliders: Vec<(controls::SliderState, FocusHandle)>,
    checks: Vec<FocusHandle>,
    list: Option<FocusHandle>,
    /// The preset row the keyboard is on (the last one put on the tool from the list).
    list_row: Option<usize>,
    list_scroll: gpui::ScrollHandle,
    /// A row to bring into view in the panel, done once the rows are laid out ([`PhotoEditorWindow::reveal_probe`]).
    reveal: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    /// The rows' bounds as laid out this frame (in the list's scroll).
    row_bounds: std::rc::Rc<std::cell::RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// Whether the panel was drawn this frame.
    drawn: bool,
}

impl BrushesPanel {
    pub(crate) fn begin_frame(&mut self) {
        self.drawn = false;
    }

    /// A panel not drawn this frame ends its sliders' drags and forgets a row it was to bring into view.
    pub(crate) fn end_frame(&mut self) {
        if !self.drawn {
            self.end_drags();
            self.reveal.set(None);
        }
    }

    fn end_drags(&self) {
        for (slider, _) in &self.sliders {
            slider.end_drag();
        }
    }
}

impl PhotoEditorWindow {
    /// A number box's new value: a Brushes panel row's goes to its brush, any other to the active tool's options.
    pub(crate) fn number_changed(&mut self, id: &'static str, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        if crate::properties_panel::NUMBERS.iter().any(|(n, ..)| *n == id) {
            return self.property_number(id, value, window, cx);
        }
        match ROWS.iter().position(|(row_id, ..)| *row_id == id) {
            Some(row) => self.edit_panel_brush(window, cx, move |b| apply_row(b, row, value)),
            None => self.set_tool_option(id, OptionValue::Number(value), window, cx),
        }
    }

    /// Changes the brush of the tool the panel was made for, and nothing if another tool is active by now.
    fn edit_panel_brush(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut BrushBase)) {
        if self.brushes.tool.is_some() && self.brushes.tool == Some(self.active_tool()) {
            self.edit_active_brush(window, cx, f);
        }
    }

    /// The panel: the tool's form, or with no painting tool active the hint and the presets.
    pub(crate) fn brushes_panel_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(brush) = self.active_brush() else {
            self.brushes = BrushesPanel::default();
            return self.brushes_panel(cx);
        };
        if self.brushes.tool != Some(brush.tool) {
            // `Refresh` for another tool: its controls are made anew (a drag on the old ones ends).
            self.brushes = BrushesPanel {
                tool: Some(brush.tool),
                sliders: (0..ROWS.len()).map(|_| (controls::SliderState::default(), cx.focus_handle().tab_stop(true))).collect(),
                checks: (0..3).map(|_| cx.focus_handle().tab_stop(true)).collect(),
                list: Some(cx.focus_handle().tab_stop(true)),
                ..Default::default()
            };
        }
        self.brushes.drawn = true;
        let enabled = !self.tools.busy;
        if !enabled {
            // The busy overlay is modal: a drag under way ends.
            self.brushes.end_drags();
        }
        let family = sharex_ui::Theme::get(cx).font_family;
        let label_width = ROWS.iter().map(|(_, l, ..)| crate::brush_picker::text_width(tr(*l), family, window)).fold(0.0, f32::max).ceil();
        let rows: Vec<AnyElement> = (0..ROWS.len())
            .map(|i| {
                let (id, label, min, max) = ROWS[i];
                let (slider, focus) = self.brushes.sliders[i].clone();
                self.slider_number_row(id, tr(label), label_width, brush.values[i], min, max, &slider, &focus, enabled, window, cx)
            })
            .collect();
        let palette = crate::controls::editor_palette(cx);
        let checks: [CheckRow; 3] = [
            ("pe-brush-square", tr(s::BrushesPanel_SquareTip), brush.square, |b, on| b.tip.shape = if on { BrushTipShape::Square } else { BrushTipShape::Round }),
            ("pe-brush-pressure-size", tr(s::BrushesPanel_PressureSize), brush.pressure_size, |b, on| b.tip.pressure_size = on),
            ("pe-brush-pressure-flow", tr(s::BrushesPanel_PressureFlow), brush.pressure_opacity, |b, on| b.tip.pressure_opacity = on),
        ];
        let checks: Vec<AnyElement> = checks
            .into_iter()
            .enumerate()
            .map(|(n, (id, label, on, set))| {
                let view = cx.entity().downgrade();
                let handle = window.window_handle();
                let toggle = std::rc::Rc::new(move |value: bool, cx: &mut gpui::App| {
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = view.update(cx, |v, cx| v.edit_panel_brush(window, cx, |b| set(b, value)));
                        });
                    });
                });
                let on_click = toggle.clone();
                let check = controls::check_box(id, label.to_owned(), on, move |value, _, cx| on_click(value, cx));
                let focus = self.brushes.checks[n].clone();
                // A tab stop with Fluent's focus adorner; Space toggles it.
                let check = sharex_ui::focus::tab_stop(check.track_focus(&focus), enabled, &palette).on_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
                    if e.keystroke.key == "space" {
                        cx.stop_propagation();
                        toggle(!on, cx);
                    }
                });
                // A `CheckBox` in a `StackPanel` is Fluent's 32 high (the theme's `MinHeight` 20 doesn't take), the box
                // centred in it: measured 37 apart with the panel's spacing of 6.
                div().min_h(px(32.0)).flex().items_center().child(check).into_any_element()
            })
            .collect();
        let save = controls::button("pe-brush-save", tr(s::BrushesPanel_NewBrushPresetEllipsis), None)
            .self_start()
            .on_click(cx.listener(|v, _, window, cx| v.new_brush_preset(window, cx)));
        let presets = self.brush_preset_list(true, cx);
        let scroll = self.colors.brushes_scroll();
        let content = sharex_ui::focus::scroll_viewer(div(), &scroll)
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
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(brush.name))
                    // `Form()`: rows 8 apart.
                    .child(div().flex().flex_col().gap(px(8.0)).children(rows))
                    .children(checks)
                    .child(save)
                    .child(presets)
                    .child(self.reveal_probe()),
            );
        sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(content), &scroll, cx).into_any_element()
    }

    /// `PresetList(tool)`: the presets as "name (size px)", at most 260 high; with a tool, a click puts the preset on
    /// it (its tip and size), and with the keyboard in the list Up and Down put on the previous or next one.
    pub(crate) fn brush_preset_list(&mut self, selectable: bool, cx: &mut Context<Self>) -> AnyElement {
        let presets = self.brush_presets.clone();
        let count = presets.len();
        let active_row = if selectable { self.brushes.list_row } else { None };
        let focus = self.brushes.list.clone().filter(|_| selectable);
        let rows: Vec<AnyElement> = presets
            .into_iter()
            .enumerate()
            .map(|(n, p)| {
                let text = format!("{} ({} px)", p.name, sharex_photo_editor::tools::dotnet_fixed(p.size, 0));
                let bounds = self.brushes.row_bounds.clone();
                // `ListBoxItem`: at least 22 high, padding 8,2, the text centred; Avalonia places it a pixel higher than
                // GPUI's centring, as measured, so the padding is 1 above and 3 below.
                let row = div()
                    .id(ElementId::named_usize("pe-brush-list", n))
                    .relative()
                    // Where the row is laid out this frame, after the list's scroll (for bringing it into view).
                    .child(
                        gpui::canvas(
                            move |b, _, _| {
                                let mut rows = bounds.borrow_mut();
                                if rows.len() <= n {
                                    rows.resize(n + 1, gpui::Bounds::default());
                                }
                                rows[n] = b;
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .min_h(px(22.0))
                    .px(px(8.0))
                    .pt(px(1.0))
                    .pb(px(3.0))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .when(active_row == Some(n), |d| d.bg(hsla(c::ROW_SELECTED)))
                    .when(selectable && active_row != Some(n), |d| d.hover(|s| s.bg(hsla(c::HOVER))))
                    .child(text);
                match &focus {
                    // `ListBoxItem` selects as the button goes down (left: the list takes the keyboard, without the
                    // adorner; right: the keyboard stays), and the selection goes on the tool.
                    Some(handle) => {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(row, handle, n, active_row, move |window, cx| {
                            let _ = view.update(cx, |v, cx| {
                                // The busy overlay is modal: no row is taken.
                                if v.tools.busy {
                                    return;
                                }
                                v.brushes.list_row = Some(n);
                                v.put_preset(n, window, cx);
                            });
                        })
                        .into_any_element()
                    }
                    None => row.into_any_element(),
                }
            })
            .collect();
        // The scroller holds the rows only (inside the border, which GPUI's scroll range leaves out): the border, the
        // keyboard, its adorner and the busy layer stay put on the box round it.
        let scroller = div()
            .id("pe-brush-presets-rows")
            .max_h(px(258.0))
            .overflow_y_scroll()
            .track_scroll(&self.brushes.list_scroll)
            .children(rows)
            // The `ListBox`'s own `ScrollViewer` bar.
            .vertical_scroll_bar(&self.brushes.list_scroll, cx);
        let list = div().id("pe-brush-presets").relative().scaled_border(1.0).border_color(hsla(c::FIELD_BORDER)).bg(hsla(c::DEEP)).child(scroller);
        match focus {
            Some(focus) => {
                let palette = crate::controls::editor_palette(cx);
                let busy = self.tools.busy;
                list.track_focus(&focus)
                    .child(sharex_ui::focus::adorner_for(&focus, &palette))
                    // The busy overlay is modal: a press neither reaches a row nor gives the list the keyboard.
                    .when(busy, |d| d.child(div().id("pe-brush-presets-off").absolute().inset_0().occlude()))
                    // The list's keys (`SelectingItemsControl`): Up, Down, Home and End move to a row, which goes on the
                    // tool (`SelectionChanged`) and comes into view.
                    .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                        let Some(next) = sharex_ui::focus::list_step(e.keystroke.key.as_str(), false, count, v.brushes.list_row) else { return };
                        cx.stop_propagation();
                        // Only a move to another row is a selection (Up on the first row changes nothing), and none
                        // while busy.
                        if v.tools.busy || v.brushes.list_row == Some(next) {
                            return;
                        }
                        v.brushes.list_row = Some(next);
                        v.reveal_preset_row(next, window);
                        v.put_preset(next, window, cx);
                    }))
                    .into_any_element()
            }
            None => list.into_any_element(),
        }
    }

    /// Brings preset row `row` into view: in the list now, and in the panel once the rows are laid out.
    fn reveal_preset_row(&mut self, row: usize, _window: &mut Window) {
        self.brushes.list_scroll.scroll_to_item(row);
        self.brushes.reveal.set(Some(row));
    }

    /// After the list in the panel: a row waiting to come into view is laid out by now (the list scrolled to it), so
    /// the panel's scroller moves to show it.
    fn reveal_probe(&self) -> impl IntoElement + use<> {
        let (reveal, rows, panel) = (self.brushes.reveal.clone(), self.brushes.row_bounds.clone(), self.colors.brushes_scroll());
        gpui::canvas(
            move |_, window, _| {
                let Some(row) = reveal.take() else { return };
                let Some(b) = rows.borrow().get(row).copied() else { return };
                let view = panel.bounds();
                let mut offset = panel.offset();
                if b.top() < view.top() {
                    offset.y += view.top() - b.top();
                } else if b.bottom() > view.bottom() {
                    offset.y -= b.bottom() - view.bottom();
                } else {
                    return;
                }
                // Within the scroller's range, then drawn on the next frame (a refresh while drawing asks for none).
                offset.y = offset.y.clamp(-panel.max_offset().y, gpui::px(0.0));
                panel.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, _, _, _| {},
        )
        // Out of the column's flow, so it adds no gap.
        .absolute()
        .size_0()
    }

    /// `tool.Tip = preset.Clone(); tool.Size = preset.Size`.
    fn put_preset(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preset) = self.brush_presets.get(n).cloned() else { return };
        self.edit_panel_brush(window, cx, move |b| {
            b.size = preset.size;
            b.tip = preset;
        });
    }

    /// New Brush Preset: asks for a name (`$"{tool.Tip.Name} {tool.Size:0}"`, read when clicked), then adds the tool's
    /// tip at its size.
    fn new_brush_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.busy {
            return;
        }
        let Some((tip, size)) = self.active_brush_tip() else { return };
        let tool = self.brushes.tool;
        let initial = format!("{} {}", tip.name, sharex_photo_editor::tools::dotnet_fixed(size, 0));
        let (handle, view) = (window.window_handle(), cx.entity().downgrade());
        crate::dialogs::prompt(
            handle,
            tr(s::EditorCommands_BrushName).to_owned(),
            tr(s::EditorCommands_NameColon).to_owned(),
            initial,
            move |name, cx| {
                let Some(name) = name.filter(|n| !n.trim().is_empty()) else { return };
                let _ = view.update(cx, |v, cx| {
                    // The tip of the tool the button was for, as it is when the name is given.
                    if tool.is_some()
                        && tool == Some(v.active_tool())
                        && let Some((mut preset, size)) = v.active_brush_tip()
                    {
                        preset.name = name;
                        preset.size = size;
                        v.brush_presets.push(preset);
                    }
                    cx.notify();
                });
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::resources::BrushPreset;

    #[test]
    fn rows_read_and_write_the_brush() {
        let mut b = BrushBase::default();
        b.size = 30.4;
        b.tip = BrushPreset { hardness: 0.25, spacing: 0.1, angle: -45.0, roundness: 0.5, size_jitter: 0.0, scatter: 1.5, ..BrushPreset::default() };
        let v = row_values(&b);
        assert_eq!((v[0] as f32, v[1], v[3], v[4], v[6]), (30.4, 25.0, -45.0, 50.0, 150.0));
        // Fractions stay: 12.5 percent spacing is 0.125.
        apply_row(&mut b, 2, 12.5);
        assert_eq!(b.tip.spacing, 0.125);
        for (row, v) in [(0, 120.0), (1, 80.0), (3, 90.0), (4, 20.0), (5, 10.0), (6, 300.0)] {
            apply_row(&mut b, row, v);
        }
        assert_eq!((b.size, b.tip.hardness, b.tip.angle, b.tip.roundness, b.tip.size_jitter, b.tip.scatter), (120.0, 0.8, 90.0, 0.2, 0.1, 3.0));
    }
}
