//! The Ruler tool (`Tools/RulerTool.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{EditorCommand, EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, constrain_45, dotnet_fixed};
use crate::geometry::Point;
use crate::layer::LayerContent;

/// The Ruler (`RulerTool`): measures distance and angle, and can straighten the active layer along the line.
#[derive(Default)]
pub struct RulerTool {
    a: Option<Point>,
    b: Option<Point>,
    dragging: i32,
    pub use_measurement_scale: bool,
}

impl RulerTool {
    /// The measured line's end points.
    pub fn line(&self) -> Option<(Point, Point)> {
        Some((self.a?, self.b?))
    }

    /// The angle in degrees, counter-clockwise from the x axis (`Angle`).
    pub fn angle(&self) -> f32 {
        self.line().map_or(0.0, |(a, b)| -(b.y - a.y).atan2(b.x - a.x) * 180.0 / std::f32::consts::PI)
    }

    /// The length in document pixels (`Length`).
    pub fn length(&self) -> f32 {
        self.line().map_or(0.0, |(a, b)| Point::distance(a, b))
    }

    /// `Straighten`: rotates by the smallest amount that levels the line horizontally or vertically.
    fn straighten(&mut self, host: &mut dyn EditorHost) {
        let Some(doc) = host.document() else { return };
        if self.length() < 1.0 {
            return;
        }
        let mut correction = self.angle();
        while correction > 45.0 {
            correction -= 90.0;
        }
        while correction < -45.0 {
            correction += 90.0;
        }
        let canvas = doc.active().is_some_and(|l| matches!(l.content, LayerContent::Raster(_)) && l.is_background);
        host.run_command(EditorCommand::RotateCanvasOrLayer { degrees: correction, canvas });
        self.a = None;
        self.b = None;
        host.refresh_options();
    }
}

impl Tool for RulerTool {
    fn id(&self) -> ToolId {
        ToolId::Ruler
    }
    fn name(&self) -> &'static str {
        tr(s::RulerTool_Name)
    }
    fn hint(&self) -> &'static str {
        tr(s::RulerTool_Hint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let Some(view) = host.view() else { return };
        let tolerance = 8.0 / view.zoom as f32;
        if self.a.is_some_and(|a| Point::distance(a, input.doc) < tolerance) {
            self.dragging = 1;
        } else if self.b.is_some_and(|b| Point::distance(b, input.doc) < tolerance) {
            self.dragging = 2;
        } else {
            self.a = Some(input.doc);
            self.b = Some(input.doc);
            self.dragging = 2;
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.dragging == 0 {
            return;
        }
        let Some((a, b)) = self.line() else { return };
        let other = if self.dragging == 1 { b } else { a };
        let p = if input.shift() { constrain_45(other, input.doc) } else { input.doc };
        if self.dragging == 1 {
            self.a = Some(p);
        } else {
            self.b = Some(p);
        }
        host.refresh_options();
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {
        self.dragging = 0;
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some((a, b)) = self.line() else { return };
        overlay.line(a, b, OverlayPen::White);
        overlay.handle(a, false, 6.0);
        overlay.handle(b, false, 6.0);
        overlay.text(b, format!("{} px  {}°", dotnet_fixed(self.length(), 1), dotnet_fixed(self.angle(), 1)), None);
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let (a, b) = (self.a.unwrap_or_default(), self.b.unwrap_or_default());
        let f = |v: f32| dotnet_fixed(v, 1);
        vec![
            ToolOption::Label {
                text: format!(
                    "X: {}   Y: {}   W: {}   H: {}   A: {}°   L1: {}",
                    f(a.x),
                    f(a.y),
                    f(b.x - a.x),
                    f(b.y - a.y),
                    f(self.angle()),
                    f(self.length())
                ),
                tooltip: None,
            },
            ToolOption::Separator,
            ToolOption::check("scale", s::RulerTool_UseMeasurementScale, self.use_measurement_scale),
            ToolOption::Button { id: "straighten", text: tr(s::EditorCommands_StraightenLayer).into(), tooltip: Some(tr(s::RulerTool_StraightenTip).into()) },
            ToolOption::button("clear", tr(s::EditorCommands_Clear)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("scale", OptionValue::Bool(v)) => self.use_measurement_scale = v,
            ("straighten", _) => self.straighten(host),
            ("clear", _) => {
                self.a = None;
                self.b = None;
                host.refresh_options();
                host.invalidate_overlay();
            }
            _ => {}
        }
    }

}
