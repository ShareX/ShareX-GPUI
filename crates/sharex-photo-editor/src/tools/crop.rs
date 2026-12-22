//! The Crop and Perspective Crop tools (`Tools/CropTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::view::ScreenPoint;
use super::{EditorHost, OptionValue, Overlay, OverlayItem, OverlayPen, Tool, ToolId, ToolInput, ToolOption, drag_rect, fit_view, format_args, polygon_contains, push_history, bitmap_too_large};
use crate::color::Color;
use crate::geometry::{Matrix, Point, Rect, Size, round_i};
use crate::transforms;

/// `SKMatrix.Invert()`: the inverse, or the all-zero matrix when there is none.
fn invert(m: &Matrix) -> Matrix {
    m.try_invert().unwrap_or(Matrix::new([0.0; 9]))
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

/// The ratio presets (`Strings.CropTools_Ratio`, the original ratio as -1, then the fixed ones).
fn ratio_presets() -> [(String, (f32, f32)); 7] {
    [
        (tr(s::CropTools_Ratio).into(), (0.0, 0.0)),
        (tr(s::CropTools_OriginalRatio).into(), (-1.0, -1.0)),
        (tr(s::CropTools_RatioSquare).into(), (1.0, 1.0)),
        ("4 : 5 (8 : 10)".into(), (4.0, 5.0)),
        ("5 : 7".into(), (5.0, 7.0)),
        ("2 : 3 (4 : 6)".into(), (2.0, 3.0)),
        ("16 : 9".into(), (16.0, 9.0)),
    ]
}

/// The Crop tool (`CropTool`): a box that can be moved, resized from its handles and rotated from outside it, cut
/// on Commit (Enter or a double-click inside).
pub struct CropTool {
    center: Point,
    size: Size,
    angle: f32,
    active: bool,
    handle: i32,
    drag_start: Point,
    start_center: Point,
    start_size: Size,
    start_angle: f32,
    pub ratio_width: f32,
    pub ratio_height: f32,
    pub delete_cropped_pixels: bool,
    pub show_thirds: bool,
}

impl Default for CropTool {
    fn default() -> Self {
        Self {
            center: Point::default(),
            size: Size::default(),
            angle: 0.0,
            active: false,
            handle: -1,
            drag_start: Point::default(),
            start_center: Point::default(),
            start_size: Size::default(),
            start_angle: 0.0,
            ratio_width: 0.0,
            ratio_height: 0.0,
            delete_cropped_pixels: true,
            show_thirds: true,
        }
    }
}

impl CropTool {
    /// Whether the box is shown (from the first activation or press on).
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// `IsModified`: the box differs from the whole canvas.
    fn is_modified(&self, host: &dyn EditorHost) -> bool {
        let Some(doc) = host.document() else { return false };
        let (w, h) = (doc.width() as f32, doc.height() as f32);
        self.angle != 0.0
            || (self.size.width - w).abs() >= 0.5
            || (self.size.height - h).abs() >= 0.5
            || (self.center.x - w / 2.0).abs() >= 0.5
            || (self.center.y - h / 2.0).abs() >= 0.5
    }

    fn reset(&mut self, host: &mut dyn EditorHost) {
        let Some(doc) = host.document() else { return };
        let (w, h) = (doc.width() as f32, doc.height() as f32);
        self.center = Point::new(w / 2.0, h / 2.0);
        self.size = Size::new(w, h);
        self.angle = 0.0;
        self.active = true;
        host.invalidate_overlay();
        host.refresh_options();
    }

    fn box_matrix(&self) -> Matrix {
        Matrix::rotation_degrees(self.angle).post_concat(&Matrix::translation(self.center.x, self.center.y))
    }

    fn corners(&self) -> [Point; 4] {
        let (w, h) = (self.size.width / 2.0, self.size.height / 2.0);
        let m = self.box_matrix();
        [Point::new(-w, -h), Point::new(w, -h), Point::new(w, h), Point::new(-w, h)].map(|p| m.map_point(p))
    }

    /// `HitHandle`: 0-3 corners, 4-7 edge midpoints, 8 inside, 9 the rotation band outside, 10 farther out.
    fn hit_handle(&self, host: &dyn EditorHost, input: &ToolInput) -> i32 {
        let Some(view) = host.view() else { return -1 };
        let c = self.corners();
        let tolerance = 9.0;
        for (i, &corner) in c.iter().enumerate() {
            if ScreenPoint::distance(view.doc_to_screen(corner), input.screen) < tolerance {
                return i as i32;
            }
        }
        for i in 0..4 {
            let mid = Point::new((c[i].x + c[(i + 1) % 4].x) / 2.0, (c[i].y + c[(i + 1) % 4].y) / 2.0);
            if ScreenPoint::distance(view.doc_to_screen(mid), input.screen) < tolerance {
                return 4 + i as i32;
            }
        }
        let local = invert(&self.box_matrix()).map_point(input.doc);
        if local.x.abs() <= self.size.width / 2.0 && local.y.abs() <= self.size.height / 2.0 {
            return 8;
        }
        let outside = (local.x.abs() - self.size.width / 2.0).max(local.y.abs() - self.size.height / 2.0) * view.zoom as f32;
        if outside < 40.0 { 9 } else { 10 }
    }
}

impl Tool for CropTool {
    fn id(&self) -> ToolId {
        ToolId::Crop
    }
    fn name(&self) -> &'static str {
        tr(s::CropTools_CropTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::CropTools_CropHint)
    }

    /// The box counts as pending only once it differs from the whole canvas.
    fn has_pending_operation(&self, host: &dyn EditorHost) -> bool {
        self.active && self.is_modified(host)
    }

    fn activate(&mut self, host: &mut dyn EditorHost) {
        if host.document().is_some() {
            self.reset(host);
        }
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        if !self.active {
            self.reset(host);
        }
        if input.click_count >= 2 && self.hit_handle(host, input) == 8 {
            self.commit(host);
            return;
        }
        self.handle = self.hit_handle(host, input);
        self.drag_start = input.doc;
        self.start_center = self.center;
        self.start_size = self.size;
        self.start_angle = self.angle;
        if self.handle == 10 {
            self.angle = 0.0;
            self.center = input.doc;
            self.size = Size::new(0.0, 0.0);
            self.start_center = input.doc;
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.handle < 0 {
            return;
        }
        let ratio = if self.ratio_width > 0.0 && self.ratio_height > 0.0 {
            self.ratio_width / self.ratio_height
        } else if input.shift() {
            if self.start_size.height > 0.0 { self.start_size.width / self.start_size.height } else { 1.0 }
        } else {
            0.0
        };
        match self.handle {
            10 => {
                let mut r = drag_rect(self.start_center, input.doc, false, input.alt());
                if ratio > 0.0 {
                    let h = r.height().max(r.width() / ratio);
                    let x = if input.doc.x >= self.start_center.x || input.alt() { r.left } else { r.right - h * ratio };
                    let y = if input.doc.y >= self.start_center.y || input.alt() { r.top } else { r.bottom - h };
                    r = Rect::from_xywh(x, y, h * ratio, h);
                }
                self.center = Point::new(r.mid_x(), r.mid_y());
                self.size = Size::new(r.width(), r.height());
            }
            8 => self.center = self.start_center + (input.doc - self.drag_start),
            9 => {
                let a0 = (self.drag_start.y - self.start_center.y).atan2(self.drag_start.x - self.start_center.x);
                let a1 = (input.doc.y - self.start_center.y).atan2(input.doc.x - self.start_center.x);
                self.angle = self.start_angle + (a1 - a0) * 180.0 / std::f32::consts::PI;
            }
            handle => {
                // Resize in the box's local frame, keeping the opposite side fixed.
                let start = Matrix::rotation_degrees(self.start_angle).post_concat(&Matrix::translation(self.start_center.x, self.start_center.y));
                let local = invert(&start).map_point(input.doc);
                let (mut left, mut right) = (-self.start_size.width / 2.0, self.start_size.width / 2.0);
                let (mut top, mut bottom) = (-self.start_size.height / 2.0, self.start_size.height / 2.0);
                let move_left = matches!(handle, 0 | 3 | 7);
                let move_right = matches!(handle, 1 | 2 | 5);
                let move_top = matches!(handle, 0 | 1 | 4);
                let move_bottom = matches!(handle, 2 | 3 | 6);
                if move_left {
                    left = local.x.min(right - 1.0);
                }
                if move_right {
                    right = local.x.max(left + 1.0);
                }
                if move_top {
                    top = local.y.min(bottom - 1.0);
                }
                if move_bottom {
                    bottom = local.y.max(top + 1.0);
                }
                if ratio > 0.0 {
                    let (mut w, mut h) = (right - left, bottom - top);
                    if handle == 4 || handle == 6 {
                        w = h * ratio;
                    } else {
                        h = w / ratio;
                    }
                    if move_left {
                        left = right - w;
                    } else {
                        right = left + w;
                    }
                    if move_top {
                        top = bottom - h;
                    } else {
                        bottom = top + h;
                    }
                }
                self.center = start.map_point(Point::new((left + right) / 2.0, (top + bottom) / 2.0));
                self.size = Size::new(right - left, bottom - top);
            }
        }
        let info = format_args(
            tr(s::CropTools_CropInfo),
            &[&super::dotnet_fixed(self.size.width, 0), &super::dotnet_fixed(self.size.height, 0), &super::dotnet_fixed(self.angle, 1)],
        );
        host.set_status(Some(info));
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.handle = -1;
        if self.size.width < 2.0 || self.size.height < 2.0 {
            self.reset(host);
        }
        host.refresh_options();
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        if !self.active || host.document().is_none() || !self.is_modified(host) {
            return;
        }
        // Zoomed out, the box can be dragged to a size no bitmap has: the document stays as it is, and so does the box.
        if !transforms::fits_bitmap(round_i(self.size.width).max(1), round_i(self.size.height).max(1)) {
            bitmap_too_large(host, tr(s::EditorCommands_Crop));
            return;
        }
        let (background, resample) = (host.background(), host.settings().default_resample);
        let doc = host.document_mut().unwrap();
        transforms::crop_rotated(doc, self.center, self.size, self.angle, self.delete_cropped_pixels, background, resample);
        push_history(host, tr(s::EditorCommands_Crop));
        fit_view(host);
        self.reset(host);
        host.invalidate_canvas(None);
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.reset(host);
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some(doc) = host.document() else { return };
        if !self.active {
            return;
        }
        let c = self.corners();
        // Dim the area outside the crop box.
        let (w, h) = (doc.width() as f32, doc.height() as f32);
        let canvas = [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)];
        let figures = vec![canvas.iter().map(|&p| overlay.to_screen(p)).collect(), c.iter().map(|&p| overlay.to_screen(p)).collect()];
        overlay.items.push(OverlayItem::Area { figures, color: Color::rgba(0, 0, 0, 140) });
        overlay.polygon(&c, true, OverlayPen::White);
        if self.show_thirds {
            let thin = OverlayPen::Solid { color: Color::rgba(255, 255, 255, 150), width: 0.75 };
            for i in 1..3 {
                let t = i as f32 / 3.0;
                overlay.line(lerp(c[0], c[1], t), lerp(c[3], c[2], t), thin);
                overlay.line(lerp(c[0], c[3], t), lerp(c[1], c[2], t), thin);
            }
        }
        for i in 0..4 {
            overlay.handle(c[i], false, 7.0);
            overlay.handle(lerp(c[i], c[(i + 1) % 4], 0.5), false, 7.0);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let presets = ratio_presets();
        let selected = presets.iter().position(|(_, v)| *v == (self.ratio_width, self.ratio_height)).unwrap_or(0);
        vec![
            ToolOption::Combo {
                id: "ratio",
                label: Some(tr(s::CropTools_RatioColon).into()),
                items: presets.into_iter().map(|(t, _)| t).collect(),
                selected,
                width: 140.0,
                tooltip: None,
            },
            ToolOption::number("ratiowidth", tr(s::CropTools_WColon).into(), 0.0, 100000.0, self.ratio_width as f64, "0.##", None).with_width(60.0),
            ToolOption::IconButton { id: "swap", icon: "photo-editor/swap-dimensions", tooltip: tr(s::CropTools_SwapTip).into(), active: false },
            ToolOption::number("ratioheight", tr(s::CropTools_HColon).into(), 0.0, 100000.0, self.ratio_height as f64, "0.##", None).with_width(60.0),
            ToolOption::button("clear", tr(s::EditorCommands_Clear)),
            ToolOption::Separator,
            ToolOption::check("thirds", s::CropTools_RuleOfThirds, self.show_thirds),
            ToolOption::check("delete", s::CropTools_DeleteCroppedPixels, self.delete_cropped_pixels),
            ToolOption::Separator,
            ToolOption::button("cancel", tr(s::DialogBuilder_Cancel)),
            ToolOption::button("commit", tr(s::Tools_Commit)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("ratio", OptionValue::Index(i)) => {
                let Some(&(_, (w, h))) = ratio_presets().get(i) else { return };
                if w < 0.0 {
                    if let Some(doc) = host.document() {
                        (self.ratio_width, self.ratio_height) = (doc.width() as f32, doc.height() as f32);
                    }
                } else {
                    (self.ratio_width, self.ratio_height) = (w, h);
                }
                host.refresh_options();
            }
            ("ratiowidth", OptionValue::Number(v)) => self.ratio_width = v as f32,
            ("ratioheight", OptionValue::Number(v)) => self.ratio_height = v as f32,
            ("swap", _) => {
                (self.ratio_width, self.ratio_height) = (self.ratio_height, self.ratio_width);
                host.refresh_options();
            }
            ("clear", _) => {
                (self.ratio_width, self.ratio_height) = (0.0, 0.0);
                host.refresh_options();
            }
            ("thirds", OptionValue::Bool(v)) => {
                self.show_thirds = v;
                host.invalidate_overlay();
            }
            ("delete", OptionValue::Bool(v)) => self.delete_cropped_pixels = v,
            ("cancel", _) => self.cancel(host),
            ("commit", _) => self.commit(host),
            _ => {}
        }
    }

}

/// The Perspective Crop tool (`PerspectiveCropTool`): a quad dragged out and shaped from its corners, warped to a
/// rectangle on Commit.
pub struct PerspectiveCropTool {
    quad: Option<[Point; 4]>,
    handle: i32,
    drag_start: Point,
    start_quad: [Point; 4],
    creating: bool,
    pub show_grid: bool,
}

impl Default for PerspectiveCropTool {
    fn default() -> Self {
        Self { quad: None, handle: -1, drag_start: Point::default(), start_quad: [Point::default(); 4], creating: false, show_grid: true }
    }
}

impl PerspectiveCropTool {
    pub fn quad(&self) -> Option<[Point; 4]> {
        self.quad
    }
}

impl Tool for PerspectiveCropTool {
    fn id(&self) -> ToolId {
        ToolId::PerspectiveCrop
    }
    fn name(&self) -> &'static str {
        tr(s::CropTools_PerspectiveCropTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::CropTools_PerspectiveCropHint)
    }
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        self.quad.is_some()
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let Some(zoom) = host.view().map(|v| v.zoom) else { return };
        self.drag_start = input.doc;
        if let Some(quad) = self.quad {
            for (i, &corner) in quad.iter().enumerate() {
                if (Point::distance(corner, input.doc) as f64 * zoom) < 9.0 {
                    self.handle = i as i32;
                    self.start_quad = quad;
                    return;
                }
            }
            if polygon_contains(&quad, input.doc) {
                if input.click_count >= 2 {
                    self.commit(host);
                    return;
                }
                self.handle = 8;
                self.start_quad = quad;
                return;
            }
        }
        self.creating = true;
        self.quad = Some([input.doc; 4]);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(quad) = &mut self.quad else { return };
        let delta = input.doc - self.drag_start;
        if self.creating {
            let r = drag_rect(self.drag_start, input.doc, input.shift(), false);
            *quad = [Point::new(r.left, r.top), Point::new(r.right, r.top), Point::new(r.right, r.bottom), Point::new(r.left, r.bottom)];
        } else if (0..4).contains(&self.handle) {
            let i = self.handle as usize;
            quad[i] = self.start_quad[i] + delta;
        } else if self.handle == 8 {
            for (p, start) in quad.iter_mut().zip(self.start_quad) {
                *p = start + delta;
            }
        } else {
            return;
        }
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.handle = -1;
        if self.creating && self.quad.is_some_and(|q| Point::distance(q[0], q[2]) < 3.0) {
            self.quad = None;
        }
        self.creating = false;
        host.invalidate_overlay();
    }

    fn commit(&mut self, host: &mut dyn EditorHost) {
        let Some(q) = self.quad else { return };
        if host.document().is_none() {
            return;
        }
        let width = ((Point::distance(q[0], q[1]) + Point::distance(q[3], q[2])) / 2.0).round_ties_even() as i32;
        let height = ((Point::distance(q[0], q[3]) + Point::distance(q[1], q[2])) / 2.0).round_ties_even() as i32;
        if width < 1 || height < 1 {
            return;
        }
        if !transforms::fits_bitmap(width, height) {
            bitmap_too_large(host, tr(s::CropTools_PerspectiveCrop));
            return;
        }
        let resample = host.settings().default_resample;
        transforms::perspective_crop(host.document_mut().unwrap(), &q, width, height, resample);
        self.quad = None;
        push_history(host, tr(s::CropTools_PerspectiveCrop));
        fit_view(host);
        host.invalidate_canvas(None);
    }

    fn cancel(&mut self, host: &mut dyn EditorHost) {
        self.quad = None;
        host.invalidate_overlay();
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some(quad) = self.quad else { return };
        overlay.polygon(&quad, true, OverlayPen::White);
        if self.show_grid {
            let thin = OverlayPen::Solid { color: Color::rgba(255, 255, 255, 140), width: 0.75 };
            let m = transforms::rect_to_quad(Rect::from_xywh(0.0, 0.0, 1.0, 1.0), &quad);
            for i in 1..8 {
                let t = i as f32 / 8.0;
                overlay.line(m.map_point(Point::new(t, 0.0)), m.map_point(Point::new(t, 1.0)), thin);
                overlay.line(m.map_point(Point::new(0.0, t)), m.map_point(Point::new(1.0, t)), thin);
            }
        }
        for p in quad {
            overlay.handle(p, false, 7.0);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::check("grid", s::CropTools_ShowGrid, self.show_grid),
            ToolOption::button("cancel", tr(s::DialogBuilder_Cancel)),
            ToolOption::button("commit", tr(s::Tools_Commit)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("grid", OptionValue::Bool(v)) => {
                self.show_grid = v;
                host.invalidate_overlay();
            }
            ("cancel", _) => self.cancel(host),
            ("commit", _) => self.commit(host),
            _ => {}
        }
    }

}
