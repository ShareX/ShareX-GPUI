//! The Hand, Rotate View and Zoom tools (`Tools/NavigationTools.cs`).

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::view::ScreenPoint;
use super::{EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, drag_rect};

/// The buttons the Hand and Zoom tools share: 100%, Fit Screen, Fill Screen.
fn view_buttons() -> Vec<ToolOption> {
    vec![
        ToolOption::button("actual", "100%"),
        ToolOption::button("fit", tr(s::NavigationTools_FitScreen)),
        ToolOption::button("fill", tr(s::EditorCommands_FillScreen)),
    ]
}

fn view_button(host: &mut dyn EditorHost, id: &str) {
    if let Some(view) = host.view_mut() {
        match id {
            "actual" => view.actual_pixels(),
            "fit" => view.fit_on_screen(),
            "fill" => view.fill_screen(),
            _ => return,
        }
    }
    if matches!(id, "actual" | "fit" | "fill") {
        host.invalidate_overlay();
    }
}

/// The Hand tool (`HandTool`): drags the view; a double click fits it on screen.
#[derive(Default)]
pub struct HandTool {
    last: Option<ScreenPoint>,
}

impl Tool for HandTool {
    fn id(&self) -> ToolId {
        ToolId::Hand
    }
    fn name(&self) -> &'static str {
        tr(s::NavigationTools_HandTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::NavigationTools_HandHint)
    }
    fn cursor(&self) -> ToolCursor {
        if self.last.is_some() { ToolCursor::Grab } else { ToolCursor::Hand }
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if input.click_count >= 2 {
            if let Some(view) = host.view_mut() {
                view.fit_on_screen();
            }
            host.invalidate_overlay();
            return;
        }
        self.last = Some(input.screen);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(last) = self.last else { return };
        let Some(view) = host.view_mut() else { return };
        view.pan += input.screen - last;
        self.last = Some(input.screen);
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {
        self.last = None;
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        view_buttons()
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, _value: OptionValue) {
        view_button(host, id);
    }
}

/// The Rotate View tool (`RotateViewTool`): turns the view around its centre, in 15 degree steps with Shift.
#[derive(Default)]
pub struct RotateViewTool {
    start_angle: f64,
    start_rotation: f64,
    dragging: bool,
}

impl RotateViewTool {
    fn angle_of(host: &dyn EditorHost, p: ScreenPoint) -> f64 {
        let view = host.view().unwrap();
        let center = ScreenPoint::new(view.viewport_width / 2.0, view.viewport_height / 2.0) + view.pan;
        (p.y - center.y).atan2(p.x - center.x) * 180.0 / std::f64::consts::PI
    }

    fn reset(host: &mut dyn EditorHost) {
        let Some(view) = host.view_mut() else { return };
        view.rotation = 0.0;
        host.invalidate_overlay();
        host.refresh_options();
    }
}

impl Tool for RotateViewTool {
    fn id(&self) -> ToolId {
        ToolId::RotateView
    }
    fn name(&self) -> &'static str {
        tr(s::NavigationTools_RotateViewTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::NavigationTools_RotateViewHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Rotate
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(view) = host.view() else { return };
        self.start_rotation = view.rotation;
        self.dragging = true;
        self.start_angle = Self::angle_of(host, input.screen);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging || host.view().is_none() {
            return;
        }
        let mut rotation = self.start_rotation + Self::angle_of(host, input.screen) - self.start_angle;
        if input.shift() {
            // `Math.Round`: half to even.
            rotation = (rotation / 15.0).round_ties_even() * 15.0;
        }
        host.view_mut().unwrap().rotation = ((rotation % 360.0) + 360.0) % 360.0;
        host.invalidate_overlay();
        host.refresh_options();
    }

    fn pointer_up(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {
        self.dragging = false;
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        if key == Key::Escape && host.view().is_some() {
            Self::reset(host);
            return true;
        }
        base_key_down(self, host, key)
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let rotation = host.view().map_or(0.0, |v| v.rotation);
        vec![
            ToolOption::number("rotation", tr(s::NavigationTools_RotationAngleColon).into(), -360.0, 360.0, rotation, "0", Some("°".into())),
            ToolOption::button("reset", tr(s::NavigationTools_ResetView)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("rotation", OptionValue::Number(v)) => {
                let Some(view) = host.view_mut() else { return };
                view.rotation = v;
                host.invalidate_overlay();
            }
            ("reset", _) => Self::reset(host),
            _ => {}
        }
    }
}

/// The Zoom tool (`ZoomTool`): a click steps in (out with Alt); a drag zooms smoothly (scrubby zoom) or to the
/// dragged rectangle.
pub struct ZoomTool {
    start: ScreenPoint,
    current: ScreenPoint,
    dragging: bool,
    zoom_out: bool,
    start_zoom: f64,
    start_pan: ScreenPoint,
    pub scrubby_zoom: bool,
    /// Zoom out unless Alt is held (C# keeps it, though no option sets it).
    pub zoom_out_default: bool,
}

impl Default for ZoomTool {
    fn default() -> Self {
        Self {
            start: ScreenPoint::default(),
            current: ScreenPoint::default(),
            dragging: false,
            zoom_out: false,
            start_zoom: 0.0,
            start_pan: ScreenPoint::default(),
            scrubby_zoom: true,
            zoom_out_default: false,
        }
    }
}

impl ZoomTool {
    fn center(host: &dyn EditorHost) -> ScreenPoint {
        host.view().map_or(ScreenPoint::default(), |v| ScreenPoint::new(v.viewport_width / 2.0, v.viewport_height / 2.0))
    }
}

impl Tool for ZoomTool {
    fn id(&self) -> ToolId {
        ToolId::Zoom
    }
    fn name(&self) -> &'static str {
        tr(s::NavigationTools_ZoomTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::NavigationTools_ZoomHint)
    }
    fn cursor(&self) -> ToolCursor {
        if self.zoom_out { ToolCursor::ZoomOut } else { ToolCursor::ZoomIn }
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(view) = host.view() else { return };
        self.zoom_out = input.alt() != self.zoom_out_default;
        self.start = input.screen;
        self.current = input.screen;
        self.start_zoom = view.zoom;
        self.start_pan = view.pan;
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.zoom_out = input.alt() != self.zoom_out_default;
        if !self.dragging || host.view().is_none() {
            return;
        }
        self.current = input.screen;
        if self.scrubby_zoom {
            let dx = self.current.x - self.start.x;
            // Always zoom from the state at the press, so the point under the pointer stays put.
            let view = host.view_mut().unwrap();
            view.zoom = self.start_zoom;
            view.pan = self.start_pan;
            view.zoom_at(self.start_zoom * 1.01f64.powf(dx), self.start);
            host.refresh_panels();
        }
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging || host.view().is_none() {
            return;
        }
        self.dragging = false;
        let delta = self.current - self.start;
        let view = host.view_mut().unwrap();
        if delta.x.abs() < 3.0 && delta.y.abs() < 3.0 {
            view.zoom = self.start_zoom;
            view.pan = self.start_pan;
            view.zoom_step(!self.zoom_out, input.screen);
        } else if !self.scrubby_zoom {
            // Zoom to the dragged rectangle.
            let (a, b) = (view.screen_to_doc(self.start), view.screen_to_doc(self.current));
            let rect = drag_rect(a, b, false, false);
            let zoom = (view.viewport_width / 1f64.max(rect.width() as f64)).min(view.viewport_height / 1f64.max(rect.height() as f64));
            view.zoom = zoom.clamp(0.01, 64.0);
            let center = view.doc_to_screen(crate::geometry::Point::new(rect.mid_x(), rect.mid_y()));
            view.pan += ScreenPoint::new(view.viewport_width / 2.0, view.viewport_height / 2.0) - center;
        }
        host.invalidate_overlay();
        host.refresh_panels();
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging || self.scrubby_zoom {
            return;
        }
        let Some(view) = host.view() else { return };
        overlay.rect(drag_rect(view.screen_to_doc(self.start), view.screen_to_doc(self.current), false, false), OverlayPen::Light);
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![
            ToolOption::IconButton { id: "in", icon: "photo-editor/zoom-in", tooltip: tr(s::NavigationTools_ZoomInTip).into(), active: false },
            ToolOption::IconButton { id: "out", icon: "photo-editor/zoom-out", tooltip: tr(s::NavigationTools_ZoomOutTip).into(), active: false },
            ToolOption::check("scrubby", s::NavigationTools_ScrubbyZoom, self.scrubby_zoom),
        ];
        options.extend(view_buttons());
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("in" | "out", _) => {
                let center = Self::center(host);
                if let Some(view) = host.view_mut() {
                    view.zoom_step(id == "in", center);
                }
                host.invalidate_overlay();
            }
            ("scrubby", OptionValue::Bool(v)) => self.scrubby_zoom = v,
            (other, _) => view_button(host, other),
        }
    }
}
