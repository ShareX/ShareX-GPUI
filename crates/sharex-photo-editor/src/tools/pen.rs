//! The Pen, Freeform Pen and Curvature Pen tools (`Tools/PenTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::path::{
    Freshness, HeldAnchor, HeldSub, PathToolMode, activate_work_path, add_anchor, delete_anchor, draw_path, make_corner, mode_combo, path_changed,
    path_mut, path_of, path_operation, path_operation_buttons, start_target, target, tolerance,
};
use super::path_edit::{hit_part, move_part};
use super::{EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, constrain_45, push_history};
use crate::geometry::{Point, PointI};
use crate::imaging::retouch::LiveWire;
use crate::vector::{PathAnchor, SubPath, VectorPath};

fn mode_from(i: usize) -> Option<PathToolMode> {
    PathToolMode::ALL.get(i).copied()
}

/// The Pen (`PenTool`): click for corners and drag for smooth anchors; click the first anchor to close; Ctrl drags
/// anchors and handles; Alt converts an anchor; with Auto Add/Delete a click on the path adds or removes an anchor.
pub struct PenTool {
    /// The sub-path being drawn.
    active: Option<HeldSub>,
    drag_anchor: Option<HeldAnchor>,
    hover: Point,
    direct_drag: bool,
    direct_anchor: Option<HeldAnchor>,
    direct_part: i32,
    changed: bool,
    fresh: Freshness,
    pub mode: PathToolMode,
    pub auto_add_delete: bool,
    pub rubber_band: bool,
}

impl Default for PenTool {
    fn default() -> Self {
        Self {
            active: None,
            drag_anchor: None,
            hover: Point::default(),
            direct_drag: false,
            direct_anchor: None,
            direct_part: 0,
            changed: false,
            fresh: Freshness::default(),
            mode: PathToolMode::Path,
            auto_add_delete: true,
            rubber_band: true,
        }
    }
}

impl PenTool {
    /// Lets go of what another document or a restored state took away (see [`Freshness`]).
    fn drop_stale(&mut self, host: &dyn EditorHost) {
        if self.fresh.is_stale(host) {
            self.active = None;
            self.drag_anchor = None;
            self.direct_drag = false;
            self.direct_anchor = None;
        }
    }

    /// The sub-path being drawn, while it is still in the document.
    fn active_sub<'a>(&self, host: &'a dyn EditorHost) -> Option<&'a SubPath> {
        if self.fresh.is_stale(host) {
            return None;
        }
        self.active.as_ref()?.get(host.document()?)
    }
}

impl Tool for PenTool {
    fn id(&self) -> ToolId {
        ToolId::Pen
    }
    fn name(&self) -> &'static str {
        tr(s::PenTools_PenTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::PenTools_PenHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Pen
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        self.active.is_some()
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
        let t = target(host, false, self.mode);
        let path = t.and_then(|t| path_of(host.document().unwrap(), t)).cloned();

        // Ctrl: a temporary direct selection of anchors and handles.
        if input.ctrl()
            && let (Some(t), Some(path)) = (t, &path)
        {
            if let Some((sub, anchor, part)) = hit_part(path, input.doc, tol, true) {
                self.direct_drag = true;
                self.direct_anchor = HeldAnchor::new(host.document().unwrap(), t, sub, anchor);
                self.direct_part = part;
            }
            return;
        }

        if input.alt()
            && let (Some(t), Some(hit)) = (t, path.as_ref().and_then(|p| p.hit_anchor(input.doc, tol)))
        {
            let mut held = HeldAnchor::new(host.document().unwrap(), t, hit.sub_path, hit.index).unwrap();
            if make_corner(host, &mut held) {
                return;
            }
            self.drag_anchor = Some(held);
            self.changed = true;
            return;
        }

        if let Some(first) = self.active_sub(host).filter(|s| s.anchors.len() > 1).map(|s| s.anchors[0].point)
            && Point::distance(first, input.doc) < tol
        {
            let mut active = self.active.take().unwrap();
            active.edit(host, |s| s.closed = true);
            self.drag_anchor = HeldAnchor::new(host.document().unwrap(), active.target, active.sub, 0);
            self.changed = true;
            path_changed(host);
            return;
        }

        if self.active.is_none()
            && self.auto_add_delete
            && let (Some(t), Some(path)) = (t, &path)
        {
            if let Some(hit) = path.hit_anchor(input.doc, tol) {
                delete_anchor(host, t, hit);
                return;
            }
            if let Some(hit) = path.hit_segment(input.doc, tol) {
                add_anchor(host, t, hit);
                return;
            }
        }

        // The sub-path being drawn, when another edit has taken it away, is let go of as C#'s detached one would
        // show nothing more.
        if self.active.is_some() && self.active_sub(host).is_none() {
            self.active = None;
        }
        let last = self.active_sub(host).and_then(|s| s.anchors.last()).map(|a| a.point);
        let point = match last {
            Some(last) if input.shift() => constrain_45(last, input.doc),
            _ => input.doc,
        };
        if self.active.is_none() {
            let t = start_target(host, self.mode);
            let p = path_mut(host, t).unwrap();
            p.sub_paths.push(SubPath::default());
            let sub = p.sub_paths.len() - 1;
            self.active = HeldSub::new(host.document().unwrap(), t, sub);
        }
        let active = self.active.as_mut().unwrap();
        let mut index = 0;
        active.edit(host, |s| {
            s.anchors.push(PathAnchor::corner(point));
            index = s.anchors.len() - 1;
        });
        self.drag_anchor = HeldAnchor::new(host.document().unwrap(), active.target, active.sub, index);
        self.changed = true;
        path_changed(host);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = input.doc;
        self.drop_stale(host);
        if self.direct_drag
            && let Some(held) = &mut self.direct_anchor
        {
            let (part, alt) = (self.direct_part, input.alt());
            held.edit(host, |a| move_part(a, part, input.doc, alt));
            self.changed = true;
            path_changed(host);
            return;
        }
        if let Some(held) = &mut self.drag_anchor
            && input.is_pressed
        {
            // Dragging pulls out symmetric smooth handles.
            held.edit(host, |a| {
                a.out = input.doc;
                a.r#in = a.point - (input.doc - a.point);
                a.smooth = true;
            });
            path_changed(host);
            return;
        }
        if self.active.is_some() && self.rubber_band {
            host.invalidate_overlay();
        }
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.drag_anchor = None;
        if self.direct_drag {
            self.direct_drag = false;
            self.direct_anchor = None;
        }
        if std::mem::take(&mut self.changed) {
            push_history(host, tr(if self.active.is_none() { s::PenTools_ClosePath } else { s::PenTools_Pen }));
        }
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        self.active = None;
        host.invalidate_overlay();
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.commit(host);
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let last = self.active.as_ref().zip(self.active_sub(host)).and_then(|(held, s)| {
            let doc = host.document()?;
            let (t, sub) = held.locate(doc)?;
            HeldAnchor::new(doc, t, sub, s.anchors.len().checked_sub(1)?)
        });
        draw_path(host, overlay, last.as_ref(), &self.fresh);
        if self.rubber_band
            && let Some(last) = self.active_sub(host).and_then(|s| s.anchors.last())
        {
            let preview = VectorPath { sub_paths: vec![SubPath::new(vec![*last, PathAnchor::corner(self.hover)], false)], ..VectorPath::default() };
            overlay.path(&preview, OverlayPen::Accent, None);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![
            mode_combo(self.mode),
            ToolOption::check("autoadddelete", s::PenTools_AutoAddDelete, self.auto_add_delete),
            ToolOption::check("rubberband", s::PenTools_RubberBand, self.rubber_band),
        ];
        path_operation_buttons(&mut options);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("mode", OptionValue::Index(i)) => self.mode = mode_from(i).unwrap_or(self.mode),
            ("autoadddelete", OptionValue::Bool(v)) => self.auto_add_delete = v,
            ("rubberband", OptionValue::Bool(v)) => self.rubber_band = v,
            (id, _) => {
                path_operation(host, id);
            }
        }
    }

}

/// The Freeform Pen (`FreeformPenTool`): a free-hand drag fitted with curves; Magnetic follows edges.
pub struct FreeformPenTool {
    points: Vec<Point>,
    drawing: bool,
    wire: Option<LiveWire>,
    pub mode: PathToolMode,
    pub curve_fit: f32,
    pub magnetic: bool,
}

impl Default for FreeformPenTool {
    fn default() -> Self {
        Self { points: Vec::new(), drawing: false, wire: None, mode: PathToolMode::Path, curve_fit: 2.0, magnetic: false }
    }
}

impl Tool for FreeformPenTool {
    fn id(&self) -> ToolId {
        ToolId::FreeformPen
    }
    fn name(&self) -> &'static str {
        tr(s::PenTools_FreeformPenTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::PenTools_FreeformPenHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Pen
    }
    fn prepare_overlay(&mut self, host: &mut dyn EditorHost) {
        activate_work_path(host);
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.points.clear();
        self.points.push(input.doc);
        self.drawing = true;
        if self.magnetic {
            self.wire = Some(LiveWire::new(&host.sample_image(true)));
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.drawing {
            return;
        }
        let mut p = input.doc;
        if let Some(wire) = &self.wire {
            let snapped = wire.snap(PointI::new(p.x as i32, p.y as i32), 6);
            p = Point::new(snapped.x as f32 + 0.5, snapped.y as f32 + 0.5);
        }
        if self.points.last().is_some_and(|&last| Point::distance(last, p) >= 1.0) {
            self.points.push(p);
        }
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.drawing || host.document().is_none() {
            return;
        }
        self.drawing = false;
        self.wire = None;
        if self.points.len() < 2 {
            return;
        }
        let closed = self.points.len() > 3 && Point::distance(self.points[0], self.points[self.points.len() - 1]) < tolerance(host) * 2.0;
        let sub = VectorPath::from_freehand(&self.points, self.curve_fit, closed);
        let t = start_target(host, self.mode);
        if let Some(p) = path_mut(host, t) {
            p.sub_paths.push(sub);
        }
        self.points.clear();
        path_changed(host);
        push_history(host, tr(s::PenTools_FreeformPen));
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        draw_path(host, overlay, None, &Freshness::default());
        if self.drawing {
            overlay.polygon(&self.points, false, OverlayPen::Accent);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![
            mode_combo(self.mode),
            ToolOption::number("curvefit", tr(s::PenTools_CurveFitColon).into(), 0.5, 10.0, self.curve_fit as f64, "0.0", Some("px".into())).with_increment(0.5),
            ToolOption::check("magnetic", s::PenTools_Magnetic, self.magnetic),
        ];
        path_operation_buttons(&mut options);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("mode", OptionValue::Index(i)) => self.mode = mode_from(i).unwrap_or(self.mode),
            ("curvefit", OptionValue::Number(v)) => self.curve_fit = v as f32,
            ("magnetic", OptionValue::Bool(v)) => self.magnetic = v,
            (id, _) => {
                path_operation(host, id);
            }
        }
    }

}

/// The Curvature Pen (`CurvaturePenTool`): each click adds a point the curve passes through; a click on the first
/// point closes it, a double-click ends it.
#[derive(Default)]
pub struct CurvaturePenTool {
    points: Vec<Point>,
    active: Option<HeldSub>,
    hover: Point,
    fresh: Freshness,
    pub mode: PathToolMode,
}

impl CurvaturePenTool {
    /// Lets go of a sub-path another document or a restored state took away (see [`Freshness`]).
    fn drop_stale(&mut self, host: &dyn EditorHost) {
        if self.fresh.is_stale(host) {
            self.active = None;
            self.points.clear();
        }
    }

    /// `Rebuild`: the sub-path through the points.
    fn rebuild(&mut self, host: &mut dyn EditorHost, closed: bool) {
        let Some(active) = &mut self.active else { return };
        let rebuilt = VectorPath::from_curvature_points(&self.points, closed);
        active.edit(host, |s| {
            s.anchors = rebuilt.anchors;
            s.closed = closed;
        });
        path_changed(host);
    }

    fn finish(&mut self, host: &mut dyn EditorHost) {
        self.active = None;
        self.points.clear();
        push_history(host, tr(s::PenTools_CurvaturePen));
        path_changed(host);
    }
}

impl Tool for CurvaturePenTool {
    fn id(&self) -> ToolId {
        ToolId::CurvaturePen
    }
    fn name(&self) -> &'static str {
        tr(s::PenTools_CurvaturePenTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::PenTools_CurvaturePenHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Pen
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        self.active.is_some()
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
        // A sub-path another edit took away is let go of, as C#'s detached one would show nothing more.
        if self.active.as_ref().is_some_and(|a| a.get(host.document().unwrap()).is_none()) {
            self.active = None;
            self.points.clear();
        }
        if self.active.is_some() && self.points.len() > 2 && Point::distance(self.points[0], input.doc) < tolerance(host) {
            self.rebuild(host, true);
            self.finish(host);
            return;
        }
        if self.active.is_none() {
            let t = start_target(host, self.mode);
            let p = path_mut(host, t).unwrap();
            p.sub_paths.push(SubPath::default());
            let sub = p.sub_paths.len() - 1;
            self.active = HeldSub::new(host.document().unwrap(), t, sub);
            self.points.clear();
        }
        self.points.push(input.doc);
        if input.click_count >= 2 {
            self.rebuild(host, false);
            self.finish(host);
            return;
        }
        self.rebuild(host, false);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = input.doc;
        if self.active.is_some() {
            host.invalidate_overlay();
        }
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        self.drop_stale(host);
        if self.active.is_some() {
            self.finish(host);
        }
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.commit(host);
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        draw_path(host, overlay, None, &self.fresh);
        if self.active.is_none() || self.points.is_empty() || self.fresh.is_stale(host) {
            return;
        }
        let mut points = self.points.clone();
        points.push(self.hover);
        let preview = VectorPath { sub_paths: vec![VectorPath::from_curvature_points(&points, false)], ..VectorPath::default() };
        overlay.path(&preview, OverlayPen::Accent, None);
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![mode_combo(self.mode)];
        path_operation_buttons(&mut options);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("mode", OptionValue::Index(i)) => self.mode = mode_from(i).unwrap_or(self.mode),
            (id, _) => {
                path_operation(host, id);
            }
        }
    }

}
