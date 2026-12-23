//! The Patch, Content-Aware Move and Red Eye tools (`Tools/RetouchTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;
use tiny_skia::Pixmap;

use super::selection::poly;
use super::{
    BusyJob, BusyResult, EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, drag_rect, push_history, report_failure, require_editable_layer,
};
use crate::color;
use crate::geometry::{Point, PointI, Rect};
use crate::imaging::{SelectionMode, color_math, image_ops, inpainting, mask_ops, retouch};
use crate::layer::LayerId;
use crate::surface::Mask;
use crate::vector::FillType;

/// `SelectionDragToolBase.Shifted`: the pixels moved by whole pixels, transparent where nothing lands.
fn shifted(source: &Pixmap, dx: i32, dy: i32) -> Pixmap {
    let (w, h) = (source.width() as i32, source.height() as i32);
    let mut result = crate::surface::new_pixmap(w, h);
    // The columns that land inside, copied a row at a time.
    let (x0, x1) = (dx.max(0), (w + dx).min(w));
    if x0 < x1 {
        let stride = w as usize * 4;
        let (src, dst) = (source.data(), result.data_mut());
        for y in dy.max(0)..(h + dy).min(h) {
            let (from, to) = ((y - dy) as usize * stride + (x0 - dx) as usize * 4, y as usize * stride + x0 as usize * 4);
            let len = (x1 - x0) as usize * 4;
            dst[to..to + len].copy_from_slice(&src[from..from + len]);
        }
    }
    result
}

/// What the drag tools share (`SelectionDragToolBase`): lasso a selection, then drag it to where the content comes
/// from or goes to.
#[derive(Default)]
pub struct SelectionDrag {
    lasso: Vec<Point>,
    drag_start: Point,
    offset: Point,
    lassoing: bool,
    dragging: bool,
    outline: Option<Vec<(Point, Point)>>,
}

impl SelectionDrag {
    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        let p = input.doc_pixel();
        if let Some(selection) = doc.selection()
            && doc.selection_at(p.x, p.y) > 0.5
            && !input.shift()
            && !input.alt()
        {
            self.dragging = true;
            self.drag_start = input.doc;
            self.offset = Point::default();
            self.outline = Some(mask_ops::trace_outline(selection.as_data(), 60_000));
            return;
        }
        self.lassoing = true;
        self.lasso.clear();
        self.lasso.push(input.doc);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.lassoing {
            self.lasso.push(input.doc);
            host.invalidate_overlay();
        } else if self.dragging {
            let d = Point::new(input.doc.x - self.drag_start.x, input.doc.y - self.drag_start.y);
            self.offset = Point::new(d.x.round_ties_even(), d.y.round_ties_even());
            host.invalidate_overlay();
        }
    }

    /// The release: a lasso becomes the selection; a drag returns the layer and the offset to work with.
    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput, name: &str) -> Option<(LayerId, i32, i32)> {
        let doc = host.document_mut()?;
        if self.lassoing {
            self.lassoing = false;
            if self.lasso.len() > 2 {
                let mask = mask_ops::from_path(poly(&self.lasso).as_ref(), FillType::Winding, doc.width(), doc.height(), true);
                let mode = if input.shift() {
                    SelectionMode::Add
                } else if input.alt() {
                    SelectionMode::Subtract
                } else {
                    SelectionMode::Replace
                };
                let combined = mask_ops::combine(doc.selection(), &mask, mode);
                doc.set_selection(combined);
                push_history(host, tr(s::AutoSelectionTools_Lasso));
            }
            host.invalidate_canvas(None);
            return None;
        }
        if !self.dragging {
            return None;
        }
        self.dragging = false;
        self.outline = None;
        host.invalidate_overlay();
        if self.offset.x == 0.0 && self.offset.y == 0.0 {
            return None;
        }
        let layer = require_editable_layer(host, name)?;
        Some((layer, self.offset.x as i32, self.offset.y as i32))
    }

    fn draw_overlay(&self, overlay: &mut Overlay) {
        if self.lassoing {
            overlay.polygon(&self.lasso, false, OverlayPen::Light);
        }
        if self.dragging
            && let Some(outline) = &self.outline
        {
            for &(a, b) in outline.iter().take(20_000) {
                let o = self.offset;
                overlay.line(Point::new(a.x + o.x, a.y + o.y), Point::new(b.x + o.x, b.y + o.y), OverlayPen::Light);
            }
        }
    }
}

/// `ToLayerSpace`: a document mask in the layer's pixels, moved by `(dx, dy)`.
fn to_layer_space(mask: &Mask, size: (i32, i32), offset: PointI, dx: i32, dy: i32) -> Mask {
    mask_ops::reframe(mask, size.0, size.1, -offset.x + dx, -offset.y + dy, 0)
}

/// The layer's pixels made to cover the document, for writing, with its offset.
fn layer_pixels(host: &mut dyn EditorHost, layer: LayerId) -> Option<(&mut Pixmap, PointI)> {
    let doc = host.document_mut()?;
    let bounds = doc.bounds();
    let raster = doc.raster_mut(layer)?;
    raster.ensure_covers(bounds);
    let offset = raster.offset;
    Some((raster.surface.make_mut(), offset))
}

/// The Patch tool (`PatchTool`): drag the selection to fill it with what lies there (source mode), or to copy it
/// there (destination mode), blended in.
#[derive(Default)]
pub struct PatchTool {
    drag: SelectionDrag,
    pub destination_mode: bool,
    pub transparent: bool,
}

/// `BlendTransparent`: halfway towards the source where the mask is.
fn blend_transparent(target: &mut Pixmap, source: &Pixmap, mask: &Mask) {
    let w = target.width() as i32;
    for y in 0..target.height() as i32 {
        for x in 0..w {
            let m = mask.get(x, y);
            if m == 0 {
                continue;
            }
            let i = (y as usize * w as usize + x as usize) * 4;
            let (t, s) = (color::load(&target.data()[i..i + 4]), color::load(&source.data()[i..i + 4]));
            color::store(&mut target.data_mut()[i..i + 4], color_math::lerp_premul(t, s, m as f32 / 255.0 * 0.5));
        }
    }
}

impl PatchTool {
    fn perform(&mut self, host: &mut dyn EditorHost, layer: LayerId, dx: i32, dy: i32) {
        let Some(selection) = host.document().and_then(|d| d.selection().cloned()) else { return };
        let (destination, transparent) = (self.destination_mode, self.transparent);
        let Some((bitmap, offset)) = layer_pixels(host, layer) else { return };
        let size = (bitmap.width() as i32, bitmap.height() as i32);
        let (source, mask) = if destination {
            // Destination mode: the selected area copied to the new place.
            (shifted(bitmap, dx, dy), to_layer_space(&selection, size, offset, dx, dy))
        } else {
            // Source mode: the selected area replaced with what lies where it was dragged to.
            (shifted(bitmap, -dx, -dy), to_layer_space(&selection, size, offset, 0, 0))
        };
        if transparent {
            blend_transparent(bitmap, &source, &mask);
        } else {
            retouch::poisson_blend(bitmap, &source, &mask, None);
        }
        let doc = host.document_mut().unwrap();
        if destination {
            let (w, h) = (doc.width(), doc.height());
            doc.set_selection(Some(mask_ops::translate(&selection, dx, dy, w, h)));
        }
        push_history(host, tr(s::RetouchTools_Patch));
        host.invalidate_canvas(None);
    }
}

impl Tool for PatchTool {
    fn id(&self) -> ToolId {
        ToolId::Patch
    }
    fn name(&self) -> &'static str {
        tr(s::RetouchTools_PatchTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::RetouchTools_DragSelectionHint)
    }
    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.drag.pointer_down(host, input);
    }
    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.drag.pointer_move(host, input);
    }
    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if let Some((layer, dx, dy)) = self.drag.pointer_up(host, input, self.name()) {
            self.perform(host, layer, dx, dy);
        }
    }
    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        self.drag.draw_overlay(overlay);
    }
    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::Combo {
                id: "patch",
                label: Some(tr(s::RetouchTools_PatchColon).into()),
                items: vec![tr(s::RetouchTools_Source).into(), tr(s::RetouchTools_Destination).into()],
                selected: self.destination_mode as usize,
                width: 110.0,
                tooltip: None,
            },
            ToolOption::check("transparent", s::NewDocumentDialog_Transparent, self.transparent),
        ]
    }
    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("patch", OptionValue::Index(i)) if i < 2 => self.destination_mode = i == 1,
            ("transparent", OptionValue::Bool(v)) => self.transparent = v,
            _ => {}
        }
    }
}

/// A Content-Aware Move waiting for its busy job.
struct PendingMove {
    layer: LayerId,
    dx: i32,
    dy: i32,
}

/// Content-Aware Move (`ContentAwareMoveTool`): drag the selection to move (or extend) its content, filling the
/// hole it leaves by Content-Aware Fill.
pub struct ContentAwareMoveTool {
    drag: SelectionDrag,
    pending: Option<PendingMove>,
    pub extend: bool,
    pub structure: i32,
}

impl Default for ContentAwareMoveTool {
    fn default() -> Self {
        Self { drag: SelectionDrag::default(), pending: None, extend: false, structure: 4 }
    }
}

impl ContentAwareMoveTool {
    fn perform(&mut self, host: &mut dyn EditorHost, layer: LayerId, dx: i32, dy: i32) {
        let Some(selection) = host.document().and_then(|d| d.selection().cloned()) else { return };
        let Some((bitmap, offset)) = layer_pixels(host, layer) else { return };
        let mut bitmap = bitmap.clone();
        let size = (bitmap.width() as i32, bitmap.height() as i32);
        let moved = shifted(&bitmap, dx, dy);
        let original_mask = to_layer_space(&selection, size, offset, 0, 0);
        let moved_mask = to_layer_space(&selection, size, offset, dx, dy);
        let patch = (self.structure - 1).clamp(2, 6);
        let extend = self.extend;
        self.pending = Some(PendingMove { layer, dx, dy });
        host.run_busy(BusyJob {
            tool: ToolId::ContentAwareMove,
            message: tr(s::RetouchTools_ContentAwareMoveEllipsis).into(),
            work: Box::new(move |progress| {
                if !extend {
                    // Fill where the content came from, keeping the destination out of the texture source.
                    let hole = mask_ops::morph(&original_mask, 2.0);
                    let dest = moved_mask.clone();
                    let keep = move |x: i32, y: i32| dest.get(x, y) == 0;
                    if let Err(e) = inpainting::fill(&mut bitmap, &hole, patch, Some(&keep), Some(progress)) {
                        return Box::new(Err::<Pixmap, _>(e)) as BusyResult;
                    }
                }
                retouch::poisson_blend(&mut bitmap, &moved, &moved_mask, None);
                Box::new(Ok::<_, inpainting::FillError>(bitmap)) as BusyResult
            }),
        });
    }
}

impl Tool for ContentAwareMoveTool {
    fn id(&self) -> ToolId {
        ToolId::ContentAwareMove
    }
    fn name(&self) -> &'static str {
        tr(s::RetouchTools_ContentAwareMoveTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::RetouchTools_DragSelectionHint)
    }
    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.drag.pointer_down(host, input);
    }
    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.drag.pointer_move(host, input);
    }
    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if let Some((layer, dx, dy)) = self.drag.pointer_up(host, input, self.name()) {
            self.perform(host, layer, dx, dy);
        }
    }
    fn busy_finished(&mut self, host: &mut dyn EditorHost, result: BusyResult) {
        let Some(pending) = self.pending.take() else { return };
        let Ok(result) = result.downcast::<Result<Pixmap, inpainting::FillError>>() else { return };
        // A failed fill (no source pixels) moved nothing: the selection stays, and there is no step to undo. C# goes on
        // to move the selection and record one.
        let bitmap = match *result {
            Ok(bitmap) => bitmap,
            Err(e) => return report_failure(host, tr(s::RetouchTools_ContentAwareMoveEllipsis), e.message()),
        };
        if let Some((pixels, _)) = layer_pixels(host, pending.layer)
            && (pixels.width(), pixels.height()) == (bitmap.width(), bitmap.height())
        {
            pixels.data_mut().copy_from_slice(bitmap.data());
        }
        let Some(doc) = host.document_mut() else { return };
        if let Some(selection) = doc.selection().cloned() {
            let (w, h) = (doc.width(), doc.height());
            doc.set_selection(Some(mask_ops::translate(&selection, pending.dx, pending.dy, w, h)));
        }
        push_history(host, tr(s::RetouchTools_ContentAwareMove));
        host.invalidate_canvas(None);
    }
    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        self.drag.draw_overlay(overlay);
    }
    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::Combo {
                id: "extend",
                label: Some(tr(s::EditorCommands_ModeColon).into()),
                items: vec![tr(s::RetouchTools_Move).into(), tr(s::RetouchTools_Extend).into()],
                selected: self.extend as usize,
                width: 100.0,
                tooltip: None,
            },
            ToolOption::number("structure", tr(s::RetouchTools_StructureColon).into(), 1.0, 7.0, self.structure as f64, "0", None),
        ]
    }
    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("extend", OptionValue::Index(i)) if i < 2 => self.extend = i == 1,
            ("structure", OptionValue::Number(v)) => self.structure = v as i32,
            _ => {}
        }
    }
}

/// The Red Eye tool (`RedEyeTool`): drag over an eye, or click it to find the red around the click.
pub struct RedEyeTool {
    start: Point,
    end: Point,
    dragging: bool,
    pub pupil_size: f32,
    pub darken: f32,
}

impl Default for RedEyeTool {
    fn default() -> Self {
        Self { start: Point::default(), end: Point::default(), dragging: false, pupil_size: 50.0, darken: 50.0 }
    }
}

/// `FindRedRegion`: the bounds of the strongly red pixels around a point, in document coordinates.
fn find_red_region(pixels: &Pixmap, offset: PointI, center: PointI, radius: i32) -> Option<Rect> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut found = false;
    for y in center.y - radius..=center.y + radius {
        for x in center.x - radius..=center.x + radius {
            let (r, g, b, _) = color_math::unpack(image_ops::get_pixel(pixels, x - offset.x, y - offset.y));
            if r > 0.3 && r - (g + b) / 2.0 > 0.15 {
                found = true;
                min_x = min_x.min(x as f32);
                min_y = min_y.min(y as f32);
                max_x = max_x.max(x as f32);
                max_y = max_y.max(y as f32);
            }
        }
    }
    found.then(|| Rect::new(min_x, min_y, max_x + 1.0, max_y + 1.0))
}

impl Tool for RedEyeTool {
    fn id(&self) -> ToolId {
        ToolId::RedEye
    }
    fn name(&self) -> &'static str {
        tr(s::RetouchTools_RedEyeTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::RetouchTools_RedEyeHint)
    }
    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.start = input.doc;
        self.end = input.doc;
        self.dragging = true;
    }
    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging {
            return;
        }
        self.end = input.doc;
        host.invalidate_overlay();
    }
    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        host.invalidate_overlay();
        let Some(layer) = require_editable_layer(host, self.name()) else { return };
        let mut rect = drag_rect(self.start, self.end, false, false);
        let doc = host.document().unwrap();
        if rect.width() < 4.0 || rect.height() < 4.0 {
            // Find the red blob around the click.
            let radius = crate::imaging::color_math::max_nan(12.0, doc.width().min(doc.height()) as f32 * 0.04);
            let found = doc.find_layer(layer).and_then(|l| match &l.content {
                crate::layer::LayerContent::Raster(r) => {
                    find_red_region(r.surface.pixmap(), r.offset, PointI::new(self.start.x as i32, self.start.y as i32), radius as i32)
                }
                _ => None,
            });
            rect = found.unwrap_or_else(|| Rect::from_xywh(self.start.x - radius, self.start.y - radius, radius * 2.0, radius * 2.0));
        }
        let (pupil, darken) = (self.pupil_size, self.darken);
        let Some((pixels, offset)) = layer_pixels(host, layer) else { return };
        let mut area = rect.round();
        area.inflate(2, 2);
        retouch::remove_red_eye(pixels, offset, area, pupil, darken);
        push_history(host, tr(s::RetouchTools_RedEye));
        host.invalidate_canvas(Some(area));
    }
    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.dragging && Point::distance(self.start, self.end) > 2.0 {
            overlay.rect(drag_rect(self.start, self.end, false, false), OverlayPen::Light);
        }
    }
    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::number("pupil", tr(s::RetouchTools_PupilSizeColon).into(), 1.0, 100.0, self.pupil_size as f64, "0", Some("%".into())),
            ToolOption::number("darken", tr(s::RetouchTools_DarkenAmountColon).into(), 1.0, 100.0, self.darken as f64, "0", Some("%".into())),
        ]
    }
    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("pupil", OptionValue::Number(v)) => self.pupil_size = v as f32,
            ("darken", OptionValue::Number(v)) => self.darken = v as f32,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::{ToolId, ToolManager};
    use crate::geometry::RectI;
    use crate::imaging::mask_ops;

    #[test]
    fn a_move_without_source_pixels_changes_nothing() {
        let mut image = tiny_skia::Pixmap::new(12, 12).unwrap();
        image.fill(tiny_skia::Color::BLACK);
        let mut host = TestHost::new(image);
        let all = RectI::new(0, 0, 12, 12);
        host.doc.set_selection(Some(mask_ops::from_rect(all, 12, 12)));
        let mut tools = ToolManager::new(&host);
        tools.select(&mut host, ToolId::ContentAwareMove);
        tools.pointer_down(&mut host, &at(4.0, 4.0));
        tools.pointer_move(&mut host, &at(9.0, 4.0));
        tools.pointer_up(&mut host, &at(9.0, 4.0));
        let (tool, result) = host.busy.take().expect("the move ran");
        tools.busy_finished(&mut host, tool, result);
        assert_eq!(host.messages.len(), 1, "it says why");
        assert_eq!(host.doc.history().entries().len(), 1);
        assert_eq!(host.doc.selection_bounds(), all);
    }
}
