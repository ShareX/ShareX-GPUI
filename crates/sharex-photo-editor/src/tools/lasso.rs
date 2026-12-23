//! The Lasso, Polygonal Lasso and Magnetic Lasso tools (`Tools/LassoTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::selection::{SelectionBase, poly, select_and_mask_button};
use super::{EditorCommand, EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, constrain_45};
use crate::geometry::{Point, PointI};
use crate::imaging::SelectionMode;
use crate::imaging::retouch::LiveWire;

/// The Lasso (`LassoTool`): drag a freehand outline.
#[derive(Default)]
pub struct LassoTool {
    pub base: SelectionBase,
    points: Vec<Point>,
    dragging: bool,
    mode: SelectionMode,
}

impl Tool for LassoTool {
    fn id(&self) -> ToolId {
        ToolId::Lasso
    }
    fn name(&self) -> &'static str {
        tr(s::LassoTools_LassoTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::LassoTools_LassoHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Precise
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        if self.base.try_begin_move(host, input) {
            return;
        }
        self.mode = self.base.resolve_mode(input);
        self.points.clear();
        self.points.push(input.doc);
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.base.is_moving_selection() {
            self.base.update_move(host, input);
            return;
        }
        if !self.dragging {
            return;
        }
        if Point::distance(*self.points.last().unwrap(), input.doc) >= 0.75 {
            self.points.push(input.doc);
        }
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.base.is_moving_selection() {
            self.base.end_move(host);
            return;
        }
        if !self.dragging {
            return;
        }
        self.dragging = false;
        if self.points.len() < 3 {
            self.base.deselect_on_click(host, self.mode);
            return;
        }
        let path = poly(&self.points);
        self.points.clear();
        let aa = self.base.anti_alias;
        self.base.apply_path(host, path.as_ref(), self.mode, tr(s::AutoSelectionTools_Lasso), aa);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.dragging {
            overlay.polygon(&self.points, false, OverlayPen::Light);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = self.base.common_options(true, true);
        options.extend([ToolOption::Separator, select_and_mask_button(None)]);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if !self.base.set_common_option(id, &value) && id == "selectandmask" {
            host.run_command(EditorCommand::SelectAndMask);
        }
    }

}

/// The Polygonal Lasso (`PolygonalLassoTool`): click the corners; double-click, Enter or a click on the first point
/// closes it; Backspace or Delete takes the last point back.
#[derive(Default)]
pub struct PolygonalLassoTool {
    pub base: SelectionBase,
    points: Vec<Point>,
    hover: Point,
    mode: SelectionMode,
}

impl PolygonalLassoTool {
    fn constrained(&self, input: &ToolInput) -> Point {
        match self.points.last() {
            Some(&last) if input.shift() => constrain_45(last, input.doc),
            _ => input.doc,
        }
    }
}

impl Tool for PolygonalLassoTool {
    fn id(&self) -> ToolId {
        ToolId::PolygonalLasso
    }
    fn name(&self) -> &'static str {
        tr(s::LassoTools_PolygonalLassoTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::LassoTools_PolygonalLassoHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Precise
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        !self.points.is_empty()
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let p = self.constrained(input);
        if self.points.is_empty() {
            self.mode = self.base.resolve_mode(input);
            self.points.push(p);
        } else {
            let zoom = host.view().map_or(1.0, |v| v.zoom);
            if input.click_count >= 2 || (self.points.len() > 2 && (Point::distance(p, self.points[0]) as f64 * zoom) < 8.0) {
                self.commit(host);
                return;
            }
            self.points.push(p);
        }
        host.invalidate_overlay();
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = self.constrained(input);
        if !self.points.is_empty() {
            host.invalidate_overlay();
        }
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        if matches!(key, Key::Back | Key::Delete) && !self.points.is_empty() {
            self.points.pop();
            host.invalidate_overlay();
            return true;
        }
        base_key_down(self, host, key)
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        if self.points.len() < 3 {
            self.cancel(host);
            return;
        }
        let path = poly(&self.points);
        self.points.clear();
        let aa = self.base.anti_alias;
        self.base.apply_path(host, path.as_ref(), self.mode, tr(s::LassoTools_PolygonalLasso), aa);
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.points.clear();
        host.invalidate_overlay();
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.points.is_empty() {
            return;
        }
        let mut points = self.points.clone();
        points.push(self.hover);
        overlay.polygon(&points, false, OverlayPen::Light);
        overlay.handle(self.points[0], true, 6.0);
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        self.base.common_options(true, true)
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        self.base.set_common_option(id, &value);
    }

}

fn centre(p: PointI) -> Point {
    Point::new(p.x as f32 + 0.5, p.y as f32 + 0.5)
}

/// The Magnetic Lasso (`MagneticLassoTool`): an outline that follows edges along a live wire, dropping anchors as
/// it goes.
pub struct MagneticLassoTool {
    pub base: SelectionBase,
    committed: Vec<Point>,
    anchors: Vec<PointI>,
    live: Vec<PointI>,
    wire: Option<LiveWire>,
    mode: SelectionMode,
    active: bool,
    /// How far from the pointer an edge is looked for, in pixels.
    pub width: i32,
    /// Kept as C# keeps it; the live wire does not read it.
    pub contrast: i32,
    /// How often anchors are dropped, 0 to 100.
    pub frequency: i32,
}

impl Default for MagneticLassoTool {
    fn default() -> Self {
        Self {
            base: SelectionBase::default(),
            committed: Vec::new(),
            anchors: Vec::new(),
            live: Vec::new(),
            wire: None,
            mode: SelectionMode::Replace,
            active: false,
            width: 10,
            contrast: 10,
            frequency: 57,
        }
    }
}

impl MagneticLassoTool {
    fn add_anchor(&mut self, host: &mut dyn EditorHost, target: PointI) {
        let Some(wire) = &self.wire else { return };
        let snapped = wire.snap(target, self.width);
        let path = wire.find_path(*self.anchors.last().unwrap(), snapped, 24);
        self.committed.extend(path.iter().skip(1).map(|&p| centre(p)));
        self.anchors.push(snapped);
        self.live.clear();
        host.invalidate_overlay();
    }
}

impl Tool for MagneticLassoTool {
    fn id(&self) -> ToolId {
        ToolId::MagneticLasso
    }
    fn name(&self) -> &'static str {
        tr(s::LassoTools_MagneticLassoTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::LassoTools_MagneticLassoHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Precise
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        self.active
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let p = input.doc_pixel();
        if !self.active {
            self.mode = self.base.resolve_mode(input);
            let wire = LiveWire::new(&host.sample_image(true));
            let start = wire.snap(p, self.width);
            self.wire = Some(wire);
            self.anchors.clear();
            self.committed.clear();
            self.anchors.push(start);
            self.committed.push(centre(start));
            self.live.clear();
            self.active = true;
            return;
        }
        if input.click_count >= 2 {
            self.commit(host);
            return;
        }
        self.add_anchor(host, p);
        let zoom = host.view().map_or(1.0, |v| v.zoom);
        if self.anchors.len() > 2 && (Point::distance(input.doc, self.committed[0]) as f64 * zoom) < 8.0 {
            self.commit(host);
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.active {
            return;
        }
        let Some(wire) = &self.wire else { return };
        let snapped = wire.snap(input.doc_pixel(), self.width);
        self.live = wire.find_path(*self.anchors.last().unwrap(), snapped, 24);
        // Anchors drop by themselves as the path grows (the frequency).
        let spacing = 20.0 + (100 - self.frequency) as f32 * 1.5;
        if self.live.len() as f32 > spacing {
            let target = self.live[(spacing * 0.7) as usize];
            self.add_anchor(host, target);
        }
        host.invalidate_overlay();
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        if matches!(key, Key::Back | Key::Delete) && self.active && self.anchors.len() > 1 {
            self.anchors.pop();
            // The committed points again, from the anchors.
            let wire = self.wire.as_ref().unwrap();
            self.committed.clear();
            self.committed.push(centre(self.anchors[0]));
            for w in self.anchors.windows(2) {
                self.committed.extend(wire.find_path(w[0], w[1], 24).iter().skip(1).map(|&p| centre(p)));
            }
            host.invalidate_overlay();
            return true;
        }
        base_key_down(self, host, key)
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        if !self.active {
            return;
        }
        let Some(wire) = &self.wire else { return };
        let closing = wire.find_path(*self.anchors.last().unwrap(), self.anchors[0], 24);
        let mut points = std::mem::take(&mut self.committed);
        points.extend(closing.iter().map(|&p| centre(p)));
        self.active = false;
        // Two numbers a pixel, 66 MB for a 4K document.
        self.wire = None;
        self.live.clear();
        host.invalidate_overlay();
        if points.len() < 3 {
            return;
        }
        let aa = self.base.anti_alias;
        self.base.apply_path(host, poly(&points).as_ref(), self.mode, tr(s::LassoTools_MagneticLasso), aa);
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.active = false;
        self.wire = None;
        self.committed.clear();
        self.live.clear();
        host.invalidate_overlay();
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.active {
            return;
        }
        let mut points = self.committed.clone();
        points.extend(self.live.iter().map(|&p| centre(p)));
        overlay.polygon(&points, false, OverlayPen::Light);
        for &a in &self.anchors {
            overlay.handle(centre(a), false, 5.0);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = self.base.common_options(true, true);
        options.extend([
            ToolOption::Separator,
            ToolOption::number("width", tr(s::EditorCommands_WidthColon).into(), 1.0, 256.0, self.width as f64, "0", Some("px".into())),
            ToolOption::number("contrast", tr(s::EditorCommands_ContrastColon).into(), 1.0, 100.0, self.contrast as f64, "0", Some("%".into())),
            ToolOption::number("frequency", tr(s::LassoTools_FrequencyColon).into(), 0.0, 100.0, self.frequency as f64, "0", None),
        ]);
        options
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if self.base.set_common_option(id, &value) {
            return;
        }
        // `(int)v`: towards zero.
        match (id, value) {
            ("width", OptionValue::Number(v)) => self.width = v as i32,
            ("contrast", OptionValue::Number(v)) => self.contrast = v as i32,
            ("frequency", OptionValue::Number(v)) => self.frequency = v as i32,
            _ => {}
        }
    }

}
