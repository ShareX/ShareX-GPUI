//! The Gradient, Paint Bucket and Magic Eraser tools (`Tools/FillTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{
    EditorCommand, EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, constrain_45, dotnet_fixed, format_args,
    push_history, require_editable_layer,
};
use crate::blend::LayerBlendMode;
use crate::color;
use crate::geometry::Point;
use crate::imaging::{color_math, flood_fill};
use crate::layer_ops;
use crate::resources::{GradientDefinition, GradientType};

const GRADIENT_TYPES: [GradientType; 5] = [GradientType::Linear, GradientType::Radial, GradientType::Angle, GradientType::Reflected, GradientType::Diamond];

/// Each type's button: its option id and icon.
fn gradient_button(t: GradientType) -> (&'static str, &'static str) {
    match t {
        GradientType::Linear => ("linear", "photo-editor/gradient-linear"),
        GradientType::Radial => ("radial", "photo-editor/gradient-radial"),
        GradientType::Angle => ("angle", "photo-editor/gradient-angle"),
        GradientType::Reflected => ("reflected", "photo-editor/gradient-reflected"),
        GradientType::Diamond => ("diamond", "photo-editor/gradient-diamond"),
    }
}

fn gradient_type_name(t: GradientType) -> &'static str {
    tr(match t {
        GradientType::Linear => s::Enum_GradientType_Linear,
        GradientType::Radial => s::Enum_GradientType_Radial,
        GradientType::Angle => s::Enum_GradientType_Angle,
        GradientType::Reflected => s::Enum_GradientType_Reflected,
        GradientType::Diamond => s::Enum_GradientType_Diamond,
    })
}

use super::brush::{blend_mode_option, set_blend_mode};

/// `OptionsBuilder.Percent`: the value times 100 in single precision, 0 to 100 %.
fn percent(id: &'static str, label: sharex_l10n::Key, value: f32) -> ToolOption {
    super::brush::percent(id, label, value, None)
}

/// The Gradient tool (`GradientTool`): drag to fill the layer, the layer mask or the quick mask with a gradient.
pub struct GradientTool {
    start: Point,
    end: Point,
    dragging: bool,
    pub gradient_type: GradientType,
    pub blend_mode: LayerBlendMode,
    pub opacity: f32,
    pub reverse: bool,
    pub dither: bool,
    pub transparency: bool,
}

impl Default for GradientTool {
    fn default() -> Self {
        Self {
            start: Point::default(),
            end: Point::default(),
            dragging: false,
            gradient_type: GradientType::Linear,
            blend_mode: LayerBlendMode::Normal,
            opacity: 1.0,
            reverse: false,
            dither: true,
            transparency: true,
        }
    }
}

impl GradientTool {
    fn apply(&self, host: &mut dyn EditorHost, gradient: &GradientDefinition) {
        let Some(doc) = host.document_mut() else { return };
        let (w, h) = (doc.width(), doc.height());
        let active_mask = doc.active_layer.and_then(|id| doc.find_layer(id)).is_some_and(|l| l.mask.is_some());
        if doc.quick_mask || (doc.editing_mask && active_mask) {
            // Gradients on masks write grey levels.
            let rendered = layer_ops::render_gradient(gradient, self.start, self.end, w, h, self.dither);
            let quick = doc.quick_mask;
            let selection = if quick { None } else { doc.selection().cloned() };
            let mut quick_target = quick.then(|| doc.selection().cloned().unwrap_or_else(|| crate::surface::Mask::new(w, h, 255)));
            let target = match &mut quick_target {
                Some(m) => m.make_mut(),
                None => {
                    let id = doc.active_layer.unwrap();
                    doc.find_layer_mut(id).unwrap().writable_mask(w, h)
                }
            };
            let tw = target.width();
            let data = target.data_mut();
            for y in 0..h {
                for x in 0..w {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    let (r, g, b, a) = color_math::unpack(color::load(&rendered.data()[i..i + 4]));
                    let v = color_math::luminance(r, g, b) * a * 255.0;
                    let weight = self.opacity * selection.as_ref().map_or(1.0, |m| m.get(x, y) as f32 / 255.0);
                    let m = &mut data[(y * tw + x) as usize];
                    *m = (*m as f32 * (1.0 - weight) + v * weight) as u8;
                }
            }
            if let Some(m) = quick_target {
                doc.set_selection_live(Some(m));
            }
            push_history(host, tr(s::Enum_FillKind_Gradient));
            host.invalidate_canvas(None);
            return;
        }
        let Some(layer) = require_editable_layer(host, self.name()) else { return };
        let doc = host.document_mut().unwrap();
        let rendered = layer_ops::render_gradient(gradient, self.start, self.end, w, h, self.dither);
        let pixel = |x: i32, y: i32| {
            let i = (y as usize * w as usize + x as usize) * 4;
            color::load(&rendered.data()[i..i + 4])
        };
        let changed = layer_ops::composite_masked(doc, layer, pixel, None, self.opacity, self.blend_mode, None);
        push_history(host, tr(s::Enum_FillKind_Gradient));
        host.invalidate_canvas(Some(changed));
    }
}

impl Tool for GradientTool {
    fn id(&self) -> ToolId {
        ToolId::Gradient
    }
    fn name(&self) -> &'static str {
        tr(s::FillTools_GradientTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::FillTools_GradientHint)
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
        self.end = if input.shift() { constrain_45(self.start, input.doc) } else { input.doc };
        let (dx, dy) = (self.end.x - self.start.x, self.end.y - self.start.y);
        let angle = -dy.atan2(dx) * 180.0 / std::f32::consts::PI;
        let length = (dx * dx + dy * dy).sqrt();
        host.set_status(Some(format_args(tr(s::FillTools_GradientInfo), &[&dotnet_fixed(angle, 1), &dotnet_fixed(length, 1)])));
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        host.invalidate_overlay();
        if Point::distance(self.start, self.end) < 1.0 {
            return;
        }
        let mut gradient = host.gradient();
        gradient.gradient_type = self.gradient_type;
        gradient.reverse = self.reverse;
        if !self.transparency {
            for stop in &mut gradient.stops {
                stop.color = stop.color.with_alpha(255);
            }
        }
        self.apply(host, &gradient);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging {
            return;
        }
        overlay.line(self.start, self.end, OverlayPen::Light);
        overlay.handle(self.start, false, 6.0);
        overlay.handle(self.end, true, 6.0);
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let presets = GradientDefinition::presets(host.foreground(), host.background());
        let current = host.gradient().name;
        let mut options = vec![
            ToolOption::Combo {
                id: "gradient",
                label: Some(tr(s::FillTools_GradientColon).into()),
                items: presets.iter().map(|g| g.display_name().to_string()).collect(),
                selected: presets.iter().position(|g| g.name == current).unwrap_or(0),
                width: 170.0,
                tooltip: None,
            },
            ToolOption::button("edit", tr(s::FillTools_EditEllipsis)),
            ToolOption::Separator,
        ];
        for t in GRADIENT_TYPES {
            let (id, icon) = gradient_button(t);
            options.push(ToolOption::IconButton {
                id,
                icon,
                tooltip: format_args(tr(s::FillTools_GradientTypeTip), &[gradient_type_name(t)]),
                active: self.gradient_type == t,
            });
        }
        options.extend([
            ToolOption::Separator,
            blend_mode_option(self.blend_mode),
            percent("opacity", s::EditorCommands_OpacityColon, self.opacity),
            ToolOption::check("reverse", s::AdjustmentEditor_Reverse, self.reverse),
            ToolOption::check("dither", s::FillTools_Dither, self.dither),
            ToolOption::check("transparency", s::FillTools_Transparency, self.transparency),
        ]);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("gradient", OptionValue::Index(i)) => {
                if let Some(preset) = GradientDefinition::presets(host.foreground(), host.background()).into_iter().nth(i) {
                    host.set_gradient(preset);
                }
            }
            ("edit", _) => host.run_command(EditorCommand::EditGradient),
            (id, _) if GRADIENT_TYPES.iter().any(|&t| gradient_button(t).0 == id) => {
                self.gradient_type = *GRADIENT_TYPES.iter().find(|&&t| gradient_button(t).0 == id).unwrap();
                host.refresh_options();
            }
            ("blend", OptionValue::Index(i)) => set_blend_mode(&mut self.blend_mode, i),
            ("opacity", OptionValue::Number(v)) => self.opacity = (v / 100.0) as f32,
            ("reverse", OptionValue::Bool(v)) => self.reverse = v,
            ("dither", OptionValue::Bool(v)) => self.dither = v,
            ("transparency", OptionValue::Bool(v)) => self.transparency = v,
            _ => {}
        }
    }

}

/// The Paint Bucket (`PaintBucketTool`): fills the similar colours around a click with the foreground or a pattern.
pub struct PaintBucketTool {
    pub use_pattern: bool,
    pub blend_mode: LayerBlendMode,
    pub opacity: f32,
    pub tolerance: i32,
    pub anti_alias: bool,
    pub contiguous: bool,
    pub all_layers: bool,
}

impl Default for PaintBucketTool {
    fn default() -> Self {
        Self { use_pattern: false, blend_mode: LayerBlendMode::Normal, opacity: 1.0, tolerance: 32, anti_alias: true, contiguous: true, all_layers: false }
    }
}

impl Tool for PaintBucketTool {
    fn id(&self) -> ToolId {
        ToolId::PaintBucket
    }
    fn name(&self) -> &'static str {
        tr(s::FillTools_PaintBucketTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::FillTools_PaintBucketHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Bucket
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let Some(layer) = require_editable_layer(host, self.name()) else { return };
        let doc = host.document().unwrap();
        let p = input.doc_pixel();
        if p.x < 0 || p.y < 0 || p.x >= doc.width() || p.y >= doc.height() {
            return;
        }
        let sample = host.sample_image(self.all_layers);
        let mask = flood_fill::select(&sample, p.x, p.y, self.tolerance, self.contiguous, self.anti_alias);
        let pattern = if self.use_pattern {
            // C#'s window always has its default patterns; with none there is nothing to fill with.
            let Some(p) = host.pattern().or_else(|| host.patterns().first().cloned()) else { return };
            Some(p)
        } else {
            None
        };
        let fill = color_math::from_color(host.foreground());
        let doc = host.document_mut().unwrap();
        let changed = match &pattern {
            Some(pattern) => layer_ops::composite_masked(doc, layer, |x, y| pattern.sample(x, y), Some(&mask), self.opacity, self.blend_mode, None),
            None => layer_ops::composite_solid_masked(doc, layer, fill, Some(&mask), self.opacity, self.blend_mode, None),
        };
        push_history(host, tr(s::FillTools_PaintBucket));
        host.invalidate_canvas(Some(changed));
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![ToolOption::Combo {
            id: "fill",
            label: Some(tr(s::PropertiesPanel_FillColon).into()),
            items: vec![tr(s::CanvasSizeDialog_Foreground).into(), tr(s::EditorCommands_Pattern).into()],
            selected: self.use_pattern as usize,
            width: 110.0,
            tooltip: None,
        }];
        if self.use_pattern {
            let patterns = host.patterns();
            let current = host.pattern();
            // `Equals`: the same pattern object.
            let selected = current.and_then(|c| patterns.iter().position(|p| p.name == c.name && std::sync::Arc::ptr_eq(&p.tile, &c.tile))).unwrap_or(0);
            options.push(ToolOption::Combo { id: "pattern", label: None, items: patterns.iter().map(|p| p.name.clone()).collect(), selected, width: 120.0, tooltip: None });
        }
        options.extend([
            blend_mode_option(self.blend_mode),
            percent("opacity", s::EditorCommands_OpacityColon, self.opacity),
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 0.0, 255.0, self.tolerance as f64, "0", None),
            ToolOption::check("antialias", s::Tools_AntiAlias, self.anti_alias),
            ToolOption::check("contiguous", s::Tools_Contiguous, self.contiguous),
            ToolOption::check("alllayers", s::EditorCommands_AllLayers, self.all_layers),
        ]);
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("fill", OptionValue::Index(i)) if i < 2 => {
                self.use_pattern = i == 1;
                host.refresh_options();
            }
            ("pattern", OptionValue::Index(i)) => {
                if let Some(p) = host.patterns().get(i).cloned() {
                    host.set_pattern(Some(p));
                }
            }
            ("blend", OptionValue::Index(i)) => set_blend_mode(&mut self.blend_mode, i),
            ("opacity", OptionValue::Number(v)) => self.opacity = (v / 100.0) as f32,
            ("tolerance", OptionValue::Number(v)) => self.tolerance = v as i32,
            ("antialias", OptionValue::Bool(v)) => self.anti_alias = v,
            ("contiguous", OptionValue::Bool(v)) => self.contiguous = v,
            ("alllayers", OptionValue::Bool(v)) => self.all_layers = v,
            _ => {}
        }
    }

}

/// The Magic Eraser (`MagicEraserTool`): erases the similar colours around a click.
pub struct MagicEraserTool {
    pub tolerance: i32,
    pub anti_alias: bool,
    pub contiguous: bool,
    pub all_layers: bool,
    pub opacity: f32,
}

impl Default for MagicEraserTool {
    fn default() -> Self {
        Self { tolerance: 32, anti_alias: true, contiguous: true, all_layers: false, opacity: 1.0 }
    }
}

impl Tool for MagicEraserTool {
    fn id(&self) -> ToolId {
        ToolId::MagicEraser
    }
    fn name(&self) -> &'static str {
        tr(s::FillTools_MagicEraserTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::FillTools_MagicEraserHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let Some(layer) = require_editable_layer(host, self.name()) else { return };
        let doc = host.document_mut().unwrap();
        let p = input.doc_pixel();
        if p.x < 0 || p.y < 0 || p.x >= doc.width() || p.y >= doc.height() {
            return;
        }
        layer_ops::unlock_background(doc.find_layer_mut(layer).unwrap());
        let sample = host.sample_image(self.all_layers);
        let mask = flood_fill::select(&sample, p.x, p.y, self.tolerance, self.contiguous, self.anti_alias);
        let doc = host.document_mut().unwrap();
        let changed = layer_ops::erase_masked(doc, layer, Some(&mask), self.opacity);
        push_history(host, tr(s::FillTools_MagicEraser));
        host.invalidate_canvas(Some(changed));
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 0.0, 255.0, self.tolerance as f64, "0", None),
            ToolOption::check("antialias", s::Tools_AntiAlias, self.anti_alias),
            ToolOption::check("contiguous", s::Tools_Contiguous, self.contiguous),
            ToolOption::check("alllayers", s::Tools_SampleAllLayers, self.all_layers),
            percent("opacity", s::EditorCommands_OpacityColon, self.opacity),
        ]
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("tolerance", OptionValue::Number(v)) => self.tolerance = v as i32,
            ("antialias", OptionValue::Bool(v)) => self.anti_alias = v,
            ("contiguous", OptionValue::Bool(v)) => self.contiguous = v,
            ("alllayers", OptionValue::Bool(v)) => self.all_layers = v,
            ("opacity", OptionValue::Number(v)) => self.opacity = (v / 100.0) as f32,
            _ => {}
        }
    }

}
