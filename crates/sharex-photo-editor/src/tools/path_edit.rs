//! The anchor point, Path Selection and Direct Selection tools (`Tools/PathEditTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::path::{
    Freshness, HeldAnchor, HeldSub, PathTarget, PathToolMode, activate_work_path, add_anchor, delete_anchor, draw_path, make_corner, path_changed,
    path_mut, path_of, path_operation, path_operation_buttons, peek_target, target, tolerance,
};
use super::{EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, drag_rect, push_history};
use crate::document::PhotoDocument;
use crate::geometry::Point;
use crate::layer::{LayerContent, LayerId};
use crate::vector::{FillType, PathAnchor, SubPath, VectorPath};

/// `DirectSelectionTool.MovePart`: moves an anchor (part 0) or one of its handles (1 in, 2 out), keeping a smooth
/// anchor's handles in line.
pub(crate) fn move_part(anchor: &mut PathAnchor, part: i32, position: Point, break_smooth: bool) {
    if part == 0 {
        anchor.offset(position - anchor.point);
        return;
    }
    if break_smooth {
        anchor.smooth = false;
    }
    let mirror = |anchor: &PathAnchor, other: Point| {
        let dir = anchor.point - position;
        let length = Point::distance(other, anchor.point);
        let d = 1e-3f32.max(dir.length());
        anchor.point + Point::new(dir.x / d * length, dir.y / d * length)
    };
    if part == 1 {
        anchor.r#in = position;
        if anchor.smooth && anchor.has_out() {
            anchor.out = mirror(anchor, anchor.out);
        }
    } else {
        anchor.out = position;
        if anchor.smooth && anchor.has_in() {
            anchor.r#in = mirror(anchor, anchor.r#in);
        }
    }
}

/// The anchor part a press lands on, in C#'s order: each anchor's in handle, out handle, then the anchor.
fn hit_part(path: &VectorPath, p: Point, tol: f32, with_point: bool) -> Option<(usize, usize, i32)> {
    for (si, sub) in path.sub_paths.iter().enumerate() {
        for (ai, a) in sub.anchors.iter().enumerate() {
            if a.has_in() && Point::distance(a.r#in, p) < tol {
                return Some((si, ai, 1));
            }
            if a.has_out() && Point::distance(a.out, p) < tol {
                return Some((si, ai, 2));
            }
            if with_point && Point::distance(a.point, p) < tol {
                return Some((si, ai, 0));
            }
        }
    }
    None
}

/// The top shape layer whose path is under a point (`AllLayers.OfType<ShapeLayer>().LastOrDefault(...)`).
fn shape_under(host: &dyn EditorHost, p: Point, tol: f32, visible_only: bool) -> Option<LayerId> {
    let doc = host.document()?;
    doc.all_layers()
        .into_iter()
        .filter(|l| match &l.content {
            LayerContent::Shape(shape) => (!visible_only || doc.is_effectively_visible(l.id())) && shape.path.hit_sub_path(p, tol).is_some(),
            _ => false,
        })
        .map(|l| l.id())
        .next_back()
}

/// The Add Anchor Point, Delete Anchor Point and Convert Point tools (`AnchorPointTool`).
pub struct AnchorPointTool {
    id: ToolId,
    converting: Option<HeldAnchor>,
    part: i32,
    changed: bool,
    fresh: Freshness,
}

impl AnchorPointTool {
    pub fn new(id: ToolId) -> Self {
        Self { id, converting: None, part: 0, changed: false, fresh: Freshness::default() }
    }
}

impl Tool for AnchorPointTool {
    fn id(&self) -> ToolId {
        self.id
    }
    fn name(&self) -> &'static str {
        tr(match self.id {
            ToolId::AddAnchorPoint => s::PathEditTools_AddAnchorPointTool,
            ToolId::DeleteAnchorPoint => s::PathEditTools_DeleteAnchorPointTool,
            _ => s::PathEditTools_ConvertPointTool,
        })
    }
    fn hint(&self) -> &'static str {
        tr(match self.id {
            ToolId::AddAnchorPoint => s::PathEditTools_AddAnchorPointHint,
            ToolId::DeleteAnchorPoint => s::PathEditTools_DeleteAnchorPointHint,
            _ => s::PathEditTools_ConvertPointHint,
        })
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Pen
    }
    fn prepare_overlay(&mut self, host: &mut dyn EditorHost) {
        activate_work_path(host);
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(t) = target(host, false, PathToolMode::Path) else { return };
        if !input.left_button {
            return;
        }
        self.fresh.mark(host);
        let tol = tolerance(host);
        let Some(path) = path_of(host.document().unwrap(), t).cloned() else { return };
        match self.id {
            ToolId::AddAnchorPoint => {
                if let Some(hit) = path.hit_segment(input.doc, tol) {
                    add_anchor(host, t, hit);
                }
            }
            ToolId::DeleteAnchorPoint => {
                if let Some(hit) = path.hit_anchor(input.doc, tol) {
                    delete_anchor(host, t, hit);
                }
            }
            _ => {
                if let Some((si, ai, part)) = hit_part(&path, input.doc, tol, false) {
                    self.converting = HeldAnchor::new(host.document().unwrap(), t, si, ai);
                    self.part = part;
                    return;
                }
                if let Some(hit) = path.hit_anchor(input.doc, tol) {
                    let mut held = HeldAnchor::new(host.document().unwrap(), t, hit.sub_path, hit.index).unwrap();
                    if !make_corner(host, &mut held) {
                        self.converting = Some(held);
                        self.part = 0;
                    }
                }
            }
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.fresh.is_stale(host) {
            self.converting = None;
        }
        let Some(held) = &mut self.converting else { return };
        let part = self.part;
        held.edit(host, |a| {
            if part == 0 {
                a.out = input.doc;
                a.r#in = a.point - (input.doc - a.point);
                a.smooth = true;
            } else {
                // Dragging a handle with the convert tool breaks the smooth link.
                a.smooth = false;
                if part == 1 {
                    a.r#in = input.doc;
                } else {
                    a.out = input.doc;
                }
            }
        });
        self.changed = true;
        path_changed(host);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.converting = None;
        if std::mem::take(&mut self.changed) {
            push_history(host, tr(s::PathEditTools_ConvertPoint));
        }
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        draw_path(host, overlay, None, &self.fresh);
    }

}

/// A boolean operation of Path Selection's Combine buttons (`SKPathOp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathOp {
    Union,
    Difference,
    Intersect,
    Xor,
}

/// A sub-path as `VectorPath.ToSKPath` writes it (a line where neither end has a handle), then closed with a straight
/// edge: linesweeper takes closed contours only, and Skia's PathOps fills an open one as closed with a line.
fn to_bez(sub: &SubPath) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let p = |p: Point| kurbo::Point::new(p.x as f64, p.y as f64);
    let Some(first) = sub.anchors.first() else { return path };
    path.move_to(p(first.point));
    for i in 0..sub.segment_count() {
        let (_, c0, c1, p1) = sub.segment(i);
        let (a, b) = (sub.anchors[i], sub.anchors[(i + 1) % sub.anchors.len()]);
        if !a.has_out() && !b.has_in() {
            path.line_to(p(p1));
        } else {
            path.curve_to(p(c0), p(c1), p(p1));
        }
    }
    path.close_path();
    path
}

/// A Skia path for linesweeper: conics as the cubic `FromSKPath` makes of them, and every contour closed (PathOps
/// fills an open one as closed).
pub(crate) fn sk_to_bez(path: &crate::sk_path::SkPath) -> kurbo::BezPath {
    use crate::sk_path::Verb;
    let mut out = kurbo::BezPath::new();
    let p = |p: Point| kurbo::Point::new(p.x as f64, p.y as f64);
    let (mut last, mut open) = (Point::default(), false);
    for v in &path.verbs {
        match *v {
            Verb::Move(m) => {
                if open {
                    out.close_path();
                }
                out.move_to(p(m));
                (last, open) = (m, true);
            }
            Verb::Line(e) if open => {
                out.line_to(p(e));
                last = e;
            }
            Verb::Quad(c, e) if open => {
                out.quad_to(p(c), p(e));
                last = e;
            }
            Verb::Conic(c, e, w) if open => {
                let k = 4.0 / 3.0 * w / (1.0 + w);
                let c0 = last + Point::new((c.x - last.x) * k, (c.y - last.y) * k);
                let c1 = e + Point::new((c.x - e.x) * k, (c.y - e.y) * k);
                out.curve_to(p(c0), p(c1), p(e));
                last = e;
            }
            Verb::Cubic(a, b, e) if open => {
                out.curve_to(p(a), p(b), p(e));
                last = e;
            }
            Verb::Close if open => {
                out.close_path();
                open = false;
            }
            _ => {}
        }
    }
    if open {
        out.close_path();
    }
    out
}

/// A path filled even-odd as linesweeper's non-zero contours (outer ones one way, holes the other), so an operation
/// on it keeps its holes, as PathOps honours each operand's fill type. `None` when that fails.
pub(crate) fn even_odd_to_nonzero(path: &kurbo::BezPath) -> Option<kurbo::BezPath> {
    let contours = sharex_panic::catch_unwind(|| linesweeper::binary_op(path, &kurbo::BezPath::new(), linesweeper::FillRule::EvenOdd, linesweeper::BinaryOp::Union))
        .ok()?
        .ok()?;
    let mut out = kurbo::BezPath::new();
    for contour in contours.contours() {
        out.extend(contour.path.elements().iter().copied());
    }
    Some(out)
}

/// `VectorPath.FromSKPath` over a kurbo path: lines become corners, quadratics their cubic, and a closing anchor on
/// the first one merges into it.
pub(crate) fn from_bez(path: &kurbo::BezPath, fill_type: FillType) -> VectorPath {
    let mut result = VectorPath { sub_paths: Vec::new(), fill_type };
    let pt = |p: kurbo::Point| Point::new(p.x as f32, p.y as f32);
    let mut current: Option<usize> = None;
    let mut last = Point::default();
    for el in path.elements() {
        match *el {
            kurbo::PathEl::MoveTo(p) => {
                result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(pt(p))], false));
                current = Some(result.sub_paths.len() - 1);
                last = pt(p);
            }
            kurbo::PathEl::LineTo(p) => {
                let c = *current.get_or_insert_with(|| {
                    result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(last)], false));
                    result.sub_paths.len() - 1
                });
                result.sub_paths[c].anchors.push(PathAnchor::corner(pt(p)));
                last = pt(p);
            }
            kurbo::PathEl::QuadTo(q, p) => {
                let c = *current.get_or_insert_with(|| {
                    result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(last)], false));
                    result.sub_paths.len() - 1
                });
                let (q, p) = (pt(q), pt(p));
                let c0 = last + Point::new((q.x - last.x) * 2.0 / 3.0, (q.y - last.y) * 2.0 / 3.0);
                let c1 = p + Point::new((q.x - p.x) * 2.0 / 3.0, (q.y - p.y) * 2.0 / 3.0);
                result.sub_paths[c].anchors.last_mut().unwrap().out = c0;
                result.sub_paths[c].anchors.push(PathAnchor::new(p, c1, p, false));
                last = p;
            }
            kurbo::PathEl::CurveTo(c0, c1, p) => {
                let c = *current.get_or_insert_with(|| {
                    result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(last)], false));
                    result.sub_paths.len() - 1
                });
                result.sub_paths[c].anchors.last_mut().unwrap().out = pt(c0);
                result.sub_paths[c].anchors.push(PathAnchor::new(pt(p), pt(c1), pt(p), false));
                last = pt(p);
            }
            kurbo::PathEl::ClosePath => {
                if let Some(c) = current.take() {
                    let sub = &mut result.sub_paths[c];
                    sub.closed = true;
                    // Merge a duplicated closing anchor into the first anchor.
                    let n = sub.anchors.len();
                    if n > 1 && Point::distance(sub.anchors[0].point, sub.anchors[n - 1].point) < 0.01 {
                        sub.anchors[0].r#in = sub.anchors[n - 1].r#in;
                        sub.anchors.pop();
                    }
                }
            }
        }
    }
    result.sub_paths.retain(|s| !s.anchors.is_empty());
    result
}

/// `SKPath.Op`: `None` when the operation fails (a panic in the library counts as one too).
pub(crate) fn path_op(a: &kurbo::BezPath, b: &kurbo::BezPath, op: PathOp) -> Option<kurbo::BezPath> {
    let op = match op {
        PathOp::Union => linesweeper::BinaryOp::Union,
        PathOp::Difference => linesweeper::BinaryOp::Difference,
        PathOp::Intersect => linesweeper::BinaryOp::Intersection,
        PathOp::Xor => linesweeper::BinaryOp::Xor,
    };
    let contours = sharex_panic::catch_unwind(|| linesweeper::binary_op(a, b, linesweeper::FillRule::NonZero, op)).ok()?.ok()?;
    let mut out = kurbo::BezPath::new();
    for contour in contours.contours() {
        out.extend(contour.path.elements().iter().copied());
    }
    Some(out)
}

/// The Path Selection tool (`PathSelectionTool`): selects whole sub-paths (Shift adds, Alt copies) to move or
/// delete them, and combines the sub-paths of the path.
#[derive(Default)]
pub struct PathSelectionTool {
    selected: Vec<HeldSub>,
    last: Point,
    dragging: bool,
    moved: bool,
    fresh: Freshness,
}

impl PathSelectionTool {
    /// Lets go of sub-paths another document or a restored state took away (see [`Freshness`]).
    fn drop_stale(&mut self, host: &dyn EditorHost) {
        if self.fresh.is_stale(host) {
            self.selected.clear();
            self.dragging = false;
        }
    }

    /// `Combine`: the sub-paths folded into one with an operation, in order.
    pub fn combine(&mut self, host: &mut dyn EditorHost, op: PathOp) {
        let Some(t) = target(host, false, PathToolMode::Path) else { return };
        let Some(path) = path_of(host.document().unwrap(), t) else { return };
        if path.sub_paths.len() < 2 {
            return;
        }
        let mut result: Option<kurbo::BezPath> = None;
        for sub in &path.sub_paths {
            let piece = to_bez(sub);
            result = Some(match result {
                None => piece,
                // C# goes on from an empty path when an operation fails.
                Some(r) => path_op(&r, &piece, op).unwrap_or_default(),
            });
        }
        let Some(result) = result else { return };
        // PathOps gives an even-odd result.
        let merged = from_bez(&result, FillType::EvenOdd);
        let p = path_mut(host, t).unwrap();
        p.sub_paths = merged.sub_paths;
        p.fill_type = merged.fill_type;
        self.selected.clear();
        path_changed(host);
        push_history(host, tr(s::Enum_PathCombine_Combine));
    }
}

impl Tool for PathSelectionTool {
    fn id(&self) -> ToolId {
        ToolId::PathSelection
    }
    fn name(&self) -> &'static str {
        tr(s::PathEditTools_PathSelectionTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::PathEditTools_PathSelectionHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Arrow
    }
    fn prepare_overlay(&mut self, host: &mut dyn EditorHost) {
        activate_work_path(host);
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.drop_stale(host);
        self.fresh.mark(host);
        let tol = tolerance(host);
        let mut t = target(host, false, PathToolMode::Path);
        let on_path = t.and_then(|t| path_of(host.document().unwrap(), t)).and_then(|p| p.hit_sub_path(input.doc, tol)).is_some();
        // Clicking a shape layer's path on the canvas activates that layer.
        if !on_path && let Some(hit) = shape_under(host, input.doc, tol, true) {
            let doc = host.document_mut().unwrap();
            doc.active_layer = Some(hit);
            doc.active_path = None;
            host.refresh_panels();
            t = Some(PathTarget::Shape(hit));
        }
        let sub = t.and_then(|t| path_of(host.document().unwrap(), t)).and_then(|p| p.hit_sub_path(input.doc, tol));
        if !input.shift() {
            self.selected.clear();
        }
        if let (Some(t), Some(mut sub)) = (t, sub) {
            if input.alt() {
                let p = path_mut(host, t).unwrap();
                // `SubPath.Clone()`: new objects, so new ids.
                let copy = p.sub_paths[sub].duplicate();
                p.sub_paths.push(copy);
                sub = p.sub_paths.len() - 1;
            }
            let doc = host.document().unwrap();
            let already = self.selected.iter().any(|h| h.locate(doc) == Some((t, sub)));
            if !already && let Some(held) = HeldSub::new(doc, t, sub) {
                self.selected.push(held);
            }
            self.dragging = true;
            self.last = input.doc;
        }
        host.invalidate_overlay();
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.drop_stale(host);
        if !self.dragging {
            return;
        }
        let delta = input.doc - self.last;
        self.last = input.doc;
        for held in &mut self.selected {
            held.edit(host, |s| {
                for a in &mut s.anchors {
                    a.offset(delta);
                }
            });
        }
        self.moved = true;
        path_changed(host);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.dragging = false;
        if std::mem::take(&mut self.moved) {
            push_history(host, tr(s::PathEditTools_MovePath));
        }
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        self.drop_stale(host);
        if matches!(key, Key::Delete | Key::Back)
            && !self.selected.is_empty()
            && let Some(t) = target(host, false, PathToolMode::Path)
        {
            let doc = host.document().unwrap();
            let mut doomed: Vec<usize> = self.selected.iter().filter_map(|h| h.locate(doc)).filter(|(ht, _)| *ht == t).map(|(_, s)| s).collect();
            doomed.sort_unstable();
            doomed.dedup();
            if let Some(p) = path_mut(host, t) {
                for sub in doomed.into_iter().rev() {
                    p.sub_paths.remove(sub);
                }
            }
            self.selected.clear();
            path_changed(host);
            push_history(host, tr(s::EditorCommands_DeletePath));
            return true;
        }
        base_key_down(self, host, key)
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some(doc) = host.document() else { return };
        let Some(path) = peek_target(doc, PathToolMode::Path).and_then(|t| path_of(doc, t)) else { return };
        overlay.path(path, OverlayPen::Accent, None);
        if self.fresh.is_stale(host) {
            return;
        }
        for held in &self.selected {
            if let Some(s) = held.get(doc) {
                for a in &s.anchors {
                    overlay.handle(a.point, true, 6.0);
                }
            }
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![
            ToolOption::Button { id: "combine", text: tr(s::PathEditTools_Combine).into(), tooltip: Some(tr(s::PathEditTools_CombineTip).into()) },
            ToolOption::Button { id: "subtract", text: tr(s::BlendModes_Subtract).into(), tooltip: Some(tr(s::PathEditTools_SubtractTip).into()) },
            ToolOption::button("intersect", tr(s::PathEditTools_Intersect)),
            ToolOption::button("exclude", tr(s::PathEditTools_Exclude)),
        ];
        path_operation_buttons(&mut options);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, _value: OptionValue) {
        match id {
            "combine" => self.combine(host, PathOp::Union),
            "subtract" => self.combine(host, PathOp::Difference),
            "intersect" => self.combine(host, PathOp::Intersect),
            "exclude" => self.combine(host, PathOp::Xor),
            id => {
                path_operation(host, id);
            }
        }
    }

}

/// The Direct Selection tool (`DirectSelectionTool`): selects anchors and handles (Shift adds, a drag on empty
/// canvas selects the anchors inside), moves and nudges them (Alt breaks a smooth anchor), and deletes anchors.
#[derive(Default)]
pub struct DirectSelectionTool {
    /// Anchors and the part of each (0 the anchor, 1 in, 2 out); C#'s list can hold one twice.
    selected: Vec<(HeldAnchor, i32)>,
    last: Point,
    dragging: bool,
    moved: bool,
    marquee_start: Option<Point>,
    marquee_end: Point,
    fresh: Freshness,
}

impl DirectSelectionTool {
    /// Lets go of anchors another document or a restored state took away (see [`Freshness`]).
    fn drop_stale(&mut self, host: &dyn EditorHost) {
        if self.fresh.is_stale(host) {
            self.selected.clear();
            self.dragging = false;
        }
    }

    fn part_position(a: &PathAnchor, part: i32) -> Point {
        match part {
            0 => a.point,
            1 => a.r#in,
            _ => a.out,
        }
    }

    /// Where each selected anchor is now, in the target path (`None` for one that is gone).
    fn places(&self, doc: &PhotoDocument) -> Vec<Option<(PathTarget, usize, usize)>> {
        self.selected.iter().map(|(h, _)| h.locate(doc)).collect()
    }

    /// Moves every selected part by `delta`, the same anchor as often as the list holds it (as C# does).
    fn move_selected(&mut self, host: &mut dyn EditorHost, delta: Point, break_smooth: bool) {
        let places = self.places(host.document().unwrap());
        for (place, &(_, part)) in places.iter().zip(&self.selected) {
            let Some((t, s, i)) = *place else { continue };
            if let Some(a) = path_mut(host, t).and_then(|p| p.sub_paths.get_mut(s)?.anchors.get_mut(i)) {
                let position = Self::part_position(a, part) + delta;
                move_part(a, part, position, break_smooth);
            }
        }
    }
}

impl Tool for DirectSelectionTool {
    fn id(&self) -> ToolId {
        ToolId::DirectSelection
    }
    fn name(&self) -> &'static str {
        tr(s::PathEditTools_DirectSelectionTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::PathEditTools_DirectSelectionHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Arrow
    }
    fn prepare_overlay(&mut self, host: &mut dyn EditorHost) {
        activate_work_path(host);
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let t = target(host, false, PathToolMode::Path);
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.drop_stale(host);
        self.fresh.mark(host);
        let tol = tolerance(host);
        let t = match t {
            Some(t) => t,
            None => {
                let Some(hit) = shape_under(host, input.doc, tol, false) else { return };
                host.document_mut().unwrap().active_layer = Some(hit);
                host.refresh_panels();
                PathTarget::Shape(hit)
            }
        };
        let doc = host.document().unwrap();
        let Some(path) = path_of(doc, t) else { return };
        if let Some((si, ai, part)) = hit_part(path, input.doc, tol, true) {
            let places = self.places(doc);
            let same = |p: &Option<(PathTarget, usize, usize)>| *p == Some((t, si, ai));
            if !input.shift() && !places.iter().any(same) {
                self.selected.clear();
            }
            if part != 0 {
                let places = self.places(doc);
                let mut keep = places.iter().map(|p| !same(p));
                self.selected.retain(|_| keep.next().unwrap());
            }
            let places = self.places(doc);
            let present = places.iter().zip(&self.selected).any(|(p, (_, pp))| same(p) && *pp == part);
            if !present && let Some(held) = HeldAnchor::new(doc, t, si, ai) {
                self.selected.push((held, part));
            }
            self.dragging = true;
            self.last = input.doc;
        } else {
            if !input.shift() {
                self.selected.clear();
            }
            self.marquee_start = Some(input.doc);
            self.marquee_end = input.doc;
        }
        host.invalidate_overlay();
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.marquee_start.is_some() {
            self.marquee_end = input.doc;
            host.invalidate_overlay();
            return;
        }
        self.drop_stale(host);
        if !self.dragging {
            return;
        }
        let delta = input.doc - self.last;
        self.last = input.doc;
        self.move_selected(host, delta, input.alt());
        self.moved = true;
        path_changed(host);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if let Some(start) = self.marquee_start.take() {
            let rect = drag_rect(start, self.marquee_end, false, false);
            if let Some(t) = target(host, false, PathToolMode::Path)
                && let Some(path) = path_of(host.document().unwrap(), t)
            {
                let doc = host.document().unwrap();
                for (si, sub) in path.sub_paths.iter().enumerate() {
                    for (ai, a) in sub.anchors.iter().enumerate() {
                        if rect.contains(a.point)
                            && let Some(held) = HeldAnchor::new(doc, t, si, ai)
                        {
                            self.selected.push((held, 0));
                        }
                    }
                }
            }
            host.invalidate_overlay();
            return;
        }
        self.dragging = false;
        if std::mem::take(&mut self.moved) {
            push_history(host, tr(s::PathEditTools_DragAnchor));
        }
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        self.drop_stale(host);
        let t = target(host, false, PathToolMode::Path);
        if matches!(key, Key::Delete | Key::Back)
            && !self.selected.is_empty()
            && let Some(t) = t
            && path_mut(host, t).is_some()
        {
            let places = self.places(host.document().unwrap());
            let doomed: Vec<(usize, usize)> = places
                .iter()
                .zip(&self.selected)
                .filter_map(|(p, (_, part))| p.filter(|(pt, _, _)| *pt == t && *part == 0).map(|(_, s, i)| (s, i)))
                .collect();
            let p = path_mut(host, t).unwrap();
            for (si, sub) in p.sub_paths.iter_mut().enumerate() {
                let mut i = 0;
                sub.anchors.retain(|_| {
                    let keep = !doomed.contains(&(si, i));
                    i += 1;
                    keep
                });
            }
            p.sub_paths.retain(|s| s.anchors.len() >= 2);
            self.selected.clear();
            path_changed(host);
            push_history(host, tr(s::PathEditTools_DeleteAnchorPoint));
            return true;
        }
        let step = if modifiers.shift { 10.0 } else { 1.0 };
        let delta = match key {
            Key::Left => Point::new(-step, 0.0),
            Key::Right => Point::new(step, 0.0),
            Key::Up => Point::new(0.0, -step),
            Key::Down => Point::new(0.0, step),
            _ => Point::default(),
        };
        if delta != Point::default() && !self.selected.is_empty() {
            self.move_selected(host, delta, false);
            path_changed(host);
            push_history(host, tr(s::PathEditTools_NudgeAnchor));
            return true;
        }
        base_key_down(self, host, key)
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        if let Some(doc) = host.document()
            && let Some(t) = peek_target(doc, PathToolMode::Path)
            && let Some(path) = path_of(doc, t)
        {
            overlay.path(path, OverlayPen::Accent, None);
            let places = if self.fresh.is_stale(host) { Vec::new() } else { self.places(doc) };
            let selected = |si: usize, ai: usize| places.contains(&Some((t, si, ai)));
            overlay.path_anchors(path, &selected, true);
        }
        if let Some(start) = self.marquee_start {
            overlay.rect(drag_rect(start, self.marquee_end, false, false), OverlayPen::Light);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = Vec::new();
        path_operation_buttons(&mut options);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, _value: OptionValue) {
        path_operation(host, id);
    }

}

#[cfg(test)]
mod tests {
    use super::{PathOp, even_odd_to_nonzero, from_bez, path_op};
    use crate::geometry::Point;
    use crate::vector::FillType;

    fn square(path: &mut kurbo::BezPath, x0: f64, y0: f64, x1: f64, y1: f64) {
        path.move_to((x0, y0));
        path.line_to((x1, y0));
        path.line_to((x1, y1));
        path.line_to((x0, y1));
        path.close_path();
    }

    /// An even-odd path whose hole winds the same way as its outline keeps the hole through a combine, as PathOps
    /// reads each operand with its own fill type.
    #[test]
    fn an_even_odd_operand_keeps_its_holes() {
        let mut ring = kurbo::BezPath::new();
        square(&mut ring, 0.0, 0.0, 20.0, 20.0);
        square(&mut ring, 5.0, 5.0, 15.0, 15.0);
        let mut far = kurbo::BezPath::new();
        square(&mut far, 30.0, 0.0, 40.0, 10.0);
        let ring = even_odd_to_nonzero(&ring).unwrap();
        let combined = from_bez(&path_op(&ring, &far, PathOp::Union).unwrap(), FillType::EvenOdd);
        assert!(combined.contains(Point::new(2.0, 2.0)));
        assert!(!combined.contains(Point::new(10.0, 10.0)), "the hole");
        assert!(combined.contains(Point::new(35.0, 5.0)));
    }

    /// Where a hole touches the outline at two points, linesweeper splits the result into two notched contours that
    /// meet there, where PathOps (with the first operand clockwise on screen) keeps an outline and a hole. One
    /// operation fills the same area either way, but combining the contours again leaves the hole empty, where C#
    /// fills it back in (#869). The shapes are `tools 116`'s rectangle and triangle: the
    /// overlap touches the outline at (16, 8) and (16, 12).
    #[test]
    fn a_hole_touching_the_outline_twice_splits_into_notched_contours() {
        let mut rect = kurbo::BezPath::new();
        square(&mut rect, 2.0, 2.0, 16.0, 14.0);
        let mut tri = kurbo::BezPath::new();
        tri.move_to((10.0, 8.0));
        tri.line_to((28.0, 8.0));
        tri.line_to((28.0, 20.0));
        tri.close_path();
        let xor = from_bez(&path_op(&rect, &tri, PathOp::Xor).unwrap(), FillType::EvenOdd);
        let hole = Point::new(14.0, 9.5);
        assert!(!xor.contains(hole));
        assert!(xor.contains(Point::new(4.0, 4.0)) && xor.contains(Point::new(24.0, 12.0)));
        // Combine: each sub-path filled on its own, folded with a union.
        assert_eq!(xor.sub_paths.len(), 2);
        let pieces: Vec<_> = xor.sub_paths.iter().map(super::to_bez).collect();
        let combined = from_bez(&path_op(&pieces[0], &pieces[1], PathOp::Union).unwrap(), FillType::EvenOdd);
        assert!(!combined.contains(hole), "C#'s PathOps fills the hole back in here");
        assert!(combined.contains(Point::new(4.0, 4.0)) && combined.contains(Point::new(24.0, 12.0)));
    }
}
