//! The Properties panel (#122 part 5c, `PropertiesPanel.cs`): the document's or the active layer's properties, by
//! kind: the document, pixel layers, the mask being edited, smart objects, frames, fill, adjustment, artboard, text
//! and shape layers.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, FocusHandle, FontWeight, SharedString, Window, div, px};
use sharex_l10n::{Key, photo_editor as s, tr};
use sharex_photo_editor::string_format;
use sharex_photo_editor::color::Color;
use sharex_photo_editor::commands::{CommandOutcome, MaskMode};
use sharex_photo_editor::geometry::Matrix;
use sharex_photo_editor::imaging::mask_ops;
use sharex_photo_editor::kinds::FillKind;
use sharex_photo_editor::shape::StrokePosition;
use sharex_photo_editor::text::TextAlignment;
use sharex_photo_editor::layer::{Layer, LayerContent};
use sharex_photo_editor::tools::dotnet_fixed;
use sharex_ui::hsla;

use crate::controls;
use crate::window::PhotoEditorWindow;
use sharex_ui::text_undo::SetText as _;

/// How long slider changes settle before they are one history step (`_commitTimer`).
const SETTLE_MS: u64 = 600;

/// The number boxes the panel has, by id: (min, max, step, format), as the C# makes them.
pub(crate) const NUMBERS: [(&str, f64, f64, f64, &str); 11] = [
    ("pe-prop-frame-stroke", 0.0, 100.0, 1.0, "0"),
    ("pe-prop-fill-angle", -180.0, 180.0, 1.0, "0"),
    ("pe-prop-fill-scale", 1.0, 1000.0, 1.0, "0"),
    ("pe-prop-text-size", 1.0, 1296.0, 0.5, "0.#"),
    ("pe-prop-text-leading", 0.5, 5.0, 0.05, "0.00"),
    ("pe-prop-text-tracking", -1000.0, 10000.0, 10.0, "0"),
    ("pe-prop-shape-width", 0.0, 200.0, 0.5, "0.#"),
    ("pe-prop-art-w", 1.0, 30000.0, 1.0, "0"),
    ("pe-prop-art-h", 1.0, 30000.0, 1.0, "0"),
    ("pe-prop-art-x", -30000.0, 30000.0, 1.0, "0"),
    ("pe-prop-art-y", -30000.0, 30000.0, 1.0, "0"),
];

/// The text alignments in the order of the combo (`Enum.GetValues<TextAlignment>`).
const ALIGNMENTS: [(TextAlignment, Key); 4] = [
    (TextAlignment::Left, s::Enum_TextAlignment_Left),
    (TextAlignment::Center, s::Enum_TextAlignment_Center),
    (TextAlignment::Right, s::Enum_TextAlignment_Right),
    (TextAlignment::Justify, s::Enum_TextAlignment_Justify),
];

/// The stroke positions in the order of the combo (`Enum.GetValues<StrokePosition>`).
const STROKE_POSITIONS: [(StrokePosition, Key); 3] =
    [(StrokePosition::Outside, s::Enum_StrokePosition_Outside), (StrokePosition::Inside, s::Enum_StrokePosition_Inside), (StrokePosition::Center, s::Enum_StrokePosition_Center)];

/// A float in .NET's `0.#`: rounded as .NET rounds a float (7 significant digits first), the `.0` of a whole number
/// left out.
fn one_decimal(v: f32) -> String {
    let text = dotnet_fixed(v, 1);
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

/// The size and the position under it, from width, height, left and top.
fn size_and_place([w, h, x, y]: [String; 4]) -> String {
    format!("{}\n{}", string_format(tr(s::PropertiesPanel_Size), &[&w, &h]), string_format(tr(s::PropertiesPanel_Position), &[&x, &y]))
}

/// A shape's path bounds as the panel shows them (`{0:0.#}`).
pub(crate) fn shape_bounds_text(left: f32, top: f32, width: f32, height: f32) -> String {
    size_and_place([width, height, left, top].map(one_decimal))
}

/// The fill kinds in the order of the combo (`Enum.GetValues<FillKind>`).
const FILL_KINDS: [(FillKind, Key); 3] = [(FillKind::SolidColor, s::Enum_FillKind_SolidColor), (FillKind::Gradient, s::Enum_FillKind_Gradient), (FillKind::Pattern, s::Enum_FillKind_Pattern)];

/// The panel's controls and its history step waiting for the changes to settle.
#[derive(Default)]
pub(crate) struct PropertiesPanel {
    sliders: HashMap<&'static str, (controls::SliderState, FocusHandle)>,
    combos: HashMap<&'static str, Rc<Cell<f32>>>,
    open_combo: Option<&'static str>,
    /// The document and layer the controls were made for: another one gets new controls (`Refresh` rebuilds them).
    shown_for: Option<(u64, Option<sharex_photo_editor::layer::LayerId>, bool)>,
    /// An adjustment layer's editor, made for the layer shown, and the settings it edits.
    adjustment_form: Option<(gpui::Entity<crate::form::FormView>, Rc<std::cell::RefCell<sharex_photo_editor::adjustment::AdjustmentSettings>>)>,
    /// What Match Color's editor was made for ([`match_key`]): another history step (a command, an undo, a selection
    /// changed), a selection made or dropped, or another name (Save As) makes it again, as C#'s `Commit`,
    /// `AfterHistoryChange` and saving refresh the panels. The panel's own recorded change doesn't
    /// (`RefreshPanelsExcept(this)`).
    adjustment_revision: Option<MatchKey>,
    /// The text layer's content box and its change subscription, made for the layer shown.
    text_area: Option<(gpui::Entity<gpui::component::input::TextareaState>, gpui::Subscription)>,
    /// `_pendingHistory`, recorded once no change came for [`SETTLE_MS`].
    pending: Option<String>,
    generation: u64,
    drawn: bool,
    /// The bounds of the pixel layer's content, and the document, layer and state they were read from.
    raster_bounds: Option<((u64, sharex_photo_editor::layer::LayerId, u64, u64), Option<(i32, i32, i32, i32)>)>,
}

impl PhotoEditorWindow {
    /// Drops an adjustment layer's editor made for document `doc_id`, which is closing, with its images, whether or not
    /// the panel shows.
    pub(crate) fn release_properties_for(&mut self, doc_id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.properties.shown_for.is_some_and(|(id, _, _)| id == doc_id) {
            self.properties.shown_for = None;
            if let Some((form, _)) = self.properties.adjustment_form.take() {
                form.read(cx).release_images(window);
            }
        }
    }
}

impl PropertiesPanel {
    pub(crate) fn begin_frame(&mut self) {
        self.drawn = false;
    }

    /// A panel not drawn this frame ends its sliders' drags and closes its list. Behind another tab of a dock that
    /// shows (`dock_shown`), it hands back its adjustment editor to drop: shown again, it is made anew, as C#'s panel
    /// refreshes when its tab is selected. The whole dock hidden keeps it, as C# keeps the panel.
    pub(crate) fn end_frame(&mut self, dock_shown: bool, cx: &mut gpui::App) -> Option<gpui::Entity<crate::form::FormView>> {
        if !self.drawn {
            for (slider, _) in self.sliders.values() {
                slider.end_drag();
            }
            self.open_combo = None;
            if dock_shown {
                return self.adjustment_form.take().map(|(form, _)| form);
            }
            // Kept while the dock is hidden, its open list closes.
            if let Some((form, _)) = &self.adjustment_form {
                let form = form.clone();
                cx.defer(move |cx| form.update(cx, |form, cx| form.close_lists(cx)));
            }
        }
        None
    }
}

/// When the Properties panel's Match Color editor is made again: the document's current history step, whether it
/// has a selection, and its name.
type MatchKey = (Option<sharex_photo_editor::EntryId>, bool, String);

fn match_key(doc: &sharex_photo_editor::PhotoDocument) -> MatchKey {
    (doc.history().current().map(|e| e.id()), doc.has_selection(), doc.display_name())
}

/// The text of a resolution (`{0:0} ppi`).
pub(crate) fn resolution_text(resolution: f32) -> String {
    tr(s::PropertiesPanel_Resolution).replace("{0:0}", &dotnet_fixed(resolution, 0))
}

/// A pixel layer's opaque bounds as the panel shows them, or "Empty layer".
pub(crate) fn bounds_text(bounds: Option<(i32, i32, i32, i32)>) -> String {
    match bounds {
        Some((x, y, w, h)) => size_and_place([w, h, x, y].map(|v| v.to_string())),
        None => tr(s::PropertiesPanel_EmptyLayer).to_string(),
    }
}

fn header(text: impl Into<SharedString>) -> AnyElement {
    // `Text(text, 13, true)`: Avalonia's 13 px line is 18 high (17.3 rounded up).
    div().text_size(px(13.0)).line_height(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(text.into()).into_any_element()
}

fn text(t: impl Into<SharedString>) -> AnyElement {
    div().child(t.into()).into_any_element()
}

/// `Row(...)`: a horizontal stack 6 apart.
fn row(children: Vec<AnyElement>) -> AnyElement {
    div().flex().items_center().gap(px(6.0)).children(children).into_any_element()
}

/// Fluent's `Separator` in the stack: a 1 px line, the stack's spacing around it (measured on the reference).
fn separator() -> AnyElement {
    div().h(px(1.0)).bg(hsla(sharex_theme::photo_editor::colors::DIVIDER)).into_any_element()
}

impl PhotoEditorWindow {
    /// `Changed(history)`: the canvas drawn again now, and one history step once the changes settle.
    fn property_changed(&mut self, history: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.active {
            self.docs[i].doc.invalidate(None);
        }
        self.properties.pending = Some(history.to_string());
        self.properties.generation += 1;
        let generation = self.properties.generation;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(SETTLE_MS)).await;
            let _ = this.update(cx, |v, cx| {
                if v.properties.generation != generation {
                    return;
                }
                // `Doc.History.Push`: on the document active then, and `RefreshPanelsExcept(this)`: the panel's own
                // editor stays as it is.
                if let (Some(name), Some(i)) = (v.properties.pending.take(), v.active) {
                    // Only a Match Color editor made for this document and up to date with it is kept: one waiting
                    // to be made again (a selection changed while the panel was hidden) still is.
                    let current = v.properties.adjustment_revision.is_some()
                        && v.properties.shown_for.is_some_and(|(id, _, _)| id == v.docs[i].id)
                        && v.properties.adjustment_revision == Some(match_key(&v.docs[i].doc));
                    v.docs[i].doc.commit(&name);
                    if current {
                        v.properties.adjustment_revision = Some(match_key(&v.docs[i].doc));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `Editor.Commit(name)` after `change` on the active layer.
    fn commit_layer(&mut self, name: Key, change: impl FnOnce(&mut Layer), window: &mut Window, cx: &mut Context<Self>) {
        self.run_panel(
            move |doc| {
                let Some(layer) = doc.active_mut() else { return Ok(CommandOutcome::Nothing) };
                change(layer);
                doc.invalidate(None);
                doc.commit(tr(name));
                Ok(CommandOutcome::Committed(name))
            },
            window,
            cx,
        );
    }

    /// A Properties panel number box's new value (from its box or its slider).
    pub(crate) fn property_number(&mut self, id: &'static str, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let Some(layer) = self.docs[i].doc.active_mut() else { return };
        let history = match (id, &mut layer.content) {
            ("pe-prop-frame-stroke", LayerContent::Frame(frame)) => {
                frame.stroke_width = value as f32;
                if frame.stroke_color.a == 0 {
                    frame.stroke_color = Color::BLACK;
                }
                s::PropertiesPanel_FrameStroke
            }
            ("pe-prop-fill-angle", LayerContent::Fill(fill)) => {
                fill.gradient.angle = value as f32;
                s::PropertiesPanel_ChangeFill
            }
            ("pe-prop-fill-scale", LayerContent::Fill(fill)) => {
                fill.pattern_scale = value as f32 / 100.0;
                s::PropertiesPanel_ChangeFill
            }
            ("pe-prop-text-size", LayerContent::Text(text)) => {
                text.font_size = value as f32;
                s::EditorCommands_SetFontSize
            }
            ("pe-prop-text-leading", LayerContent::Text(text)) => {
                text.leading = value as f32;
                s::PropertiesPanel_SetLeading
            }
            ("pe-prop-text-tracking", LayerContent::Text(text)) => {
                text.tracking = value as f32;
                s::PropertiesPanel_SetTracking
            }
            ("pe-prop-shape-width", LayerContent::Shape(shape)) => {
                shape.stroke_width = value as f32;
                s::PropertiesPanel_SetStrokeWidth
            }
            (_, LayerContent::Group(group)) if id.starts_with("pe-prop-art-") => {
                // `Apply`: the four boxes make the bounds (`SKRectI.Create(x, y, w, h)`).
                let Some(b) = group.artboard_bounds else { return };
                let (mut x, mut y, mut w, mut h) = (b.left, b.top, b.width(), b.height());
                let v = value as i32;
                match id {
                    "pe-prop-art-w" => w = v,
                    "pe-prop-art-h" => h = v,
                    "pe-prop-art-x" => x = v,
                    _ => y = v,
                }
                group.artboard_bounds = Some(sharex_photo_editor::geometry::RectI::new(x, y, x + w, y + h));
                s::PropertiesPanel_ResizeArtboard
            }
            _ => return,
        };
        self.property_changed(tr(history), window, cx);
    }

    fn property_slider(&mut self, id: &'static str, name: &str, value: f64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (min, max, step, format) = NUMBERS.iter().find(|(n, ..)| *n == id).map(|(_, a, b, c, d)| (*a, *b, *c, *d)).unwrap_or((0.0, 100.0, 1.0, "0"));
        let (slider, focus) = self.properties.sliders.entry(id).or_insert_with(|| (controls::SliderState::default(), cx.focus_handle().tab_stop(true))).clone();
        let enabled = !self.tools.busy;
        self.slider_number(id, name, value, min, max, step, format, &slider, &focus, enabled, window, cx)
    }

    /// A colour button: a `width` × `height` swatch that opens the picker, then `done` with the colour picked.
    fn property_color_button(
        &mut self,
        id: &'static str,
        color: Option<Color>,
        (width, height): (f32, f32),
        title: &'static str,
        initial: Color,
        done: impl Fn(&mut Self, Color, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let swatch = div().w(px(width)).h(px(height)).map(|d| match color {
            Some(c) => d.bg(hsla(crate::controls::color8(c))),
            None => d,
        });
        let done = Rc::new(done);
        // At its own width, as a Fluent button sits at the left of a stretching cell.
        let button = controls::button_frame(id, title, None)
            .child(swatch)
            .on_click(cx.listener(move |v, _, window, cx| {
                let Some(handle) = PhotoEditorWindow::handle(window) else { return };
                let done = done.clone();
                let add = crate::color_panels::add_to_swatches(handle);
                let _ = v;
                crate::color_picker::pick_color_with_swatches(window.window_handle(), initial, title, Some(add), move |picked, cx| {
                    if let Some(c) = picked {
                        let _ = handle.update(cx, |v, window, cx| done(v, c, window, cx));
                    }
                }, cx);
            }));
        div().flex().child(button).into_any_element()
    }

    fn property_button(&self, id: &'static str, label: impl Into<SharedString>, on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        controls::button(id, label, None).on_click(cx.listener(move |v, _, window, cx| on_click(v, window, cx))).into_any_element()
    }

    /// The panel (`Refresh`): built from the document and its active layer every frame.
    pub(crate) fn properties_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.properties.drawn = true;
        // Another document, layer or mask view: the controls are made anew, so a drag on the old slider ends and a
        // number box being typed in shows the new layer's value.
        let shown = self.active.map(|i| (self.docs[i].id, self.docs[i].doc.active().map(|l| l.id()), self.docs[i].doc.editing_mask));
        if shown != self.properties.shown_for {
            self.properties.shown_for = shown;
            for (slider, _) in self.properties.sliders.values() {
                slider.end_drag();
            }
            self.properties.sliders.clear();
            self.properties.open_combo = None;
            self.properties.text_area = None;
            if let Some((form, _)) = self.properties.adjustment_form.take() {
                form.read(cx).release_images(window);
            }
            let ids: Vec<&str> = NUMBERS.iter().map(|(id, ..)| *id).collect();
            self.drop_number_boxes(&ids);
        }
        let mut items: Vec<AnyElement> = Vec::new();
        match self.active {
            None => items.push(text(tr(s::PropertiesPanel_NoDocument))),
            Some(i) => {
                let doc = &self.docs[i].doc;
                let layer = doc.active();
                let editing_mask = doc.editing_mask && layer.is_some_and(|l| l.mask.is_some());
                let kind = layer.map(|l| match &l.content {
                    LayerContent::Raster(_) => 0,
                    LayerContent::Fill(_) => 1,
                    LayerContent::SmartObject(_) => 2,
                    LayerContent::Frame(_) => 3,
                    LayerContent::Adjustment(_) => 4,
                    LayerContent::Group(g) if g.is_artboard() => 5,
                    LayerContent::Text(_) => 6,
                    LayerContent::Shape(_) => 7,
                    LayerContent::Group(_) => 8,
                });
                if editing_mask {
                    self.mask_properties(&mut items, cx);
                } else {
                    match kind {
                        Some(0) => self.raster_properties(&mut items, cx),
                        Some(1) => self.fill_properties(&mut items, window, cx),
                        Some(2) => self.smart_properties(&mut items, cx),
                        Some(3) => self.frame_properties(&mut items, window, cx),
                        Some(4) => self.adjustment_properties(&mut items, window, cx),
                        Some(5) => self.artboard_properties(&mut items, window, cx),
                        Some(6) => self.text_properties(&mut items, window, cx),
                        Some(7) => self.shape_properties(&mut items, window, cx),
                        _ => self.document_properties(&mut items, cx),
                    }
                }
                // Layer Style... under every layer's but an adjustment layer's, and not under the mask's (`BuildMask`
                // returns before it).
                if !editing_mask && kind.is_some_and(|k| k != 4) {
                    items.push(separator());
                    items.push(div().flex().child(self.property_button("pe-prop-style", tr(s::EditorCommands_LayerStyleEllipsis), |v, window, cx| v.layer_style(window, cx), cx)).into_any_element());
                }
            }
        }
        let scroll = self.properties_scroll();
        let content = sharex_ui::focus::scroll_viewer(div(), &scroll)
            .id("pe-properties")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            // `StackPanel { Spacing = 8, Margin = 8 }`, the margin as padding so the scroll extent counts it.
            .child(div().p(px(8.0)).flex().flex_col().gap(px(8.0)).children(items));
        sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(content), &scroll, cx).into_any_element()
    }

    fn properties_scroll(&self) -> gpui::ScrollHandle {
        self.dock.properties_scroll.clone()
    }

    /// `BuildAdjustment`: the kind's editor, its changes settling into "Modify {kind}", then Clip to Layer Below.
    fn adjustment_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc_id = self.docs[i].id;
        let Some(layer) = self.docs[i].doc.active() else { return };
        let LayerContent::Adjustment(adjustment) = &layer.content else { return };
        let (layer_id, settings, clipped) = (layer.id(), adjustment.settings.clone(), layer.is_clipped);
        let kind = settings.kind;
        items.push(header(kind.name()));
        // The editors of Levels, Curves and the other kinds with editors of their own come with parts 8b and 8c.
        if crate::adjustment_editor::PORTED_KINDS.contains(&kind) {
            // Settings changed elsewhere (an undo, the History panel): the editor is made again from the layer's, as
            // `Refresh` builds it. Not while the panel's own change waits to be recorded.
            let revision = Some(match_key(&self.docs[i].doc));
            let stale_settings = self.properties.pending.is_none() && self.properties.adjustment_form.as_ref().is_some_and(|(_, shared)| *shared.borrow() != settings);
            // Match Color's editor reads the selection (Use Selection in Target and its measure).
            let stale_selection = kind == sharex_photo_editor::adjustment::AdjustmentKind::MatchColor && revision != self.properties.adjustment_revision;
            if (stale_settings || stale_selection)
                && let Some((form, _)) = self.properties.adjustment_form.take()
            {
                form.read(cx).release_images(window);
            }
            self.properties.adjustment_revision = revision;
            if self.properties.adjustment_form.is_none() {
                let Some(handle) = PhotoEditorWindow::handle(window) else { return };
                // `Editor.View?.Composite`: the image as shown.
                let histograms = self.docs[i].display.composite().map(crate::adjustment_editor::histograms_of);
                let source = self.docs[i].display.composite().map(|c| Rc::new(c.clone()));
                let match_color = if kind == sharex_photo_editor::adjustment::AdjustmentKind::MatchColor { self.match_context(true) } else { None };
                let host = crate::adjustment_editor::Host { editor: handle, foreground: self.foreground, background: self.background, source, match_color, live: true };
                let shared = Rc::new(std::cell::RefCell::new(settings));
                let (for_change, kept) = (shared.clone(), shared.clone());
                let changed: crate::adjustment_editor::Changed = Rc::new(move |cx| {
                    let settings = for_change.borrow().clone();
                    // The form is in the editor's window, which is busy with the event: after it.
                    cx.defer(move |cx| {
                    let _ = handle.update(cx, move |v, window, cx| {
                        let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) else { return };
                        let Some(LayerContent::Adjustment(a)) = entry.doc.find_layer_mut(layer_id).map(|l| &mut l.content) else { return };
                        a.settings = settings;
                        let name = tr(s::PropertiesPanel_ModifyAdjustment).replacen("{0}", kind.name(), 1);
                        v.property_changed(&name, window, cx);
                    });
                    });
                });
                let view = cx.entity().downgrade();
                let shortcuts: crate::form::Shortcuts = Rc::new(move |e, window, cx| view.update(cx, |v, cx| v.open_menu_is_none() && v.run_shortcut(e, window, cx)).unwrap_or(false));
                let form = crate::form::FormView::build(window, cx, move |form, window, cx| {
                    crate::adjustment_editor::build(form, shared, changed, histograms, host, window, cx);
                    form.shortcuts_first(shortcuts);
                });
                // `s.Gradient ??= ...` and a first measure write to the layer's own settings, as C#'s editor edits them
                // in place; the canvas is drawn again with them.
                let built = kept.borrow().clone();
                if let Some(LayerContent::Adjustment(a)) = self.docs[i].doc.find_layer_mut(layer_id).map(|l| &mut l.content)
                    && a.settings != built
                {
                    a.settings = built;
                    self.docs[i].doc.invalidate(None);
                    window.on_next_frame(|window, _| window.refresh());
                }
                self.properties.adjustment_form = Some((form, kept));
            }
            if let Some((form, _)) = self.properties.adjustment_form.clone() {
                items.push(form.into_any_element());
                // The room the editor leaves under itself: another 8 in the stack.
                if crate::adjustment_editor::trailing_gap(kind) > 0.0 {
                    items.push(div().into_any_element());
                }
            }
        }
        items.push(self.property_check("pe-prop-clip", tr(s::PropertiesPanel_ClipToLayerBelow), clipped, |v, on, window, cx| {
            v.commit_layer(s::PropertiesPanel_ClippingMask, move |l| l.is_clipped = on, window, cx);
        }, cx));
    }

    /// `BuildDocument`.
    fn document_properties(&mut self, items: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let size = tr(s::PropertiesPanel_DocumentSize).replace("{0}", &doc.width().to_string()).replace("{1}", &doc.height().to_string());
        let resolution = resolution_text(doc.resolution);
        items.push(header(tr(s::PropertiesPanel_Document)));
        items.push(text(size));
        items.push(text(resolution));
        let image = self.property_button("pe-prop-image-size", tr(s::EditorCommands_ImageSizeEllipsis), |v, window, cx| v.execute("image.imageSize", window, cx), cx);
        let canvas = self.property_button("pe-prop-canvas-size", tr(s::EditorCommands_CanvasSizeEllipsis), |v, window, cx| v.execute("image.canvasSize", window, cx), cx);
        items.push(row(vec![image, canvas]));
    }

    /// `BuildRaster`.
    fn raster_properties(&mut self, items: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let Some(layer) = self.active_doc().and_then(|d| d.active()) else { return };
        let Some(raster) = layer.as_raster() else { return };
        let (background, has_mask) = (layer.is_background, layer.mask.is_some());
        // Read again after a recorded change only, as C#'s `Refresh` does: it goes over every pixel of the layer.
        let entry = &self.docs[self.active.unwrap_or_default()];
        let key = (entry.id, layer.id(), entry.doc.history().revision(), entry.doc.state_generation());
        let bounds = match self.properties.raster_bounds {
            Some((shown, bounds)) if shown == key => bounds,
            _ => {
                let b = raster.opaque_bounds();
                (!b.is_empty()).then(|| (b.left, b.top, b.width(), b.height()))
            }
        };
        self.properties.raster_bounds = Some((key, bounds));
        items.push(header(tr(if background { s::LayerNames_Background } else { s::PropertiesPanel_PixelLayer })));
        items.push(text(bounds_text(bounds)));
        if background {
            items.push(self.left(self.property_button("pe-prop-to-layer", tr(s::PropertiesPanel_ConvertToLayer), |v, window, cx| v.execute("layer.fromBackground", window, cx), cx)));
        }
        items.push(self.left(self.property_button("pe-prop-smart", tr(s::EditorCommands_ConvertToSmartObject), |v, window, cx| v.execute("layer.smart.convert", window, cx), cx)));
        if !has_mask {
            items.push(self.left(self.property_button("pe-prop-add-mask", tr(s::PropertiesPanel_AddMask), |v, window, cx| v.run_panel(|d| Ok(d.add_mask(MaskMode::RevealAll)), window, cx), cx)));
        }
    }

    /// A button at its own width in the stack (`HorizontalAlignment.Left` of a Fluent button).
    fn left(&self, element: AnyElement) -> AnyElement {
        div().flex().child(element).into_any_element()
    }

    /// `BuildMask`: while the mask is being edited.
    fn mask_properties(&mut self, items: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let enabled = self.active_doc().and_then(|d| d.active()).is_some_and(|l| l.mask_enabled);
        items.push(header(tr(s::EditorCommands_LayerMask)));
        items.push(div().child(tr(s::PropertiesPanel_MaskEditHint)).into_any_element());
        let feather = self.property_button("pe-prop-mask-feather", tr(s::EditorCommands_FeatherEllipsis), |v, window, cx| v.feather_mask(window, cx), cx);
        let invert = self.property_button("pe-prop-mask-invert", tr(s::PropertiesPanel_Invert), |v, window, cx| {
            v.run_panel(
                |doc| {
                    let (w, h) = (doc.width(), doc.height());
                    let Some(layer) = doc.active_mut().filter(|l| l.mask.is_some()) else { return Ok(CommandOutcome::Nothing) };
                    layer.writable_mask(w, h).invert();
                    doc.invalidate(None);
                    doc.commit(tr(s::PropertiesPanel_InvertMask));
                    Ok(CommandOutcome::Committed(s::PropertiesPanel_InvertMask))
                },
                window,
                cx,
            )
        }, cx);
        let load = self.property_button("pe-prop-mask-load", tr(s::PropertiesPanel_LoadAsSelection), |v, window, cx| {
            v.run_panel(
                |doc| {
                    let Some(mask) = doc.active().and_then(|l| l.mask.as_ref()).map(|m| m.deep_clone()) else { return Ok(CommandOutcome::Nothing) };
                    doc.set_selection(Some(mask));
                    doc.commit(tr(s::EditorCommands_LoadSelection));
                    Ok(CommandOutcome::Committed(s::EditorCommands_LoadSelection))
                },
                window,
                cx,
            )
        }, cx);
        let apply = self.property_button("pe-prop-mask-apply", tr(s::PropertiesPanel_ApplyMask), |v, window, cx| v.execute("layer.mask.apply", window, cx), cx);
        let toggle_label = tr(if enabled { s::EditorCommands_Disable } else { s::PropertiesPanel_Enable });
        let toggle = self.property_button("pe-prop-mask-toggle", toggle_label, |v, window, cx| v.run_panel(|d| Ok(d.toggle_mask_enabled()), window, cx), cx);
        let delete = self.property_button("pe-prop-mask-delete", tr(s::PropertiesPanel_DeleteMask), |v, window, cx| v.execute("layer.mask.delete", window, cx), cx);
        items.push(row(vec![feather, invert]));
        items.push(row(vec![load, apply]));
        items.push(row(vec![toggle, delete]));
    }

    /// Feather... of the mask: a radius prompted for ("5"), the mask blurred by it.
    fn feather_mask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        crate::dialogs::prompt(handle.into(), tr(s::PropertiesPanel_FeatherMask).to_string(), tr(s::PropertiesPanel_RadiusPxColon).to_string(), "5".to_string(), move |text, cx| {
            // `float.TryParse(text, out radius) && radius > 0`.
            let Some(radius) = text.and_then(|t| t.trim().parse::<f32>().ok()).filter(|r| *r > 0.0) else { return };
            let _ = handle.update(cx, |v, window, cx| {
                // The document the prompt was opened on (the panel's `layer` and `doc`).
                let Some(i) = v.doc_index(id) else { return };
                let doc = &mut v.docs[i].doc;
                let (w, h) = (doc.width(), doc.height());
                let Some(layer) = doc.active_mut().filter(|l| l.mask.is_some()) else { return };
                mask_ops::blur(layer.writable_mask(w, h), radius);
                doc.invalidate(None);
                doc.commit(tr(s::PropertiesPanel_FeatherMask));
                let _ = window;
                cx.notify();
            });
        }, cx);
    }

    /// `BuildSmart`.
    fn smart_properties(&mut self, items: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let Some(LayerContent::SmartObject(smart)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let (w, h) = (smart.source.width(), smart.source.height());
        let filters: Vec<(String, bool)> = smart.filters.iter().map(|f| (f.name.clone(), f.enabled)).collect();
        items.push(header(tr(s::PropertiesPanel_SmartObject)));
        // English in C#; translated here.
        items.push(text(sharex_photo_editor::string_format(tr(s::PropertiesPanel_SmartObjectSource), &[&w.to_string(), &h.to_string()])));
        if !filters.is_empty() {
            items.push(header(tr(s::PropertiesPanel_SmartFilters)));
            for (n, (name, on)) in filters.into_iter().enumerate() {
                let view = cx.entity().downgrade();
                let check = controls::check_box(("pe-prop-filter", n), name, on, move |value, window, cx| {
                    let _ = view.update(cx, |v, cx| {
                        v.commit_layer(s::PropertiesPanel_ToggleSmartFilter, move |l| {
                            if let LayerContent::SmartObject(smart) = &mut l.content
                                && let Some(f) = smart.filters.get_mut(n)
                            {
                                f.enabled = value;
                            }
                        }, window, cx);
                    });
                });
                let remove = controls::icon_button(("pe-prop-filter-remove", n), tr(s::PropertiesPanel_DeleteSmartFilterTip), sharex_icons::photo_editor::CLOSE, 10.0, (20.0, 20.0), false)
                    .tip_styled(tr(s::PropertiesPanel_DeleteSmartFilterTip), crate::window::tooltip_style())
                    .on_click(cx.listener(move |v, _, window, cx| {
                        v.commit_layer(s::PropertiesPanel_DeleteSmartFilter, move |l| {
                            if let LayerContent::SmartObject(smart) = &mut l.content
                                && n < smart.filters.len()
                            {
                                smart.filters.remove(n);
                            }
                        }, window, cx);
                    }));
                let check = div().min_h(px(32.0)).flex().items_center().child(check).into_any_element();
                items.push(row(vec![check, remove.into_any_element()]));
            }
        }
        let reset = self.property_button("pe-prop-reset-transform", tr(s::PropertiesPanel_ResetTransform), |v, window, cx| {
            v.commit_layer(s::PropertiesPanel_ResetTransform, |l| {
                if let LayerContent::SmartObject(smart) = &mut l.content {
                    smart.transform = Matrix::IDENTITY;
                }
            }, window, cx)
        }, cx);
        let rasterize = self.property_button("pe-prop-rasterize", tr(s::EditorCommands_Rasterize), |v, window, cx| v.execute("layer.rasterize", window, cx), cx);
        items.push(row(vec![reset, rasterize]));
    }

    /// `BuildFrame`.
    fn frame_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayerContent::Frame(frame)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let (w, h, full, stroke) = (frame.frame.width(), frame.frame.height(), frame.content.is_some(), frame.stroke_width);
        items.push(header(tr(s::PropertiesPanel_Frame)));
        let contents = tr(if full { s::PropertiesPanel_ContainsImage } else { s::PropertiesPanel_EmptyFrame });
        let size = string_format(tr(s::PropertiesPanel_Size), &[&dotnet_fixed(w, 0), &dotnet_fixed(h, 0)]);
        items.push(text(format!("{size}\n{contents}")));
        items.push(self.left(self.property_button("pe-prop-place", tr(s::PropertiesPanel_PlaceImageEllipsis), |v, window, cx| v.place_into_frame(window, cx), cx)));
        let label = tr(s::PropertiesPanel_StrokeColon);
        let slider = self.property_slider("pe-prop-frame-stroke", label, stroke as f64, window, cx);
        let family = sharex_ui::Theme::get(cx).font_family;
        let width = crate::brush_picker::text_width(label, family, window).ceil();
        // A `Form()` row: the label column, 10, then the slider and its box.
        items.push(div().flex().items_center().gap(px(10.0)).child(div().flex_none().w(px(width)).child(label)).child(div().flex_1().child(slider)).into_any_element());
    }

    /// `BuildFill`.
    fn fill_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayerContent::Fill(fill)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let fill = fill.clone();
        items.push(header(tr(s::PropertiesPanel_FillLayer)));
        // The kind: a change is a step at once, and the panel shows the new kind's controls.
        let kind_index = FILL_KINDS.iter().position(|(k, _)| *k == fill.fill_kind).unwrap_or(0);
        let kinds: Vec<SharedString> = FILL_KINDS.iter().map(|(_, n)| tr(*n).into()).collect();
        items.push(self.property_combo("pe-prop-fill-kind", kinds, kind_index, |v, n, window, cx| {
            let kind = FILL_KINDS[n].0;
            v.commit_layer(s::PropertiesPanel_ChangeFill, move |l| {
                if let LayerContent::Fill(f) = &mut l.content {
                    f.fill_kind = kind;
                }
            }, window, cx);
        }, window, cx));
        match fill.fill_kind {
            FillKind::SolidColor => {
                let button = self.property_color_button("pe-prop-fill-color", Some(fill.color), (60.0, 20.0), tr(s::EditorCommands_SolidColor), fill.color, |v, c, window, cx| {
                    v.commit_layer(s::PropertiesPanel_ChangeFill, move |l| {
                        if let LayerContent::Fill(f) = &mut l.content {
                            f.color = c;
                        }
                    }, window, cx);
                }, cx);
                items.push(self.left(button));
            }
            FillKind::Gradient => {
                let gradient = fill.gradient.clone();
                let edit = self.property_button("pe-prop-edit-gradient", tr(s::AdjustmentEditor_EditGradientEllipsis), move |v, window, cx| {
                    let angle = gradient.angle;
                    v.edit_gradient(gradient.clone(), window, cx, move |v, mut g, window, cx| {
                        // `g.Angle = fill.Gradient.Angle`.
                        g.angle = angle;
                        v.commit_layer(s::PropertiesPanel_ChangeFill, move |l| {
                            if let LayerContent::Fill(f) = &mut l.content {
                                f.gradient = g;
                            }
                        }, window, cx);
                    });
                }, cx);
                items.push(self.left(edit));
                items.push(self.property_slider("pe-prop-fill-angle", tr(s::PropertiesPanel_FillLayer), fill.gradient.angle as f64, window, cx));
            }
            FillKind::Pattern => {
                let patterns: Vec<_> = self.patterns().to_vec();
                // `fill.Pattern ??= Editor.Patterns[0]` when the panel is built: after the step that chose the kind,
                // so the canvas shows the first pattern and the step keeps none.
                if fill.pattern.is_none()
                    && let (Some(first), Some(i)) = (patterns.first().cloned(), self.active)
                {
                    let doc = &mut self.docs[i].doc;
                    if let Some(LayerContent::Fill(f)) = doc.active_mut().map(|l| &mut l.content) {
                        f.pattern = Some(first);
                    }
                    // This frame took the document's changes already, and a notify while drawing asks for no frame:
                    // the next frame is asked for once this one is done.
                    doc.invalidate(None);
                    window.on_next_frame(|window, _| window.refresh());
                }
                // `fill.Pattern ?? Editor.Patterns[0]`.
                let current = fill.pattern.as_ref().and_then(|p| patterns.iter().position(|q| q.name == p.name)).unwrap_or(0);
                let names: Vec<SharedString> = patterns.iter().map(|p| p.name.clone().into()).collect();
                items.push(self.property_combo("pe-prop-fill-pattern", names, current, move |v, n, window, cx| {
                    let Some(pattern) = v.patterns().get(n).cloned() else { return };
                    v.commit_layer(s::PropertiesPanel_ChangeFill, move |l| {
                        if let LayerContent::Fill(f) = &mut l.content {
                            f.pattern = Some(pattern);
                        }
                    }, window, cx);
                }, window, cx));
                items.push(self.property_slider("pe-prop-fill-scale", tr(s::PropertiesPanel_FillLayer), (fill.pattern_scale * 100.0) as f64, window, cx));
            }
        }
    }

    /// A combo of the panel (`DialogBuilder.Combo`): `select` takes the index picked.
    fn property_combo(
        &mut self,
        key: &'static str,
        items: Vec<SharedString>,
        selected: usize,
        select: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = self.properties.combos.entry(key).or_default().clone();
        let text = items.get(selected).cloned().unwrap_or_default();
        let spec = crate::combo_list::Combo {
            key: key.into(),
            items,
            selected: Some(selected),
            text,
            open: self.properties.open_combo == Some(key),
            enabled: !self.tools.busy,
            // `DialogBuilder.Combo`: `MinWidth = 160`, stretched.
            min_width: 160.0,
            fluent_glyph: true,
        };
        let view = cx.entity().downgrade();
        let set_open = move |open: bool, _: &mut Window, cx: &mut gpui::App| {
            let _ = view.update(cx, |v, cx| {
                v.properties.open_combo = open.then_some(key);
                cx.notify();
            });
        };
        let view = cx.entity().downgrade();
        let select = Rc::new(select);
        let pick: crate::combo_list::Select = Rc::new(move |n, window, cx| {
            let select = select.clone();
            let _ = view.update(cx, |v, cx| {
                v.properties.open_combo = None;
                // `SelectionChanged`: only another item is a change.
                if n != selected {
                    select(v, n, window, cx);
                }
                cx.notify();
            });
        });
        crate::combo_list::element(spec, width, set_open, pick, window, cx).into_any_element()
    }
}

/// A `Form()`: rows 8 apart, each its label in a column as wide as the widest, 10 before its control; a row without a
/// label spans both columns (`AddFull`).
fn form(rows: Vec<(Option<&str>, AnyElement)>, window: &mut Window, cx: &gpui::App) -> AnyElement {
    let family = sharex_ui::Theme::get(cx).font_family;
    let width = rows.iter().filter_map(|(l, _)| *l).map(|l| crate::brush_picker::text_width(l, family, window)).fold(0.0, f32::max).ceil();
    let rows = rows.into_iter().map(|(label, control)| match label {
        Some(label) => div().flex().items_center().gap(px(10.0)).child(div().flex_none().w(px(width)).child(label.to_owned())).child(div().flex_1().min_w_0().flex().flex_col().justify_center().child(control)).into_any_element(),
        None => control,
    });
    div().flex().flex_col().gap(px(8.0)).children(rows).into_any_element()
}

impl PhotoEditorWindow {
    /// Whether the text layer's content box has the keyboard.
    pub(crate) fn properties_text_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.properties.text_area.as_ref().is_some_and(|(state, _)| gpui::Focusable::focus_handle(state.read(cx), cx).is_focused(window))
    }

    /// `IsTextInput` for the panel: keys typed in its content box, or in its open combo list, are theirs (the number
    /// boxes are the options bar's own, `options_typing`).
    pub(crate) fn properties_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.properties.open_combo.is_some()
            || self.properties_text_focused(window, cx)
            || (self.properties.drawn && self.properties.adjustment_form.as_ref().is_some_and(|(form, _)| form.read(cx).typing(window, cx)))
    }

    /// A number or text box of the panel's adjustment editor has the keyboard (`IsTextInput`): Tab moves it on there.
    /// On a slider or a check box Tab is the editor's `TogglePanels`, as in C#.
    pub(crate) fn properties_form_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.properties.drawn && self.properties.adjustment_form.as_ref().is_some_and(|(form, _)| form.read(cx).typing(window, cx))
    }

    /// A check box of the panel; `toggle` gets the new state.
    fn property_check(&self, id: &'static str, label: &str, on: bool, toggle: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let toggle = Rc::new(toggle);
        let check = controls::check_box(id, label.to_owned(), on, move |value, window, cx| {
            let toggle = toggle.clone();
            let _ = view.update(cx, |v, cx| toggle(v, value, window, cx));
        });
        // Fluent's `CheckBox` is 32 high (`MinHeight`), the box centred in it.
        div().min_h(px(32.0)).flex().items_center().child(check).into_any_element()
    }

    /// A change of the active text layer made at once and recorded after the changes settle (`Changed`).
    fn change_text(&mut self, history: Key, change: impl FnOnce(&mut sharex_photo_editor::text::TextContent), window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let Some(LayerContent::Text(text)) = self.docs[i].doc.active_mut().map(|l| &mut l.content) else { return };
        change(text);
        self.property_changed(tr(history), window, cx);
    }

    /// The text layer's content box, made for the layer shown and kept in step with it while it doesn't have the
    /// keyboard.
    fn text_content_box(&mut self, content: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use gpui::component::input::{InputEvent, TextareaState};
        if self.properties.text_area.is_none() {
            let initial = content.to_string();
            let state = cx.new(|cx| sharex_ui::text_area::centred(TextareaState::new(window, cx).soft_wrap(true), cx).default_value(initial));
            let subscription = cx.subscribe_in(&state, window, |v, state, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    let value = state.read(cx).value().to_string();
                    // `TextChanged`: the text, recorded once the typing settles.
                    v.change_text(s::PropertiesPanel_EditTypeLayer, move |t| t.text = value, window, cx);
                }
            });
            self.properties.text_area = Some((state, subscription));
        }
        let state = self.properties.text_area.as_ref().map(|(s, _)| s.clone()).expect("made above");
        let focused = gpui::Focusable::focus_handle(state.read(cx), cx).is_focused(window);
        if !focused && state.read(cx).value() != content {
            let text = content.to_string();
            state.set_text(text, window, cx);
        }
        let accent = crate::controls::accent_border(cx);
        let inset = gpui::component::Size::XSmall.input_px();
        let room = move || sharex_ui::text_menu::beside_text(div().flex_1().flex_basis(px(0.0)).mx(inset).cursor_text());
        let c = sharex_theme::photo_editor::colors::FIELD;
        // `TextBox { AcceptsReturn, MinHeight = 60, Wrap }`, as the editor's other multi-line box.
        div()
            .w_full()
            .min_h(px(60.0))
            .rounded(px(2.0))
            .bg(hsla(c))
            .text_color(hsla(sharex_theme::photo_editor::colors::TEXT))
            .flex()
            .scaled_border(1.0)
            .border_color(hsla(if focused { accent } else { sharex_theme::photo_editor::colors::FIELD_BORDER }))
            .px(px(5.0))
            .py(px(2.0))
            .relative()
            .when(focused, |d| d.child(div().absolute().inset_0().rounded(px(1.0)).scaled_border(1.0).border_color(hsla(accent))))
            .child(sharex_ui::text_menu::frame(true))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .self_stretch()
                    .flex()
                    .flex_col()
                    .child(room())
                    // The font's own line spacing (Segoe UI 12: 15.96, 16 apart on the reference at 100%), where GPUI
                    // Kit's text area spaces lines 20 apart.
                    .child(div().flex_none().w_full().child(sharex_ui::text_area::wrap_room(&state, sharex_ui::text_menu::textarea(
                        gpui::component::Sizable::with_size(gpui::component::input::Textarea::new(&state).appearance(false), gpui::component::Size::XSmall).w_full().line_height(gpui::relative(sharex_ui::Theme::get(cx).line_height)),
                        &state,
                    ), cx)))
                    .child(room()),
            )
            .into_any_element()
    }

    /// `BuildText`.
    fn text_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayerContent::Text(text)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let t = text.clone();
        items.push(header(tr(s::PropertiesPanel_Character)));
        let content = self.text_content_box(&t.text, window, cx);
        let families: Vec<String> = sharex_photo_editor::font::families().to_vec();
        let font_index = families.iter().position(|f| *f == t.font_family).unwrap_or(0);
        let names: Vec<SharedString> = families.iter().map(|f| f.clone().into()).collect();
        let font = self.property_combo("pe-prop-font", names, font_index, move |v, n, window, cx| {
            let Some(family) = families.get(n).cloned() else { return };
            v.change_text(s::PropertiesPanel_SetFont, move |t| t.font_family = family, window, cx);
        }, window, cx);
        let size = self.property_slider("pe-prop-text-size", tr(s::PropertiesPanel_SizeColon), t.font_size as f64, window, cx);
        let leading = self.property_slider("pe-prop-text-leading", tr(s::PropertiesPanel_LeadingColon), t.leading as f64, window, cx);
        let tracking = self.property_slider("pe-prop-text-tracking", tr(s::PropertiesPanel_TrackingColon), t.tracking as f64, window, cx);
        let color = self.property_color_button("pe-prop-text-color", Some(t.color), (40.0, 16.0), tr(s::PropertiesPanel_TextColor), t.color, |v, c, window, cx| {
            v.commit_layer(s::PropertiesPanel_SetTextColor, move |l| {
                if let LayerContent::Text(t) = &mut l.content {
                    t.color = c;
                }
            }, window, cx);
        }, cx);
        let bold = self.property_check("pe-prop-bold", tr(s::PropertiesPanel_Bold), t.bold, |v, on, window, cx| v.change_text(s::PropertiesPanel_Bold, move |t| t.bold = on, window, cx), cx);
        let italic = self.property_check("pe-prop-italic", tr(s::PropertiesPanel_Italic), t.italic, |v, on, window, cx| v.change_text(s::PropertiesPanel_Italic, move |t| t.italic = on, window, cx), cx);
        let underline = self.property_check("pe-prop-underline", tr(s::PropertiesPanel_Underline), t.underline, |v, on, window, cx| v.change_text(s::PropertiesPanel_Underline, move |t| t.underline = on, window, cx), cx);
        items.push(form(
            vec![
                (None, content),
                (Some(tr(s::PropertiesPanel_FontColon)), font),
                (Some(tr(s::PropertiesPanel_SizeColon)), size),
                (Some(tr(s::PropertiesPanel_LeadingColon)), leading),
                (Some(tr(s::PropertiesPanel_TrackingColon)), tracking),
                (Some(tr(s::EditorCommands_ColorColon)), color),
                (None, row(vec![bold, italic, underline])),
            ],
            window,
            cx,
        ));
        items.push(header(tr(s::PropertiesPanel_Paragraph)));
        let alignment = ALIGNMENTS.iter().position(|(a, _)| *a == t.alignment).unwrap_or(0);
        let names: Vec<SharedString> = ALIGNMENTS.iter().map(|(_, n)| tr(*n).into()).collect();
        items.push(self.property_combo("pe-prop-align", names, alignment, |v, n, window, cx| {
            let alignment = ALIGNMENTS[n].0;
            v.commit_layer(s::PropertiesPanel_AlignText, move |l| {
                if let LayerContent::Text(t) = &mut l.content {
                    t.alignment = alignment;
                }
            }, window, cx);
        }, window, cx));
        let rasterize = self.property_button("pe-prop-rasterize-type", tr(s::PropertiesPanel_RasterizeType), |v, window, cx| v.execute("layer.rasterize", window, cx), cx);
        let shape = self.property_button("pe-prop-to-shape", tr(s::EditorCommands_ConvertToShape), |v, window, cx| v.execute("type.convertToShape", window, cx), cx);
        items.push(row(vec![rasterize, shape]));
    }

    /// `BuildShape`.
    fn shape_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayerContent::Shape(shape)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let shape = shape.clone();
        let b = shape.path.bounds();
        items.push(header(tr(s::PropertiesPanel_ShapeProperties)));
        items.push(text(shape_bounds_text(b.left, b.top, b.width(), b.height())));
        let set = |f: fn(&mut sharex_photo_editor::shape::ShapeContent, Option<Color>), c: Option<Color>| {
            move |l: &mut Layer| {
                if let LayerContent::Shape(sh) = &mut l.content {
                    f(sh, c);
                }
            }
        };
        let fill = self.property_color_button("pe-prop-shape-fill", shape.fill_color, (40.0, 16.0), tr(s::EditorCommands_Fill), shape.fill_color.unwrap_or(Color::rgb(0x80, 0x80, 0x80)), move |v, c, window, cx| {
            v.commit_layer(s::PropertiesPanel_SetFill, set(|sh, c| sh.fill_color = c, Some(c)), window, cx);
        }, cx);
        let no_fill = self.property_check("pe-prop-shape-no-fill", tr(s::PropertiesPanel_None), shape.fill_color.is_none(), move |v, on, window, cx| {
            let c = if on { None } else { Some(Color::rgb(0x80, 0x80, 0x80)) };
            v.commit_layer(s::PropertiesPanel_SetFill, set(|sh, c| sh.fill_color = c, c), window, cx);
        }, cx);
        let stroke = self.property_color_button("pe-prop-shape-stroke", shape.stroke_color, (40.0, 16.0), tr(s::EditorCommands_Stroke), shape.stroke_color.unwrap_or(Color::BLACK), move |v, c, window, cx| {
            v.commit_layer(s::PropertiesPanel_SetStroke, set(|sh, c| sh.stroke_color = c, Some(c)), window, cx);
        }, cx);
        let no_stroke = self.property_check("pe-prop-shape-no-stroke", tr(s::PropertiesPanel_None), shape.stroke_color.is_none(), move |v, on, window, cx| {
            let c = if on { None } else { Some(Color::BLACK) };
            v.commit_layer(s::PropertiesPanel_SetStroke, set(|sh, c| sh.stroke_color = c, c), window, cx);
        }, cx);
        let width = self.property_slider("pe-prop-shape-width", tr(s::EditorCommands_WidthColon), shape.stroke_width as f64, window, cx);
        let position = STROKE_POSITIONS.iter().position(|(p, _)| *p == shape.stroke_alignment).unwrap_or(0);
        let names: Vec<SharedString> = STROKE_POSITIONS.iter().map(|(_, n)| tr(*n).into()).collect();
        let align = self.property_combo("pe-prop-shape-align", names, position, |v, n, window, cx| {
            let p = STROKE_POSITIONS[n].0;
            v.commit_layer(s::PropertiesPanel_SetStrokeAlignment, move |l| {
                if let LayerContent::Shape(sh) = &mut l.content {
                    sh.stroke_alignment = p;
                }
            }, window, cx);
        }, window, cx);
        let dashed = self.property_check("pe-prop-shape-dashed", tr(s::PropertiesPanel_Dashed), shape.dashed, |v, on, window, cx| {
            v.commit_layer(s::PropertiesPanel_SetStrokeType, move |l| {
                if let LayerContent::Shape(sh) = &mut l.content {
                    sh.dashed = on;
                }
            }, window, cx);
        }, cx);
        items.push(form(
            vec![
                (Some(tr(s::PropertiesPanel_FillColon)), row(vec![fill, no_fill])),
                (Some(tr(s::PropertiesPanel_StrokeColon)), row(vec![stroke, no_stroke])),
                (Some(tr(s::EditorCommands_WidthColon)), width),
                (Some(tr(s::PropertiesPanel_AlignColon)), align),
                (None, dashed),
            ],
            window,
            cx,
        ));
    }

    /// `BuildArtboard`.
    fn artboard_properties(&mut self, items: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayerContent::Group(group)) = self.active_doc().and_then(|d| d.active()).map(|l| &l.content) else { return };
        let (Some(b), background) = (group.artboard_bounds, group.artboard_background) else { return };
        items.push(header(tr(s::PropertiesPanel_Artboard)));
        let enabled = !self.tools.busy;
        let mut rows: Vec<(Option<&str>, AnyElement)> = Vec::new();
        for (id, label, value) in [("pe-prop-art-w", "W:", b.width()), ("pe-prop-art-h", "H:", b.height()), ("pe-prop-art-x", "X:", b.left), ("pe-prop-art-y", "Y:", b.top)] {
            let (_, min, max, step, format) = NUMBERS.iter().find(|(n, ..)| *n == id).copied().expect("an artboard box");
            // `DialogBuilder.Number`: 90 wide, at the left.
            let number = self.number_box(id, min, max, value as f64, format, step, 90.0, enabled, label, window, cx);
            rows.push((Some(label), number.into_any_element()));
        }
        let color = self.property_color_button("pe-prop-art-background", Some(background), (40.0, 16.0), tr(s::PropertiesPanel_ArtboardBackground), background, |v, c, window, cx| {
            v.commit_layer(s::PropertiesPanel_ArtboardBackground, move |l| {
                if let LayerContent::Group(g) = &mut l.content {
                    g.artboard_background = c;
                }
            }, window, cx);
        }, cx);
        rows.push((Some(tr(s::PropertiesPanel_BackgroundColon)), color));
        items.push(form(rows, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_follow_the_reference() {
        assert_eq!(resolution_text(72.0), tr(s::PropertiesPanel_Resolution).replace("{0:0}", "72"));
        // `{0:0}` rounds half away from zero.
        assert!(resolution_text(299.5).contains("300"));
        assert_eq!(bounds_text(Some((3, 4, 10, 20))), "W: 10 px   H: 20 px\nX: 3 px   Y: 4 px");
        assert_eq!(bounds_text(None), tr(s::PropertiesPanel_EmptyLayer));
        // `{0:0.#}`: one decimal at most, none for a whole number.
        assert_eq!(shape_bounds_text(10.25, 4.0, 120.5, 30.04), "W: 120.5 px   H: 30 px\nX: 10.3 px   Y: 4 px");
        // A float rounds at 7 significant digits first, as .NET does: 0.35f (0.3499999940...) is 0.4, and 10.45f 10.5.
        assert_eq!(shape_bounds_text(0.35, 10.45, 1.0, 1.0), "W: 1 px   H: 1 px\nX: 0.4 px   Y: 10.5 px");
    }
}
