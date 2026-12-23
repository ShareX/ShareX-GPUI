//! The Free Transform tool (`Tools/TransformTools.cs`' `TransformTool`).

use std::cell::Cell;

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::view::ScreenPoint;
use super::{
    EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, ToolRequest, base_key_down, polygon_contains,
    push_history,
};
use crate::blend::LayerBlendMode;
use crate::color;
use crate::geometry::{Matrix, Point, PointI, Rect};
use crate::imaging::image_ops;
use crate::layer::{Layer, LayerContent, LayerId};
use crate::layer_ops;
use crate::resample::ResampleMethod;
use crate::skia::{self, SkBlend};
use crate::surface::Surface;
use crate::transforms;

/// How a Free Transform drag changes the box (`TransformMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransformMode {
    #[default]
    Free,
    Scale,
    Rotate,
    Skew,
    Distort,
    Perspective,
}

/// `SKMatrix.CreateRotation(radians, px, py)`: SkiaSharp's sine and cosine in doubles of the float radians, and the
/// pivot's translation as `Dot`.
fn rotation(radians: f32, px: f32, py: f32) -> Matrix {
    if radians == 0.0 {
        return Matrix::IDENTITY;
    }
    let (sin, cos) = ((radians as f64).sin() as f32, (radians as f64).cos() as f32);
    let one_minus_cos = 1.0 - cos;
    Matrix::new([cos, -sin, sin * py + one_minus_cos * px, sin, cos, -sin * px + one_minus_cos * py, 0.0, 0.0, 1.0])
}

fn corners(r: Rect) -> [Point; 4] {
    [Point::new(r.left, r.top), Point::new(r.right, r.top), Point::new(r.right, r.bottom), Point::new(r.left, r.bottom)]
}

fn center(q: &[Point; 4]) -> Point {
    Point::new((q[0].x + q[1].x + q[2].x + q[3].x) / 4.0, (q[0].y + q[1].y + q[2].y + q[3].y) / 4.0)
}

/// `Scale`: the quad scaled by dragging a corner or edge handle, along the quad's own axes.
fn scale(q: &[Point; 4], handle: i32, pointer: Point, proportional: bool, from_center: bool) -> [Point; 4] {
    let (u, v) = (q[1] - q[0], q[3] - q[0]);
    // The handle and the anchor in (u, v) space; the corners are (0,0), (1,0), (1,1), (0,1).
    let (hu, hv) = match handle {
        0 => (0.0f32, 0.0f32),
        1 => (1.0, 0.0),
        2 => (1.0, 1.0),
        3 => (0.0, 1.0),
        4 => (0.5, 0.0),
        5 => (1.0, 0.5),
        6 => (0.5, 1.0),
        _ => (0.0, 0.5),
    };
    let (mut au, mut av) = if from_center { (0.5, 0.5) } else { (1.0 - hu, 1.0 - hv) };
    if handle == 4 || handle == 6 {
        au = 0.5;
    }
    if handle == 5 || handle == 7 {
        av = 0.5;
    }
    let anchor = q[0] + Point::new(u.x * au + v.x * av, u.y * au + v.y * av);
    // Solve pointer - anchor = a*u + b*v.
    let det = u.x * v.y - u.y * v.x;
    if det.abs() < 1e-6 {
        return *q;
    }
    let d = pointer - anchor;
    let a = (d.x * v.y - d.y * v.x) / det;
    let b = (u.x * d.y - u.y * d.x) / det;
    let mut su = if (hu - au).abs() < 1e-6 { 1.0 } else { a / (hu - au) };
    let mut sv = if (hv - av).abs() < 1e-6 { 1.0 } else { b / (hv - av) };
    if handle >= 4 {
        if handle == 4 || handle == 6 {
            su = if proportional { sv } else { 1.0 };
        } else {
            sv = if proportional { su } else { 1.0 };
        }
    } else if proportional {
        let s = if su.abs() > sv.abs() { su } else { sv };
        // `MathF.Sign` is 0 for 0.
        let sign = |x: f32| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 };
        su = sign(su) * s.abs();
        sv = sign(sv) * s.abs();
    }
    let (cu, cv) = ([0.0, 1.0, 1.0, 0.0], [0.0, 0.0, 1.0, 1.0]);
    std::array::from_fn(|i| {
        let nu = au + (cu[i] - au) * su;
        let nv = av + (cv[i] - av) * sv;
        q[0] + Point::new(u.x * nu + v.x * nv, u.y * nu + v.y * nv)
    })
}

/// The Free Transform session (`TransformTool`, Ctrl+T): the active layer, or a floating copy of the selected pixels,
/// in a box that can be moved, scaled, rotated, skewed, distorted or put in perspective. Smart objects keep their
/// source pixels and only take the new matrix.
///
/// Start one with [`super::ToolManager::begin_transform`] (or `apply_transform`); the manager makes this tool active
/// and, when the session ends, goes back to the tool it came from.
pub struct TransformTool {
    original: Option<Layer>,
    current: Option<LayerId>,
    floating_base: Option<LayerId>,
    source: Rect,
    quad: [Point; 4],
    drag_quad: [Point; 4],
    handle: i32,
    drag_start: Point,
    active: bool,
    pub(crate) return_to: Option<ToolId>,
    history_name: String,
    /// The document's layer tree generation the session works on.
    layers_generation: u64,
    request: Option<ToolRequest>,
    /// The values the options bar was built with: C#'s number boxes keep the ones they were built with until the
    /// bar is rebuilt.
    built: Cell<(Point, f32, f32, f32)>,
    pub forced_mode: TransformMode,
    pub interpolation: ResampleMethod,
}

impl Default for TransformTool {
    fn default() -> Self {
        Self {
            original: None,
            current: None,
            floating_base: None,
            source: Rect::EMPTY,
            quad: [Point::default(); 4],
            drag_quad: [Point::default(); 4],
            handle: -1,
            drag_start: Point::default(),
            active: false,
            return_to: None,
            history_name: tr(s::EditorCommands_FreeTransform).into(),
            layers_generation: 0,
            request: None,
            built: Cell::new((Point::default(), 0.0, 0.0, 0.0)),
            forced_mode: TransformMode::Free,
            interpolation: ResampleMethod::Bicubic,
        }
    }
}

impl TransformTool {
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// The box's corners: top-left, top-right, bottom-right, bottom-left.
    pub fn quad(&self) -> [Point; 4] {
        self.quad
    }

    /// The pixels being transformed, before the transform.
    pub fn source(&self) -> Rect {
        self.source
    }

    /// `IsStale`: the layer being transformed was removed or replaced (by an undo or a layer command, say).
    fn is_stale(&self, host: &dyn EditorHost) -> bool {
        let Some(doc) = host.document() else { return true };
        let Some(current) = self.current else { return true };
        doc.find_layer(current).is_none()
            || self.floating_base.is_some_and(|b| doc.find_layer(b).is_none())
            || doc.layers_generation() != self.layers_generation
    }

    /// `Abandon`: drops the pending transform without changing the document, because the document changed under it.
    /// The window calls [`super::ToolManager::abandon_transform`] after an undo or redo, which also goes back to the
    /// tool the session came from.
    pub(crate) fn abandon(&mut self, host: &mut dyn EditorHost) {
        if !self.active {
            return;
        }
        self.end(host);
        host.refresh_panels();
        host.invalidate_canvas(None);
    }

    /// `Begin`, up to making the tool active (the manager does that): lifts the selected pixels onto a floating layer
    /// when there is a selection, and frames the layer's content. False when nothing can be transformed.
    pub(crate) fn begin(&mut self, host: &mut dyn EditorHost, mode: TransformMode, history_name: Option<String>) -> bool {
        let background = host.background();
        let Some(doc) = host.document() else { return false };
        let Some(layer) = doc.active() else { return false };
        let (mut id, is_raster, editable) = (layer.id(), matches!(layer.content, LayerContent::Raster(_)), layer.can_edit_pixels());
        let (lock_transparency, blend_mode) = (layer.lock_transparency, layer.blend_mode);
        let movable = layer.can_move() && !matches!(layer.content, LayerContent::Adjustment(_) | LayerContent::Fill(_));
        let selection = doc.selection().cloned();
        if !movable {
            host.show_message(tr(s::TransformTools_CannotTransformLocked).into());
            return false;
        }
        self.forced_mode = mode;
        self.history_name = history_name.unwrap_or_else(|| tr(s::EditorCommands_FreeTransform).into());
        self.floating_base = None;
        if is_raster && let Some(selection) = selection {
            if !editable {
                host.show_message(tr(s::TransformTools_CannotTransformSelection).into());
                return false;
            }
            // Lift the selected pixels onto a temporary floating layer.
            let doc = host.document_mut().unwrap();
            let (doc_bounds, bounds) = (doc.bounds(), doc.selection_bounds());
            let raster = doc.raster_mut(id).unwrap();
            raster.ensure_covers(doc_bounds);
            let floating = image_ops::extract_masked(raster.surface.pixmap(), raster.offset, &selection, bounds);
            if lock_transparency {
                let fill = color::from_color(background);
                layer_ops::composite_solid_masked(doc, id, fill, None, 1.0, LayerBlendMode::Normal, None);
            } else {
                layer_ops::erase_masked(doc, id, Some(&selection), 1.0);
            }
            let mut float_layer = Layer::raster(tr(s::TransformTools_FloatingSelection), Surface::from_pixmap(floating), PointI::new(bounds.left, bounds.top));
            float_layer.blend_mode = blend_mode;
            let float_id = float_layer.id();
            doc.add_layer(float_layer, Some(id));
            self.floating_base = Some(id);
            id = float_id;
        }
        let doc = host.document().unwrap();
        let mut original = doc.find_layer(id).unwrap().clone();
        let generation = doc.layers_generation();
        self.source = match &original.content {
            LayerContent::Raster(r) => r.opaque_bounds().to_rect(),
            LayerContent::SmartObject(smart) => Rect::from_xywh(0.0, 0.0, smart.source.width() as f32, smart.source.height() as f32),
            _ => original.content_bounds(),
        };
        if self.source.is_empty() || self.source.width() < 1.0 || self.source.height() < 1.0 {
            host.show_message(tr(s::TransformTools_CannotTransformEmpty).into());
            // Only floating pixels have to go back; without them nothing was changed.
            if self.floating_base.is_some() {
                self.cancel(host);
            } else {
                self.end(host);
            }
            return false;
        }
        self.quad = match &mut original.content {
            LayerContent::SmartObject(smart) => {
                let corners = smart.corners();
                // Smart objects are transformed relative to their source pixels.
                smart.transform = Matrix::IDENTITY;
                corners
            }
            _ => corners(self.source),
        };
        self.layers_generation = generation;
        self.original = Some(original);
        self.current = Some(id);
        self.active = true;
        true
    }

    fn current_matrix(&self) -> Matrix {
        transforms::rect_to_quad(self.source, &self.quad)
    }

    /// `UpdatePreview`: the original layer through the box's matrix, in the place of the current one.
    fn update_preview(&mut self, host: &mut dyn EditorHost, final_pass: bool) {
        // C#'s `IndexOf(_current) < 0`: the layer an undo replaced is not touched.
        if self.is_stale(host) {
            return;
        }
        let (Some(original), Some(current)) = (&self.original, self.current) else { return };
        let matrix = self.current_matrix();
        let Some(doc) = host.document_mut() else { return };
        let mut updated = original.clone();
        let known = matches!(original.content, LayerContent::Raster(_)).then(|| self.source.round());
        let resample = if final_pass { self.interpolation } else { ResampleMethod::Bilinear };
        transforms::transform_layer_in_place(&mut updated, &matrix, doc.width(), doc.height(), resample, known);
        let Some(slot) = doc.find_layer_mut(current) else { return };
        if let (LayerContent::SmartObject(new), LayerContent::SmartObject(old)) = (&mut updated.content, &mut slot.content) {
            new.adopt_filtered(old);
        }
        *slot = updated;
        doc.active_layer = Some(current);
        doc.notify_structure_changed();
        host.invalidate_canvas(None);
    }

    /// The quad set from a matrix over the source bounds, as `ApplyImmediate` does before it commits.
    pub(crate) fn set_quad_from(&mut self, matrix_for_bounds: &dyn Fn(Rect) -> Matrix) {
        let m = matrix_for_bounds(self.source);
        self.quad = corners(self.source).map(|p| m.map_point(p));
    }

    /// `End`: closes the session and asks to go back to the tool it came from.
    fn end(&mut self, host: &mut dyn EditorHost) {
        self.active = false;
        self.original = None;
        self.current = None;
        self.floating_base = None;
        if let Some(back) = self.return_to.take()
            && back != ToolId::FreeTransform
        {
            self.request = Some(ToolRequest::Select(back));
        }
        host.refresh_options();
    }

    /// `HitHandle`: 0-3 corners, 4-7 edge midpoints, 8 inside, 9 outside (rotate).
    fn hit_handle(&self, host: &dyn EditorHost, screen: ScreenPoint) -> i32 {
        let Some(view) = host.view() else { return -1 };
        let c = self.quad.map(|p| view.doc_to_screen(p));
        for (i, &corner) in c.iter().enumerate() {
            if ScreenPoint::distance(screen, corner) < 8.0 {
                return i as i32;
            }
        }
        for i in 0..4 {
            let mid = ScreenPoint::new((c[i].x + c[(i + 1) % 4].x) / 2.0, (c[i].y + c[(i + 1) % 4].y) / 2.0);
            if ScreenPoint::distance(screen, mid) < 8.0 {
                return 4 + i as i32;
            }
        }
        if polygon_contains(&self.quad, view.screen_to_doc(screen)) { 8 } else { 9 }
    }

    /// `Rebuild`: the box from a center, size and angle, as the options bar's number boxes set it.
    fn rebuild(&mut self, host: &mut dyn EditorHost, cx: f32, cy: f32, w: f32, h: f32, a: f32) {
        let m = Matrix::scale(w / 2.0, h / 2.0).post_concat(&Matrix::rotation_degrees(a)).post_concat(&Matrix::translation(cx, cy));
        self.quad = [Point::new(-1.0, -1.0), Point::new(1.0, -1.0), Point::new(1.0, 1.0), Point::new(-1.0, 1.0)].map(|p| m.map_point(p));
        self.update_preview(host, false);
    }
}

impl Tool for TransformTool {
    fn id(&self) -> ToolId {
        ToolId::FreeTransform
    }
    fn name(&self) -> &'static str {
        tr(s::EditorCommands_FreeTransform)
    }
    fn hint(&self) -> &'static str {
        tr(s::TransformTools_FreeTransformHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Arrow
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        self.active
    }
    fn take_request(&mut self) -> Option<ToolRequest> {
        self.request.take()
    }

    fn deactivate(&mut self, host: &mut dyn EditorHost) {
        if self.active {
            self.commit(host);
        }
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.active || !input.left_button {
            return;
        }
        if self.is_stale(host) {
            self.abandon(host);
            return;
        }
        self.handle = self.hit_handle(host, input.screen);
        self.drag_start = input.doc;
        self.drag_quad = self.quad;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.active || self.handle < 0 {
            return;
        }
        if self.is_stale(host) {
            self.abandon(host);
            return;
        }
        let mut delta = input.doc - self.drag_start;
        let mut mode = self.forced_mode;
        if mode == TransformMode::Free {
            if input.ctrl() && input.alt() && input.shift() {
                mode = TransformMode::Perspective;
            } else if input.ctrl() && (4..8).contains(&self.handle) {
                mode = TransformMode::Skew;
            } else if input.ctrl() && self.handle < 4 {
                mode = TransformMode::Distort;
            }
        }
        let dq = self.drag_quad;
        let mut q = dq;
        let c = center(&dq);
        let handle = self.handle;
        if handle == 8 {
            if input.shift() {
                delta = if delta.x.abs() > delta.y.abs() { Point::new(delta.x, 0.0) } else { Point::new(0.0, delta.y) };
            }
            q = dq.map(|p| p + delta);
        } else if handle == 9 || mode == TransformMode::Rotate {
            let a0 = (self.drag_start.y - c.y).atan2(self.drag_start.x - c.x);
            let a1 = (input.doc.y - c.y).atan2(input.doc.x - c.x);
            let mut angle = a1 - a0;
            if input.shift() {
                angle = (angle / (std::f32::consts::PI / 12.0)).round_ties_even() * (std::f32::consts::PI / 12.0);
            }
            let r = rotation(angle, c.x, c.y);
            q = dq.map(|p| r.map_point(p));
        } else if mode == TransformMode::Distort && handle < 4 {
            q[handle as usize] = dq[handle as usize] + delta;
        } else if mode == TransformMode::Perspective && handle < 4 {
            // Move the corner and mirror the movement on the other corner of the same horizontal edge.
            let partner = match handle {
                0 => 1,
                1 => 0,
                2 => 3,
                _ => 2,
            };
            q[handle as usize] = dq[handle as usize] + delta;
            q[partner] = dq[partner] + Point::new(-delta.x, delta.y);
        } else if mode == TransformMode::Skew && handle >= 4 {
            let (a, b) = ((handle - 4) as usize, (handle - 3) as usize % 4);
            let edge = dq[b] - dq[a];
            let length = 1e-3f32.max(edge.length());
            let dir = Point::new(edge.x / length, edge.y / length);
            let along = delta.x * dir.x + delta.y * dir.y;
            let shift = Point::new(dir.x * along, dir.y * along);
            q[a] = dq[a] + shift;
            q[b] = dq[b] + shift;
        } else {
            q = scale(&dq, handle, input.doc, input.shift(), input.alt());
        }
        self.quad = q;
        self.update_preview(host, false);
        host.refresh_options();
    }

    fn pointer_up(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {
        self.handle = -1;
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        if !self.active {
            return false;
        }
        if self.is_stale(host) {
            self.abandon(host);
            return false;
        }
        let step = if modifiers.shift { 10.0 } else { 1.0 };
        let delta = match key {
            Key::Left => Point::new(-step, 0.0),
            Key::Right => Point::new(step, 0.0),
            Key::Up => Point::new(0.0, -step),
            Key::Down => Point::new(0.0, step),
            _ => Point::default(),
        };
        if delta != Point::default() {
            self.quad = self.quad.map(|p| p + delta);
            self.update_preview(host, false);
            return true;
        }
        base_key_down(self, host, key)
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        if !self.active || host.document().is_none() {
            return;
        }
        if self.is_stale(host) {
            self.abandon(host);
            return;
        }
        self.update_preview(host, true);
        let matrix = self.current_matrix();
        if let (Some(base), Some(current)) = (self.floating_base, self.current) {
            let doc = host.document_mut().unwrap();
            if let Some((pixels, offset)) = doc.find_layer(current).and_then(|l| l.as_raster()).map(|r| (r.surface.clone(), r.offset)) {
                // Merge the floating pixels back into the layer they came from.
                let bounds = doc.bounds();
                let raster = doc.raster_mut(base).unwrap();
                raster.ensure_covers(bounds);
                let (dx, dy) = (offset.x - raster.offset.x, offset.y - raster.offset.y);
                skia::draw(raster.surface.make_mut(), pixels.pixmap(), dx, dy, SkBlend::SrcOver, 255);
                doc.remove_layer(current);
                doc.active_layer = Some(base);
                if let Some(selection) = doc.selection() {
                    let moved = transforms::transform_mask(selection, &matrix, doc.width(), doc.height(), true);
                    doc.set_selection_live(Some(moved));
                }
            }
        }
        self.end(host);
        push_history(host, &self.history_name);
        host.invalidate_canvas(None);
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        if let Some(doc) = host.document_mut()
            && let Some(state) = doc.history().current().map(|e| e.state().clone())
        {
            doc.restore_state(&state);
        }
        self.end(host);
        host.refresh_panels();
        host.invalidate_canvas(None);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.active {
            return;
        }
        let q = self.quad;
        overlay.polygon(&q, true, OverlayPen::Accent);
        for i in 0..4 {
            overlay.handle(q[i], false, 7.0);
            overlay.handle(Point::new((q[i].x + q[(i + 1) % 4].x) / 2.0, (q[i].y + q[(i + 1) % 4].y) / 2.0), false, 7.0);
        }
        overlay.circle(center(&q), 4.0, OverlayPen::White, None);
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        if !self.active {
            return vec![ToolOption::Label { text: tr(s::TransformTools_UseFreeTransform).into(), tooltip: None }];
        }
        let q = self.quad;
        let c = center(&q);
        let width = Point::distance(q[0], q[1]);
        let height = Point::distance(q[0], q[3]);
        let angle = (q[1].y - q[0].y).atan2(q[1].x - q[0].x) * 180.0 / std::f32::consts::PI;
        self.built.set((c, width, height, angle));
        let number = |id, label: &str, min, max, value: f32, format, suffix: &str, width| {
            ToolOption::number(id, label.into(), min, max, value as f64, format, Some(suffix.into())).with_width(width)
        };
        let methods: Vec<String> = ResampleMethod::ALL.iter().map(|m| m.name().to_string()).collect();
        vec![
            number("x", "X:", -100000.0, 100000.0, c.x, "0.0", "px", 80.0),
            number("y", "Y:", -100000.0, 100000.0, c.y, "0.0", "px", 80.0),
            number("w", tr(s::CropTools_WColon), -10000.0, 10000.0, width / self.source.width() * 100.0, "0.00", "%", 72.0),
            number("h", tr(s::CropTools_HColon), -10000.0, 10000.0, height / self.source.height() * 100.0, "0.00", "%", 72.0),
            number("angle", tr(s::LayerStyleDialog_AngleColon), -180.0, 180.0, angle, "0.00", "°", 72.0),
            ToolOption::Combo {
                id: "interpolation",
                label: Some(tr(s::TransformTools_InterpolationColon).into()),
                items: methods,
                selected: ResampleMethod::ALL.iter().position(|&m| m == self.interpolation).unwrap_or(0),
                width: 140.0,
                tooltip: None,
            },
            ToolOption::Separator,
            ToolOption::Button { id: "cancel", text: tr(s::DialogBuilder_Cancel).into(), tooltip: Some(tr(s::TransformTools_CancelTip).into()) },
            ToolOption::Button { id: "commit", text: tr(s::Tools_Commit).into(), tooltip: Some(tr(s::TransformTools_CommitTip).into()) },
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        let (c, width, height, angle) = self.built.get();
        match (id, value) {
            ("x", OptionValue::Number(v)) => self.rebuild(host, v as f32, c.y, width, height, angle),
            ("y", OptionValue::Number(v)) => self.rebuild(host, c.x, v as f32, width, height, angle),
            ("w", OptionValue::Number(v)) => self.rebuild(host, c.x, c.y, v as f32 / 100.0 * self.source.width(), height, angle),
            ("h", OptionValue::Number(v)) => self.rebuild(host, c.x, c.y, width, v as f32 / 100.0 * self.source.height(), angle),
            ("angle", OptionValue::Number(v)) => self.rebuild(host, c.x, c.y, width, height, v as f32),
            ("interpolation", OptionValue::Index(i)) => {
                if let Some(&m) = ResampleMethod::ALL.get(i) {
                    self.interpolation = m;
                }
            }
            ("cancel", _) => self.cancel(host),
            ("commit", _) => self.commit(host),
            _ => {}
        }
    }

}
