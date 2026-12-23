//! The Move tool (`Tools/TransformTools.cs`' `MoveTool`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{
    EditorCommand, EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, dotnet_fixed,
    push_history,
};
use crate::blend::LayerBlendMode;
use crate::color;
use crate::commands::LayerAlignment;
use crate::document::{PhotoDocument, format1};
use crate::geometry::{Matrix, Point, PointI, Rect};
use crate::imaging::image_ops;
use crate::layer::{Layer, LayerContent, LayerId};
use crate::layer_ops;
use crate::skia::{self, SkBlend};
use crate::surface::{Mask, Surface};
use crate::transforms;

/// The align buttons: icon, tooltip and alignment.
const ALIGNMENTS: [(&str, sharex_l10n::Key, LayerAlignment); 6] = [
    ("photo-editor/align-left", s::TransformTools_AlignLeftTip, LayerAlignment::Left),
    ("photo-editor/align-horizontal-center", s::TransformTools_AlignHCenterTip, LayerAlignment::HorizontalCenter),
    ("photo-editor/align-right", s::TransformTools_AlignRightTip, LayerAlignment::Right),
    ("photo-editor/align-top", s::TransformTools_AlignTopTip, LayerAlignment::Top),
    ("photo-editor/align-vertical-center", s::TransformTools_AlignVCenterTip, LayerAlignment::VerticalCenter),
    ("photo-editor/align-bottom", s::TransformTools_AlignBottomTip, LayerAlignment::Bottom),
];
const ALIGN_IDS: [&str; 6] = ["alignleft", "alignhcenter", "alignright", "aligntop", "alignvcenter", "alignbottom"];

/// The four corners followed by the four edge midpoints, like the Free Transform handles (`ControlHandles`).
fn control_handles(b: Rect) -> [Point; 8] {
    [
        Point::new(b.left, b.top),
        Point::new(b.right, b.top),
        Point::new(b.right, b.bottom),
        Point::new(b.left, b.bottom),
        Point::new(b.mid_x(), b.top),
        Point::new(b.right, b.mid_y()),
        Point::new(b.mid_x(), b.bottom),
        Point::new(b.left, b.mid_y()),
    ]
}

fn union_bounds(doc: &PhotoDocument, layers: &[LayerId]) -> Rect {
    layers.iter().filter_map(|&id| doc.find_layer(id)).map(Layer::content_bounds).reduce(Rect::union).unwrap_or(Rect::EMPTY)
}

/// The Move tool (`MoveTool`): moves the selected and linked layers, or the selected pixels on a floating layer
/// (Alt copies); drags guides; picks the layer under the pointer with Auto-Select or Ctrl; nudges with the arrow
/// keys. A press on its transform controls starts Free Transform (the manager hands it over).
#[derive(Default)]
pub struct MoveTool {
    layers: Vec<LayerId>,
    start: Point,
    applied: Point,
    moving: bool,
    /// The guide being dragged.
    guide: Option<usize>,
    floating: Option<LayerId>,
    floating_source: Option<LayerId>,
    selection_at_start: Option<Mask>,
    /// The source layer's pixels and offset before the lift, put back when nothing moved: dropping the floating pixels
    /// into the hole again would thin a soft selection edge.
    before_lift: Option<(Surface, PointI)>,
    /// The document's layer tree generation at the press: C#'s drag holds the layer objects, which an undo takes out
    /// of the document, so it then changes nothing the user sees.
    layers_generation: u64,
}

impl MoveTool {
    /// `ControlBounds`: the box the transform controls are drawn around, or empty when they are hidden. Only layers
    /// Free Transform takes get them, so a locked background shows none.
    fn control_bounds(&self, host: &dyn EditorHost) -> Rect {
        let Some(layer) = host.document().and_then(|d| d.active()) else { return Rect::EMPTY };
        if !host.settings().move_show_transform_controls
            || !layer.can_move()
            || matches!(layer.content, LayerContent::Adjustment(_) | LayerContent::Fill(_))
        {
            return Rect::EMPTY;
        }
        match &layer.content {
            LayerContent::Raster(r) => r.opaque_bounds().to_rect(),
            _ => layer.content_bounds(),
        }
    }

    /// `HitGuide`: the top guide within 4 screen pixels.
    fn hit_guide(&self, host: &dyn EditorHost, p: Point) -> Option<usize> {
        let (doc, view) = (host.document()?, host.view()?);
        if !host.settings().show_guides {
            return None;
        }
        let tolerance = 4.0 / view.zoom as f32;
        doc.guides
            .iter()
            .rposition(|g| ((if g.horizontal { p.y } else { p.x }) - g.position).abs() <= tolerance)
    }

    /// `PickLayer`: the top visible layer with content under a document pixel, as the Layers panel lists them.
    fn pick_layer(doc: &PhotoDocument, p: PointI) -> Option<LayerId> {
        for (id, _) in doc.layer_list_top_down() {
            let layer = doc.find_layer(id)?;
            if !doc.is_effectively_visible(id) || matches!(layer.content, LayerContent::Group(_) | LayerContent::Adjustment(_)) {
                continue;
            }
            let pf = Point::new(p.x as f32, p.y as f32);
            let hit = match &layer.content {
                LayerContent::Raster(r) => (image_ops::get_pixel(r.surface.pixmap(), p.x - r.offset.x, p.y - r.offset.y) >> 24) > 10,
                LayerContent::Shape(shape) => shape.path.contains(pf),
                LayerContent::Text(_) | LayerContent::SmartObject(_) | LayerContent::Frame(_) | LayerContent::Fill(_) => layer.content_bounds().contains(pf),
                _ => false,
            };
            if hit {
                return Some(id);
            }
        }
        None
    }

    /// `BeginFloating`: the selected pixels lifted onto a floating layer above, leaving a hole unless `duplicate`.
    fn begin_floating(&mut self, host: &mut dyn EditorHost, raster: LayerId, duplicate: bool) {
        let background = host.background();
        let doc = host.document_mut().unwrap();
        let Some(selection) = doc.selection().cloned() else { return };
        let lock_transparency = doc.find_layer(raster).is_some_and(|l| l.lock_transparency);
        let (doc_bounds, bounds) = (doc.bounds(), doc.selection_bounds());
        let content = doc.raster_mut(raster).unwrap();
        self.before_lift = Some((content.surface.clone(), content.offset));
        content.ensure_covers(doc_bounds);
        let pixels = image_ops::extract_masked(content.surface.pixmap(), content.offset, &selection, bounds);
        if !duplicate {
            if lock_transparency {
                let fill = color::from_color(background);
                layer_ops::composite_solid_masked(doc, raster, fill, None, 1.0, LayerBlendMode::Normal, None);
            } else {
                layer_ops::erase_masked(doc, raster, Some(&selection), 1.0);
            }
        }
        let floating = Layer::raster(tr(s::TransformTools_Floating), Surface::from_pixmap(pixels), PointI::new(bounds.left, bounds.top));
        self.floating = Some(floating.id());
        self.floating_source = Some(raster);
        self.selection_at_start = Some(selection);
        doc.add_layer(floating, Some(raster));
    }

    /// Whether an undo replaced the layers since the press.
    fn stale(&self, host: &dyn EditorHost) -> bool {
        host.document().is_none_or(|d| d.layers_generation() != self.layers_generation)
    }

    /// `PointerUp`'s work, also run by a floating nudge.
    fn finish(&mut self, host: &mut dyn EditorHost, alt: bool) {
        if !self.moving || host.document().is_none() {
            return;
        }
        self.moving = false;
        let guide = self.guide.take();
        if guide.is_none() && self.stale(host) {
            // The layers (and any floating pixels) it moved are no longer the document's; C# still records the step.
            (self.floating, self.floating_source, self.selection_at_start) = (None, None, None);
            self.layers.clear();
            if self.applied != Point::default() || alt {
                push_history(host, tr(s::RetouchTools_Move));
            }
            return;
        }
        let doc = host.document_mut().unwrap();
        if let Some(i) = guide {
            let Some(&g) = doc.guides.get(i) else { return };
            let outside = g.position < 0.0 || g.position > (if g.horizontal { doc.height() } else { doc.width() }) as f32;
            if outside {
                doc.guides.remove(i);
            }
            push_history(host, tr(if outside { s::TransformTools_DeleteGuide } else { s::TransformTools_MoveGuide }));
            host.invalidate_overlay();
            return;
        }
        if let (Some(floating), Some(source)) = (self.floating, self.floating_source) {
            // Drop the floating pixels back into their layer.
            let bounds = doc.bounds();
            let unmoved = self.before_lift.take().filter(|_| self.applied == Point::default() && !alt);
            if let Some((surface, offset)) = unmoved {
                let content = doc.raster_mut(source).unwrap();
                (content.surface, content.offset) = (surface, offset);
            } else if let Some((pixels, offset)) = doc.find_layer(floating).and_then(|l| l.as_raster()).map(|r| (r.surface.clone(), r.offset)) {
                let content = doc.raster_mut(source).unwrap();
                content.ensure_covers(bounds);
                let (dx, dy) = (offset.x - content.offset.x, offset.y - content.offset.y);
                skia::draw(content.surface.make_mut(), pixels.pixmap(), dx, dy, SkBlend::SrcOver, 255);
            }
            doc.remove_layer(floating);
            doc.active_layer = Some(source);
            self.floating = None;
            self.floating_source = None;
            self.selection_at_start = None;
            let selection = doc.selection().cloned();
            doc.set_selection(selection);
            host.invalidate_canvas(None);
        }
        self.layers.clear();
        if self.applied != Point::default() || alt {
            push_history(host, tr(s::RetouchTools_Move));
        }
    }
}

impl Tool for MoveTool {
    fn id(&self) -> ToolId {
        ToolId::Move
    }
    fn name(&self) -> &'static str {
        tr(s::TransformTools_MoveTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::TransformTools_MoveHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Move
    }

    /// A press on the transform controls (and not on an unlocked guide) starts Free Transform.
    fn transform_handle_at(&self, host: &dyn EditorHost, input: &ToolInput) -> bool {
        if host.document().is_none() || !input.left_button {
            return false;
        }
        if self.hit_guide(host, input.doc).is_some() && !host.settings().lock_guides {
            return false;
        }
        let bounds = self.control_bounds(host);
        let Some(view) = host.view() else { return false };
        !bounds.is_empty() && control_handles(bounds).iter().any(|&c| (Point::distance(c, input.doc) as f64 * view.zoom) < 8.0)
    }

    /// The press, after the manager has offered it to Free Transform (`PointerDown` past the handle test).
    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let settings = host.settings();
        // A locked guide is not there for the tool: the press moves the layers under it.
        self.guide = if settings.lock_guides { None } else { self.hit_guide(host, input.doc) };
        if self.guide.is_some() {
            self.moving = true;
            return;
        }
        if settings.move_auto_select || input.ctrl() {
            let doc = host.document_mut().unwrap();
            if let Some(mut picked) = Self::pick_layer(doc, input.doc_pixel()) {
                if settings.move_auto_select_groups {
                    let root = doc.root().id();
                    while let Some(parent) = doc.parent_of(picked).filter(|&p| p != root) {
                        picked = parent;
                    }
                }
                doc.select_only(picked);
                host.refresh_panels();
            }
        }
        let doc = host.document().unwrap();
        let Some(layer) = doc.active() else { return };
        if !layer.can_move() {
            host.show_message(tr(s::TransformTools_LayerLocked).into());
            return;
        }
        let id = layer.id();
        self.layers.clear();
        if matches!(layer.content, LayerContent::Raster(_)) && doc.selection().is_some() {
            if !layer.can_edit_pixels() {
                return;
            }
            self.begin_floating(host, id, input.alt());
            self.layers.extend(self.floating);
        } else {
            // Every selected layer (and the layers linked to them) moves together.
            let mut targets: Vec<LayerId> = doc.move_targets().into_iter().filter(|&t| doc.find_layer(t).is_some_and(Layer::can_move)).collect();
            if targets.is_empty() {
                targets.push(id);
            }
            if input.alt() {
                let doc = host.document_mut().unwrap();
                let mut copies = Vec::new();
                let mut active_copy = None;
                for original in targets {
                    let Some(source) = doc.find_layer(original) else { continue };
                    let mut copy = source.duplicate();
                    copy.name = format1(tr(s::LayerNames_Copy), &source.name);
                    let copy_id = copy.id();
                    doc.add_layer(copy, Some(original));
                    copies.push(copy_id);
                    if original == id {
                        active_copy = Some(copy_id);
                    }
                }
                doc.selected_layer_ids.clear();
                doc.selected_layer_ids.extend(copies.iter().copied());
                doc.active_layer = active_copy.or(copies.last().copied());
                targets = copies;
            }
            self.layers.extend(targets);
        }
        self.start = input.doc;
        self.applied = Point::default();
        self.moving = true;
        self.layers_generation = host.document().map_or(0, |d| d.layers_generation());
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.moving {
            return;
        }
        let Some(doc) = host.document_mut() else { return };
        if let Some(i) = self.guide {
            // An undo may have taken the guide away (C# throws here).
            let Some(g) = doc.guides.get_mut(i) else {
                self.guide = None;
                self.moving = false;
                return;
            };
            g.position = (if g.horizontal { input.doc.y } else { input.doc.x }).round_ties_even();
            host.invalidate_overlay();
            return;
        }
        if self.layers.is_empty() {
            return;
        }
        let mut delta = input.doc - self.start;
        if input.shift() {
            delta = if delta.x.abs() > delta.y.abs() { Point::new(delta.x, 0.0) } else { Point::new(0.0, delta.y) };
        }
        delta = Point::new(delta.x.round_ties_even(), delta.y.round_ties_even());
        let step = delta - self.applied;
        if step.x == 0.0 && step.y == 0.0 {
            return;
        }
        if doc.layers_generation() != self.layers_generation {
            // The layers an undo replaced: C# moves its detached ones, which shows nothing but still counts.
            self.applied = delta;
            return;
        }
        let before = union_bounds(doc, &self.layers);
        for &id in &self.layers {
            if let Some(layer) = doc.find_layer_mut(id) {
                layer.translate(step.x, step.y);
            }
        }
        self.applied = delta;
        if self.floating.is_some()
            && let Some(selection) = &self.selection_at_start
        {
            let moved = transforms::transform_mask(selection, &Matrix::translation(delta.x, delta.y), doc.width(), doc.height(), false);
            doc.set_selection_live(Some(moved));
        }
        let after = union_bounds(doc, &self.layers);
        let mut union = Rect::union(before, after);
        union.inflate(2.0, 2.0);
        let whole = self.layers.iter().filter_map(|&id| doc.find_layer(id)).any(|l| {
            matches!(l.content, LayerContent::Group(_) | LayerContent::Adjustment(_)) || l.style.is_some()
        });
        host.invalidate_canvas(if whole { None } else { Some(union.round()) });
        host.set_status(Some(format!("Δx: {}  Δy: {}", dotnet_fixed(delta.x, 0), dotnet_fixed(delta.y, 0))));
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.finish(host, input.alt());
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        let Some(layer) = host.document().and_then(|d| d.active()) else { return base_key_down(self, host, key) };
        if !layer.can_move() {
            return base_key_down(self, host, key);
        }
        let step = if modifiers.shift { 10.0 } else { 1.0 };
        let delta = match key {
            Key::Left => Point::new(-step, 0.0),
            Key::Right => Point::new(step, 0.0),
            Key::Up => Point::new(0.0, -step),
            Key::Down => Point::new(0.0, step),
            _ => return base_key_down(self, host, key),
        };
        let id = layer.id();
        let doc = host.document().unwrap();
        if matches!(layer.content, LayerContent::Raster(_)) && doc.selection().is_some() && layer.can_edit_pixels() {
            self.begin_floating(host, id, false);
            let doc = host.document_mut().unwrap();
            if let Some(floating) = self.floating.and_then(|f| doc.find_layer_mut(f)) {
                floating.translate(delta.x, delta.y);
            }
            self.layers.clear();
            self.layers.extend(self.floating);
            let selection = doc.selection().cloned().unwrap();
            let moved = transforms::transform_mask(&selection, &Matrix::translation(delta.x, delta.y), doc.width(), doc.height(), false);
            self.selection_at_start = Some(selection);
            doc.set_selection_live(Some(moved));
            self.moving = true;
            self.applied = delta;
            self.layers_generation = doc.layers_generation();
            self.finish(host, false);
        } else {
            let mut targets: Vec<LayerId> = doc.move_targets().into_iter().filter(|&t| doc.find_layer(t).is_some_and(Layer::can_move)).collect();
            if targets.is_empty() {
                targets.push(id);
            }
            let doc = host.document_mut().unwrap();
            for target in targets {
                if let Some(layer) = doc.find_layer_mut(target) {
                    layer.translate(delta.x, delta.y);
                }
            }
            push_history(host, tr(s::TransformTools_Nudge));
        }
        host.invalidate_canvas(None);
        true
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let bounds = self.control_bounds(host);
        if bounds.is_empty() {
            return;
        }
        overlay.rect(bounds, OverlayPen::Accent);
        for c in control_handles(bounds) {
            overlay.handle(c, false, 7.0);
        }
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let settings = host.settings();
        let mut options = vec![
            ToolOption::Check {
                id: "autoselect",
                text: tr(s::TransformTools_AutoSelectColon).into(),
                value: settings.move_auto_select,
                tooltip: Some(tr(s::TransformTools_AutoSelectTip).into()),
            },
            ToolOption::Combo {
                id: "autoselectgroups",
                label: None,
                items: vec![tr(s::LayerNames_NewTypeLayer).into(), tr(s::TransformTools_Group).into()],
                selected: settings.move_auto_select_groups as usize,
                width: 80.0,
                tooltip: None,
            },
            ToolOption::Check {
                id: "controls",
                text: tr(s::TransformTools_ShowTransformControls).into(),
                value: settings.move_show_transform_controls,
                tooltip: None,
            },
            ToolOption::Separator,
        ];
        for (i, (icon, tip, _)) in ALIGNMENTS.iter().enumerate() {
            options.push(ToolOption::IconButton { id: ALIGN_IDS[i], icon, tooltip: tr(*tip).into(), active: false });
        }
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        let mut settings = host.settings();
        match (id, value) {
            ("autoselect", OptionValue::Bool(v)) => settings.move_auto_select = v,
            ("autoselectgroups", OptionValue::Index(i)) => settings.move_auto_select_groups = i == 1,
            ("controls", OptionValue::Bool(v)) => {
                settings.move_show_transform_controls = v;
                host.set_settings(settings);
                host.invalidate_overlay();
                return;
            }
            (id, _) => {
                if let Some(i) = ALIGN_IDS.iter().position(|&a| a == id) {
                    host.run_command(EditorCommand::AlignLayers(ALIGNMENTS[i].2));
                }
                return;
            }
        }
        host.set_settings(settings);
    }

}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::{Key, Modifiers, ToolManager};
    use crate::geometry::RectI;
    use crate::imaging::mask_ops;

    fn image() -> tiny_skia::Pixmap {
        let mut image = tiny_skia::Pixmap::new(16, 16).unwrap();
        image.fill(tiny_skia::Color::BLACK);
        image
    }

    #[test]
    fn a_nudge_before_any_press_drops_the_selected_pixels_back() {
        let mut host = TestHost::new(image());
        host.doc.guides.push(crate::items::Guide { horizontal: true, position: 3.0 });
        let layer = host.doc.active_layer.unwrap();
        host.doc.set_selection(Some(mask_ops::from_rect(RectI::new(0, 0, 4, 4), 16, 16)));
        let mut tools = ToolManager::new(&host);
        assert!(tools.key_down(&mut host, Key::Right, Modifiers::default()));
        assert_eq!(host.doc.all_layers().len(), 1, "no floating layer stays");
        assert_eq!(host.doc.active_layer, Some(layer));
        assert_eq!(host.doc.selection_bounds(), RectI::new(1, 0, 5, 4));
        let pixels = host.doc.raster_mut(layer).unwrap().surface.pixmap();
        assert_eq!([0, 1, 4].map(|x| pixels.pixel(x, 0).unwrap().alpha()), [0, 255, 255], "moved a pixel to the right");
    }

    #[test]
    fn a_guide_is_dragged_and_off_the_canvas_removed() {
        let mut host = TestHost::new(image());
        host.doc.guides.push(crate::items::Guide { horizontal: true, position: 8.0 });
        let mut tools = ToolManager::new(&host);
        for (from, to, left) in [(8.0, 12.0, vec![12.0]), (12.0, -3.0, vec![])] {
            tools.pointer_down(&mut host, &at(5.0, from));
            tools.pointer_move(&mut host, &at(5.0, to));
            tools.pointer_up(&mut host, &at(5.0, to));
            assert_eq!(host.doc.guides.iter().map(|g| g.position).collect::<Vec<_>>(), left);
        }
    }
}
