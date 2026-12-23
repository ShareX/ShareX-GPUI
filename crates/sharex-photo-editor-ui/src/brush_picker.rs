//! `OptionsBuilder.BrushPicker`: the brush tools' preset button (the tip over its size, a chevron) and its flyout with
//! the Size and Hardness rows and the presets.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    canvas, div, prelude::FluentBuilder, px, AnyElement, Context, Corners, ElementId, InteractiveElement, IntoElement, ParentElement, RenderImage,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::resources::BrushPreset;
use sharex_photo_editor::tools::OptionValue;
use sharex_theme::photo_editor::colors as c;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{hsla, icon};

use crate::controls;
use crate::window::{BarTip, PhotoEditorWindow};

/// A `SliderNumber` row's slider (its number box is one of the bar's, [`PhotoEditorWindow::number_box`]).
struct Row {
    slider: controls::SliderState,
    slider_focus: gpui::FocusHandle,
}

/// The tip pictures: the presets' (fixed, kept) and the button's (the active tip's, replaced when it changes).
#[derive(Default)]
pub(crate) struct Pictures {
    presets: HashMap<String, Arc<RenderImage>>,
    active: Option<(String, Arc<RenderImage>)>,
    /// Pictures no longer shown, to leave the GPU's atlas on the next frame.
    stale: Vec<Arc<RenderImage>>,
}

/// The flyout while it is open (its rows, its presets' and its own keyboard places), and the tip pictures.
#[derive(Default)]
pub(crate) struct BrushPickerState {
    pub(crate) open: bool,
    rows: Option<[Row; 2]>,
    focus: Option<gpui::FocusHandle>,
    presets_focus: Vec<gpui::FocusHandle>,
    /// The rows' number boxes' handles, as last drawn.
    box_focus: [Option<gpui::FocusHandle>; 2],
    pictures: Pictures,
}

/// The flyout's two rows: `Size:` 1 to 2500 and `Hardness:` 0 to 100 (percent).
const SIZE: usize = 0;
const HARDNESS: usize = 1;
const RANGES: [(f64, f64, &str); 2] = [(1.0, 2500.0, "brushsize"), (0.0, 100.0, "brushhardness")];

fn tip_key(preset: &BrushPreset, size: f32, scale: f32) -> String {
    format!("{size}:{scale}:{}:{}:{}:{:?}:{}", preset.hardness, preset.roundness, preset.angle, preset.shape, preset.size.min(100.0))
}

impl BrushPickerState {
    /// What outlives the bar's controls for one tool: the tip pictures.
    pub(crate) fn take_pictures(&mut self) -> Pictures {
        std::mem::take(&mut self.pictures)
    }

    pub(crate) fn put_pictures(&mut self, pictures: Pictures) {
        self.pictures = pictures;
    }

    /// A preset's tip picture in a `size` square at `scale`, drawn once.
    fn preset_tip(&mut self, preset: &BrushPreset, size: f32, scale: f32) -> Option<Arc<RenderImage>> {
        let key = tip_key(preset, size, scale);
        if let Some(image) = self.pictures.presets.get(&key) {
            return Some(image.clone());
        }
        let image = crate::thumbnails::to_image(&crate::brush_tip::render(preset, size, scale)?);
        self.pictures.presets.insert(key, image.clone());
        Some(image)
    }

    /// The button's tip picture: drawn again only when the tip changes, the old one leaving the atlas.
    fn active_tip(&mut self, preset: &BrushPreset, size: f32, scale: f32) -> Option<Arc<RenderImage>> {
        let key = tip_key(preset, size, scale);
        if let Some((k, image)) = &self.pictures.active
            && *k == key
        {
            return Some(image.clone());
        }
        let image = crate::thumbnails::to_image(&crate::brush_tip::render(preset, size, scale)?);
        if let Some((_, old)) = self.pictures.active.replace((key, image.clone())) {
            self.pictures.stale.push(old);
        }
        Some(image)
    }
}

/// A tip picture element, `size` square.
fn tip_element(image: Option<Arc<RenderImage>>, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if let Some(image) = image {
                let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
            }
        },
    )
    .flex_none()
    .size(px(size))
}

impl PhotoEditorWindow {
    /// The button (`Button.icon`, padding 4,0, 30 high): the 18px tip over the size in 11px text, a 10px chevron 2
    /// after; a click opens the flyout under it from its left edge.
    pub(crate) fn brush_picker(&mut self, preset: BrushPreset, size: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = window.scale_factor();
        let tip = self.options.brush.active_tip(&preset, 18.0, scale);
        for image in std::mem::take(&mut self.options.brush.pictures.stale) {
            let _ = window.drop_image(image);
        }
        let open = self.options.brush.open;
        let flyout = open.then(|| self.brush_flyout(&preset, size, window, cx));
        // `StackPanel { Spacing = -2 }`: the tip centred, the size under it from the left. 31 high in the 30 high
        // button, it starts at the top (Avalonia rounds the -0.5 offset to 0).
        let tip_stack = div()
            .self_start()
            .flex()
            .flex_col()
            .child(div().flex().justify_center().child(tip_element(tip, 18.0)))
            .child(div().mt(px(-2.0)).text_size(px(11.0)).line_height(px(15.0)).child(crate::options_bar::format_number(size as f64, "0")));
        sharex_ui::a11y::button(div().id("pe-opt-brush"), tr(s::OptionsBuilder_BrushPresetPickerTip))
            .relative()
            .flex_none()
            .h(px(30.0))
            .px(px(4.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .hover(|s| s.bg(hsla(c::HOVER)))
            .bar_tip(tr(s::OptionsBuilder_BrushPresetPickerTip))
            .on_click(cx.listener(|v, _, window, cx| {
                if v.tools.busy {
                    return;
                }
                // `ShowAt` moves the keyboard into the flyout.
                let focus = v.options.brush.focus.get_or_insert_with(|| cx.focus_handle()).clone();
                v.options.brush.open = true;
                window.focus(&focus, cx);
                cx.notify();
            }))
            .child(tip_stack)
            .child(icon(icons::CHEVRON_DOWN, 10.0, c::TEXT))
            .children(flyout)
            .into_any_element()
    }

    /// The flyout's sliders, made when it opens.
    fn brush_rows(&mut self, cx: &mut Context<Self>) {
        if self.options.brush.rows.is_none() {
            let row = |cx: &mut Context<Self>| Row { slider: controls::SliderState::default(), slider_focus: cx.focus_handle().tab_stop(true) };
            self.options.brush.rows = Some([row(cx), row(cx)]);
        }
    }

    /// Closes the flyout; its number boxes are made again with the tool's values when it opens next.
    pub(crate) fn close_brush_picker(&mut self) {
        if !self.options.brush.open {
            return;
        }
        // The keyboard comes back to the window when the flyout's control it was in goes (the window's
        // `on_focus_lost`); a close with the window at hand gives it back at once ([`Self::close_brush_picker_in`]).
        self.options.brush.open = false;
        self.options.brush.rows = None;
        self.drop_number_boxes(&[RANGES[SIZE].2, RANGES[HARDNESS].2]);
    }

    /// Closes the flyout from an event that has the window, giving the keyboard back to the window at once if it was
    /// in the flyout, so the next key reaches the editor before the flyout is drawn away.
    pub(crate) fn close_brush_picker_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_keyboard = self.brush_focus_order().iter().any(|h| h.is_focused(window));
        self.close_brush_picker();
        if had_keyboard {
            let root = self.focus.clone();
            window.focus(&root, cx);
        }
    }

    /// The flyout's tab order: its own handle, the `Form()` rows' slider and box, then the presets.
    fn brush_focus_order(&self) -> Vec<gpui::FocusHandle> {
        let mut out: Vec<gpui::FocusHandle> = self.options.brush.focus.iter().cloned().collect();
        if let Some(rows) = &self.options.brush.rows {
            for (which, row) in rows.iter().enumerate() {
                out.push(row.slider_focus.clone());
                out.extend(self.options.brush.box_focus[which].iter().cloned());
            }
        }
        out.extend(self.options.brush.presets_focus.iter().cloned());
        out
    }

    /// Whether one of the flyout's own controls has the keyboard ([`Self::brush_focus_order`]); its keys are the
    /// flyout's then, and not while the preset list's scroll bar menu has them.
    fn brush_has_keyboard(&self, window: &Window) -> bool {
        self.brush_focus_order().iter().any(|h| h.is_focused(window))
    }

    /// Tab and Shift+Tab go round the flyout's controls (a popup is a focus scope of its own).
    fn brush_tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order = self.brush_focus_order();
        // The flyout's own handle is where the keyboard lands on opening, not a stop.
        if !order.is_empty() && self.options.brush.focus.is_some() {
            order.remove(0);
        }
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|h| h.is_focused(window));
        let next = match (at, back) {
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
            (None, false) => 0,
            (None, true) => order.len() - 1,
        };
        window.focus(&order[next], cx);
        // Tab is keyboard navigation: the control shows its focus adorner, and a text box selects its text.
        sharex_ui::focus::tabbed(window, cx);
    }

    /// `Flyout { Placement = BottomEdgeAlignedLeft }` of a 270 wide panel: the `Form()` rows, a divider and the
    /// presets 52 apart in a scroller at most 240 high, 8 between them.
    fn brush_flyout(&mut self, preset: &BrushPreset, size: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.brush_rows(cx);
        let presets_scroll = sharex_ui::focus::keyed_scroll("pe-brush-presets", window, cx);
        while self.options.brush.presets_focus.len() < self.brush_presets.len() {
            let handle = cx.focus_handle().tab_stop(true);
            self.options.brush.presets_focus.push(handle);
        }
        let values = [size as f64, (preset.hardness * 100.0) as f64];
        let labels = [tr(s::PropertiesPanel_SizeColon), tr(s::OptionsBuilder_HardnessColon)];
        // The `Auto` column: as wide as the wider label.
        let family = sharex_ui::Theme::get(cx).font_family;
        let label_width = labels.iter().map(|l| text_width(l, family, window)).fold(0.0, f32::max).ceil();
        let mut rows: Vec<AnyElement> = Vec::new();
        for which in [SIZE, HARDNESS] {
            rows.push(self.brush_row(which, labels[which], label_width, values[which], window, cx));
        }
        let scale = window.scale_factor();
        let palette = crate::controls::editor_palette(cx);
        let presets: Vec<BrushPreset> = self.brush_presets.clone();
        let cells: Vec<AnyElement> = presets
            .into_iter()
            .enumerate()
            .map(|(n, p)| {
                let tip = self.options.brush.preset_tip(&p, 30.0, scale);
                let name = p.name.clone();
                let label = crate::options_bar::format_number(p.size as f64, "0");
                div()
                    .size(px(52.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        sharex_ui::a11y::button(div().id(ElementId::named_usize("pe-brush-preset", n)), name.clone())
                            .when_some(self.options.brush.presets_focus.get(n).cloned(), |d, f| d.track_focus(&f))
                            .size(px(50.0))
                            .p(px(4.0))
                            .rounded(px(3.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            // The 44 high tip and size don't fit the 42 inside the padding: Avalonia gives no negative
                            // offset, so they start at the top.
                            .justify_start()
                            .hover(|s| s.bg(hsla(c::HOVER)))
                            .tip_styled(name, crate::window::tooltip_style())
                            .on_click(cx.listener(move |v, _, window, cx| {
                                // `set(preset.Clone())`, its size, then the flyout hides.
                                v.close_brush_picker_in(window, cx);
                                v.set_tool_option("brush", OptionValue::Brush(p.clone()), window, cx);
                            }))
                            .relative()
                            .children(self.options.brush.presets_focus.get(n).map(|f| sharex_ui::focus::adorner_for(f, &palette)))
                            .child(tip_element(tip, 30.0))
                            .child(div().text_size(px(10.0)).line_height(px(14.0)).text_color(hsla(c::TEXT_DIM)).child(label)),
                    )
                    .into_any_element()
            })
            .collect();
        let panel = div()
            .w(px(270.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().flex_col().gap(px(8.0)).children(rows))
            .child(div().h(px(1.0)).bg(hsla(c::DIVIDER)))
            .child(
                div()
                    .id("pe-brush-presets")
                    .max_h(px(240.0))
                    .overflow_y_scroll()
                    .track_scroll(&presets_scroll)
                    .child(div().flex().flex_wrap().children(cells))
                    .vertical_scroll_bar(&presets_scroll, cx),
            );
        let focus = self.options.brush.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        div().absolute().top_full().left_0().child(
            sharex_ui::dismiss::popup(
                gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                    // A popup with tab stops: their focus adorners are painted over it.
                    sharex_ui::focus::layer(4, div())
                        .id("pe-brush-flyout")
                        .track_focus(&focus)
                        .occlude()
                        // Escape closes the flyout (light dismiss) and gives the keyboard back to the window.
                        .capture_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
                            if e.keystroke.key == "escape" && v.brush_has_keyboard(window) {
                                cx.stop_propagation();
                                v.close_brush_picker_in(window, cx);
                                cx.notify();
                            }
                        }))
                        // Tab stays in the flyout: before the window's own Tab (`TogglePanels`) hears it.
                        .capture_action(cx.listener(|v, _: &sharex_ui::focus::FocusNextControl, window, cx| {
                            if v.brush_has_keyboard(window) {
                                cx.stop_propagation();
                                v.brush_tab(false, window, cx);
                            }
                        }))
                        .capture_action(cx.listener(|v, _: &sharex_ui::focus::FocusPreviousControl, window, cx| {
                            if v.brush_has_keyboard(window) {
                                cx.stop_propagation();
                                v.brush_tab(true, window, cx);
                            }
                        }))
                        .p(px(crate::options_bar::FLYOUT_PADDING))
                        .rounded(px(3.0))
                        .scaled_border(1.0)
                        .border_color(hsla(c::GUTTER))
                        .bg(hsla(c::MENU))
                        .text_size(px(12.0))
                        .text_color(hsla(c::TEXT))
                        .child(panel),
                ),
            )
            .with_priority(4),
        )
    }

    /// A `Form()` row of `SliderNumber` on the bar's number box for the row's option.
    fn brush_row(&mut self, which: usize, label: &str, label_width: f32, value: f64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(rows) = self.options.brush.rows.as_ref() else { return div().into_any_element() };
        let (slider_state, slider_focus) = (rows[which].slider.clone(), rows[which].slider_focus.clone());
        let (min, max, id) = RANGES[which];
        let row = self.slider_number_row(id, label, label_width, value, min, max, &slider_state, &slider_focus, true, window, cx);
        self.options.brush.box_focus[which] = self.number_box_focus(id, cx);
        row
    }
}

/// The width of `text` in the editor's 12px font.
pub(crate) fn text_width(text: &str, family: &'static str, window: &mut Window) -> f32 {
    let font = sharex_ui::fonts::font(family);
    let run = gpui::TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().shape_line(gpui::SharedString::from(text.to_owned()), px(12.0), &[run], None).width)
}
