//! The gradient editor (#122 part 7c2, `GradientEditorDialog.cs`): the presets, the name, a preview of the gradient
//! and its stops (colour, location, delete), Add Stop; used by the Gradient tool's Edit button and Layer > New Fill
//! Layer > Gradient.

use sharex_ui::border::ScaledBorder;
use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, px, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle,
};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::resources::{GradientDefinition, GradientStop};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt;

use crate::controls::{self, color8};
use crate::dialogs;
use crate::form::FormView;
use crate::window::PhotoEditorWindow;

/// `Brushes.Gray`: the preview's and the stop swatches' outline.
const GRAY: Rgba8 = Rgba8::rgb(0x808080);

/// The name a finished gradient keeps: the typed one (blank is "Custom"); named as a foreground preset whose stops
/// don't follow the current colours, it becomes a fixed "Custom" one, as C# checks `IsDynamic` after naming it.
pub(crate) fn finished_name(gradient: &GradientDefinition, typed: &str, foreground: Color, background: Color) -> String {
    let custom = tr(s::GradientEditorDialog_Custom).to_string();
    let name = if typed.trim().is_empty() { custom.clone() } else { typed.to_string() };
    let named = GradientDefinition { name: name.clone(), ..gradient.clone() };
    if named.is_dynamic() {
        let expected = named.resolve_colors(foreground, background).stops;
        if named.stops != expected && !expected.is_empty() {
            return custom;
        }
    }
    name
}

/// The dialog's content.
pub(crate) struct GradientEditorView {
    gradient: Rc<RefCell<GradientDefinition>>,
    presets: Vec<GradientDefinition>,
    selected: Option<usize>,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    name_form: Entity<FormView>,
    name: Rc<RefCell<String>>,
    sliders: Vec<(controls::SliderState, FocusHandle)>,
    /// Each stop row's colour and Delete buttons' focus, and Add Stop's.
    stop_focus: Vec<(FocusHandle, FocusHandle)>,
    add_focus: FocusHandle,
    editor: WindowHandle<PhotoEditorWindow>,
    /// The heights of the content's children and of the stop rows, for the gaps their `StackPanel`s leave.
    content_rows: sharex_ui::layout_round::Measured,
    stop_heights: sharex_ui::layout_round::Measured,
}

/// The children of a vertical `StackPanel` with `spacing`, with the gaps Avalonia leaves between them at the window's
/// scale: each child's origin rounds from the unrounded sum before it, so at 125% the 10 between the Gradient
/// Editor's parts is 13, 13, 12, 13 device pixels where a flex gap leaves 12 each (#1407). The panel's own height is
/// that sum rounded up.
fn stack_panel(measured: &sharex_ui::layout_round::Measured, children: Vec<gpui::AnyElement>, spacing: f32, scale: f32) -> gpui::Div {
    let count = children.len();
    let gaps = measured.gaps(count, spacing, scale);
    let heights: Option<Vec<f32>> = (0..count).map(|i| measured.size(i)).collect();
    let trailing = heights.map_or(0.0, |h| {
        let (gaps, extent) = sharex_ui::layout_round::stack(&h, spacing, scale);
        (extent - h.iter().sum::<f32>() - gaps.iter().sum::<f32>()).max(0.0)
    });
    div().flex().flex_col().pb(px(trailing)).children(children.into_iter().enumerate().map(|(i, child)| {
        let gap = if i == 0 { 0.0 } else { gaps[i - 1] };
        div().relative().flex().flex_col().mt(px(gap)).child(child).child(measured.probe(i, false)).into_any_element()
    }))
}

impl GradientEditorView {
    fn new(gradient: Rc<RefCell<GradientDefinition>>, name: Rc<RefCell<String>>, presets: Vec<GradientDefinition>, editor: WindowHandle<PhotoEditorWindow>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let for_form = name.clone();
        let name_form = FormView::build(window, cx, move |form, window, cx| {
            form.text_field(tr(s::EditorCommands_NameColon), for_form, window, cx);
        });
        cx.new(|cx| GradientEditorView {
            gradient,
            presets,
            selected: None,
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            name_form,
            name,
            sliders: Vec::new(),
            stop_focus: Vec::new(),
            add_focus: cx.focus_handle().tab_stop(true),
            editor,
            content_rows: Default::default(),
            stop_heights: Default::default(),
        })
    }

    /// `RebuildStops`: new rows. A drag under way on an old row's slider ends first, as its window listener stays
    /// until the next frame.
    fn rebuild_stops(&mut self) {
        for (slider, _) in &self.sliders {
            slider.end_drag();
        }
        self.sliders.clear();
        self.stop_focus.clear();
    }

    /// A preset chosen (`SelectionChanged`): it becomes the gradient, its name in the box.
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == Some(index) {
            return;
        }
        let Some(preset) = self.presets.get(index).cloned() else { return };
        self.selected = Some(index);
        *self.name.borrow_mut() = preset.name.clone();
        let text = preset.name.clone();
        *self.gradient.borrow_mut() = preset;
        // `RebuildStops`: new rows, so a drag under way on an old row's slider ends with it.
        self.rebuild_stops();
        self.name_form.update(cx, |form, cx| form.set_text(0, text, window, cx));
        cx.notify();
    }

    fn preset_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (focus, selected) = (self.list_focus.clone(), self.selected);
        let rows = self.presets.iter().enumerate().map(|(i, p)| {
            let view = cx.entity().downgrade();
            let row = sharex_ui::a11y::OptionA11y::new(p.name.clone(), i, self.selected == Some(i), false)
                .apply(div().id(SharedString::from(format!("pe-gradient-preset-{i}"))))
                // `ListBoxItem` rounds its height up: 28 device pixels at 125%.
                .min_h(controls::up(22.0))
                .px(px(8.0))
                .pt(px(1.0))
                .pb(px(3.0))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .when(self.selected == Some(i), |d| d.bg(hsla(c::ROW_SELECTED)))
                .when(self.selected != Some(i), |d| d.hover(|s| s.bg(hsla(c::HOVER))))
                .child(p.name.clone());
            // `ListBoxItem` selects as the button goes down (left: the list takes the keyboard, without the adorner).
            sharex_ui::focus::select_on_press(row, &focus, i, selected, move |window, cx| {
                let _ = view.update(cx, |v, cx| v.choose(i, window, cx));
            })
        });
        let palette = crate::controls::editor_palette(cx);
        let count = self.presets.len();
        div()
            .id("pe-gradient-presets")
            .track_focus(&self.list_focus)
            .relative()
            .h(px(120.0))
            .scaled_border(1.0)
            .border_color(hsla(c::FIELD_BORDER))
            .bg(hsla(c::DEEP))
            .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
                let Some(next) = sharex_ui::focus::list_step(e.keystroke.key.as_str(), false, count, v.selected) else { return };
                cx.stop_propagation();
                v.list_scroll.scroll_to_item(next);
                v.choose(next, window, cx);
            }))
            .child(div().id("pe-gradient-presets-rows").size_full().overflow_y_scroll().track_scroll(&self.list_scroll).children(rows))
            // The `ListBox`'s `ScrollViewer` bar, inside the outline.
            .vertical_scroll_bar_inside_border(&self.list_scroll, 1.0, cx)
            .child(sharex_ui::focus::adorner_for(&self.list_focus, &palette))
    }

    /// The preview (`Border` 36 high, a gray outline, the stops across its width).
    fn preview(&self) -> impl IntoElement + use<> {
        // `LinearGradientBrush` ignores `Reverse`: the stops as they are.
        let gradient = GradientDefinition { reverse: false, ..self.gradient.borrow().clone() };
        div().h(px(36.0)).scaled_border(1.0).border_color(hsla(GRAY)).child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let scale = window.scale_factor();
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    let columns = (w * scale).round().max(1.0) as i32;
                    for x in 0..columns {
                        let t = (x as f32 + 0.5) / columns as f32;
                        let color = gradient.sample(t);
                        let left = b.origin.x + px(x as f32 / scale);
                        window.paint_quad(gpui::fill(gpui::Bounds::new(gpui::point(left, b.origin.y), gpui::size(px(1.0 / scale), px(h))), hsla(color8(color))));
                    }
                },
            )
            .size_full(),
        )
    }

    fn stop_rows(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let stops = self.gradient.borrow().stops.clone();
        while self.sliders.len() < stops.len() {
            self.sliders.push((Default::default(), cx.focus_handle().tab_stop(true)));
        }
        while self.stop_focus.len() < stops.len() {
            self.stop_focus.push((cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true)));
        }
        let palette = crate::controls::editor_palette(cx);
        let can_delete = stops.len() > 2;
        let mut rows = Vec::new();
        for (i, stop) in stops.iter().enumerate() {
            let (gradient, view, editor) = (self.gradient.clone(), cx.entity().downgrade(), self.editor);
            let swatch = div().w(controls::up(28.0)).h(controls::up(18.0)).scaled_border(1.0).border_color(hsla(GRAY)).bg(hsla(color8(stop.color)));
            let (color_focus, delete_focus) = self.stop_focus[i].clone();
            let color = controls::button_frame(SharedString::from(format!("pe-gradient-stop-color-{i}")), tr(s::GradientEditorDialog_StopColor), None)
                .track_focus(&color_focus)
                .p(px(2.0))
                .child(swatch)
                .on_click(cx.listener(move |_, _, window, cx| {
                    let owner = window.window_handle();
                    let (gradient, view) = (gradient.clone(), view.clone());
                    let initial = gradient.borrow().stops.get(i).map_or(Color::BLACK, |s| s.color);
                    let add = crate::color_panels::add_to_swatches(editor);
                    crate::color_picker::pick_color_with_swatches(owner, initial, tr(s::GradientEditorDialog_StopColor), Some(add), move |picked, cx| {
                        let Some(c) = picked else { return };
                        if let Some(stop) = gradient.borrow_mut().stops.get_mut(i) {
                            stop.color = c;
                        }
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }, cx);
                }));
            let (gradient, view) = (self.gradient.clone(), cx.entity().downgrade());
            let (state, focus) = &self.sliders[i];
            let slider = controls::slider(SharedString::from(format!("pe-gradient-stop-slider-{i}")), tr(s::GradientEditorDialog_Location), focus, state, stop.position * 100.0, 0.0, 100.0, move |v, _, cx| {
                if let Some(stop) = gradient.borrow_mut().stops.get_mut(i) {
                    stop.position = v / 100.0;
                }
                let _ = view.update(cx, |_, cx| cx.notify());
            }, cx);
            let gradient = self.gradient.clone();
            // `IsEnabled = Stops.Count > 2`.
            let id = SharedString::from(format!("pe-gradient-stop-delete-{i}"));
            let delete = if can_delete {
                let button = controls::button(id, tr(s::EditorCommands_Delete), None).track_focus(&delete_focus).on_click(cx.listener(move |v, _, _, cx| {
                    gradient.borrow_mut().stops.remove(i);
                    v.rebuild_stops();
                    cx.notify();
                }));
                sharex_ui::focus::tab_stop(button, true, &palette)
            } else {
                controls::button_disabled(id, tr(s::EditorCommands_Delete))
            };
            let color = sharex_ui::focus::tab_stop(color, true, &palette);
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(color)
                    .child(tr(s::GradientEditorDialog_Location))
                    .child(div().w(px(220.0)).child(slider))
                    .child(delete)
                    .into_any_element(),
            );
        }
        rows
    }
}

impl Render for GradientEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let list = self.preset_list(cx);
        let rows = self.stop_rows(cx);
        let gradient = self.gradient.clone();
        let palette = crate::controls::editor_palette(cx);
        let add = controls::button("pe-gradient-add-stop", tr(s::GradientEditorDialog_AddStop), None).track_focus(&self.add_focus).on_click(cx.listener(move |v, _, _, cx| {
            // `new GradientStop(0.5f, gradient.Sample(0.5f))` at the end of the list.
            let mut g = gradient.borrow_mut();
            let color = g.sample(0.5);
            g.stops.push(GradientStop::new(0.5, color));
            drop(g);
            // `RebuildStops`: a drag under way on a row's slider ends with the old rows.
            v.rebuild_stops();
            cx.notify();
        }));
        // `StackPanel { Spacing = 10 }`, the stop rows a `StackPanel { Spacing = 6 }` in it.
        let scale = window.scale_factor();
        let stops = stack_panel(&self.stop_heights, rows, 6.0, scale);
        let children = vec![
            div().child(tr(s::GradientEditorDialog_Presets)).into_any_element(),
            list.into_any_element(),
            self.name_form.clone().into_any_element(),
            self.preview().into_any_element(),
            stops.into_any_element(),
            div().flex().child(sharex_ui::focus::tab_stop(add, true, &palette)).into_any_element(),
        ];
        stack_panel(&self.content_rows, children, 10.0, scale)
    }
}

impl PhotoEditorWindow {
    /// `GradientEditorDialog.ShowAsync`: the gradient edited on a copy; `done` gets the result after OK.
    pub(crate) fn edit_gradient(
        &mut self,
        initial: GradientDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, GradientDefinition, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let owner = window.window_handle();
        self.edit_gradient_over(owner, initial, window, cx, done);
    }

    /// [`Self::edit_gradient`] over `owner`: the dialog that opened it (an adjustment dialog's Edit Gradient...), or the
    /// editor.
    pub(crate) fn edit_gradient_over(
        &mut self,
        owner: gpui::AnyWindowHandle,
        initial: GradientDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, GradientDefinition, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let (foreground, background) = (self.foreground, self.background);
        let presets = GradientDefinition::presets(foreground, background);
        let name = Rc::new(RefCell::new(initial.name.clone()));
        let gradient = Rc::new(RefCell::new(initial));
        let (for_view, name_for_view) = (gradient.clone(), name.clone());
        dialogs::show(
            owner,
            tr(s::GradientEditorDialog_Title).to_string(),
            move |window, cx| GradientEditorView::new(for_view, name_for_view, presets, handle, window, cx).into(),
            520.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let mut result = gradient.borrow().clone();
                result.name = finished_name(&result, &name.borrow(), foreground, background);
                let _ = handle.update(cx, move |v, window, cx| done(v, result, window, cx));
            },
            cx,
        );
    }

    /// The Gradient tool's Edit... button: the host's gradient edited and kept (`Host.Gradient = edited`).
    pub(crate) fn edit_tool_gradient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.tools_gradient();
        self.edit_gradient(initial, window, cx, |v, edited, _, cx| {
            v.set_tools_gradient(edited);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_names() {
        let (fg, bg) = (Color::rgb(1, 2, 3), Color::rgb(4, 5, 6));
        let preset = GradientDefinition::presets(fg, bg).remove(3);
        assert_eq!(finished_name(&preset, "  ", fg, bg), tr(s::GradientEditorDialog_Custom));
        assert_eq!(finished_name(&preset, "Mine", fg, bg), "Mine");
        // A foreground preset kept as it is keeps its name; with a stop edited it is "Custom".
        let dynamic = GradientDefinition::presets(fg, bg).remove(0);
        assert_eq!(finished_name(&dynamic, &dynamic.name, fg, bg), dynamic.name);
        let mut edited = dynamic.clone();
        edited.stops[1].color = Color::rgb(9, 9, 9);
        assert_eq!(finished_name(&edited, &edited.name, fg, bg), tr(s::GradientEditorDialog_Custom));
        // The typed name decides: an edited foreground preset renamed keeps the name, and another gradient named as
        // a foreground preset becomes "Custom" rather than following the colours.
        assert_eq!(finished_name(&edited, "My Gradient", fg, bg), "My Gradient");
        assert_eq!(finished_name(&preset, &dynamic.name, fg, bg), tr(s::GradientEditorDialog_Custom));
    }
}
