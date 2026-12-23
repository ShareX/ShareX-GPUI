//! The Magic Wand, Object Selection, Quick Selection and Selection Brush tools (`Tools/AutoSelectionTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;
use tiny_skia::Pixmap;

use super::selection::{SelectionBase, poly, run_select_buttons, select_and_mask_button, select_subject_button};
use super::{BusyJob, BusyResult, EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, drag_rect, format1, push_history};
use crate::color::Color;
use crate::geometry::Point;
use crate::imaging::brush_engine::{BrushStroke, StrokeMode, StrokeTarget};
use crate::imaging::retouch::{self, LiveWire};
use crate::imaging::{SelectionMode, color_math, flood_fill, image_ops, mask_ops};
use crate::resources::BrushPreset;
use crate::surface::Mask;
use crate::vector::FillType;

/// The Magic Wand sizes (`Tools_PointSample`, then the averages).
const WAND_SIZES: [i32; 5] = [1, 3, 5, 11, 31];

/// The Magic Wand (`MagicWandTool`): selects the colours like the one clicked.
pub struct MagicWandTool {
    pub base: SelectionBase,
    pub tolerance: i32,
    pub contiguous: bool,
    pub sample_all_layers: bool,
    pub sample_size: i32,
}

impl Default for MagicWandTool {
    fn default() -> Self {
        Self { base: SelectionBase::default(), tolerance: 32, contiguous: true, sample_all_layers: false, sample_size: 1 }
    }
}

impl Tool for MagicWandTool {
    fn id(&self) -> ToolId {
        ToolId::MagicWand
    }
    fn name(&self) -> &'static str {
        tr(s::AutoSelectionTools_MagicWandTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AutoSelectionTools_MagicWandHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        let p = input.doc_pixel();
        if p.x < 0 || p.y < 0 || p.x >= doc.width() || p.y >= doc.height() {
            return;
        }
        let mode = self.base.resolve_mode(input);
        let sample = host.sample_image(self.sample_all_layers);
        let seed = color_math::from_color(image_ops::sample_average(&sample, p.x, p.y, self.sample_size));
        let mask = flood_fill::select_color(&sample, seed, self.tolerance, self.contiguous.then_some((p.x, p.y)), self.base.anti_alias);
        self.base.apply_selection(host, mask, mode, tr(s::AutoSelectionTools_MagicWand));
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::SelectionMode { id: "mode", value: self.base.mode },
            ToolOption::Separator,
            ToolOption::Combo {
                id: "size",
                label: Some(tr(s::Tools_SampleSizeColon).into()),
                items: WAND_SIZES.iter().map(|&n| if n == 1 { tr(s::Tools_PointSample).to_string() } else { format1(tr(s::Tools_SampleAverage), n) }).collect(),
                selected: WAND_SIZES.iter().position(|&n| n == self.sample_size).unwrap_or(0),
                width: 130.0,
                tooltip: None,
            },
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 0.0, 255.0, self.tolerance as f64, "0", None),
            ToolOption::check("antialias", s::Tools_AntiAlias, self.base.anti_alias),
            ToolOption::check("contiguous", s::Tools_Contiguous, self.contiguous),
            ToolOption::check("alllayers", s::Tools_SampleAllLayers, self.sample_all_layers),
            ToolOption::Separator,
            select_subject_button(),
            select_and_mask_button(None),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if self.base.set_common_option(id, &value) || run_select_buttons(host, id) {
            return;
        }
        match (id, value) {
            ("size", OptionValue::Index(i)) if i < WAND_SIZES.len() => self.sample_size = WAND_SIZES[i],
            ("tolerance", OptionValue::Number(v)) => self.tolerance = v as i32,
            ("contiguous", OptionValue::Bool(v)) => self.contiguous = v,
            ("alllayers", OptionValue::Bool(v)) => self.sample_all_layers = v,
            _ => {}
        }
    }

}

/// An Object Selection waiting for its busy job.
struct PendingObject {
    mode: SelectionMode,
    limit: Option<tiny_skia::Path>,
}

/// Object Selection (`ObjectSelectionTool`): drag a rectangle, or a lasso, around an object.
pub struct ObjectSelectionTool {
    pub base: SelectionBase,
    lasso: Vec<Point>,
    start: Point,
    current: Point,
    dragging: bool,
    mode: SelectionMode,
    pending: Option<PendingObject>,
    pub lasso_mode: bool,
    pub sample_all_layers: bool,
}

impl Default for ObjectSelectionTool {
    fn default() -> Self {
        Self {
            base: SelectionBase::default(),
            lasso: Vec::new(),
            start: Point::default(),
            current: Point::default(),
            dragging: false,
            mode: SelectionMode::Replace,
            pending: None,
            lasso_mode: false,
            sample_all_layers: true,
        }
    }
}

impl Tool for ObjectSelectionTool {
    fn id(&self) -> ToolId {
        ToolId::ObjectSelection
    }
    fn name(&self) -> &'static str {
        tr(s::AutoSelectionTools_ObjectSelectionTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AutoSelectionTools_ObjectSelectionHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.mode = self.base.resolve_mode(input);
        self.start = input.doc;
        self.current = input.doc;
        self.lasso.clear();
        self.lasso.push(input.doc);
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging {
            return;
        }
        self.current = input.doc;
        if self.lasso_mode {
            self.lasso.push(input.doc);
        }
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        host.invalidate_overlay();
        let (rect, limit) = if self.lasso_mode && self.lasso.len() > 2 {
            let limit = poly(&self.lasso);
            // `SKRectI.Round(limit.Bounds)`.
            let rect = limit.as_ref().map_or(crate::geometry::RectI::EMPTY, |p| {
                let b = p.bounds();
                crate::geometry::Rect::new(b.left(), b.top(), b.right(), b.bottom()).round()
            });
            (rect, limit)
        } else {
            (drag_rect(self.start, self.current, false, false).round(), None)
        };
        if rect.width() < 4 || rect.height() < 4 {
            return;
        }
        let sample = host.sample_image(self.sample_all_layers);
        self.pending = Some(PendingObject { mode: self.mode, limit });
        host.run_busy(BusyJob {
            tool: ToolId::ObjectSelection,
            message: tr(s::AutoSelectionTools_SelectingObject).into(),
            work: Box::new(move |_| Box::new(retouch::select_object(&sample, rect)) as BusyResult),
        });
    }

    fn busy_finished(&mut self, host: &mut dyn EditorHost, result: BusyResult) {
        let (Some(pending), Ok(mask)) = (self.pending.take(), result.downcast::<Mask>()) else { return };
        let Some(doc) = host.document() else { return };
        let mut mask = *mask;
        if let Some(limit) = &pending.limit {
            let lasso = mask_ops::from_path(Some(limit), FillType::Winding, doc.width(), doc.height(), true);
            mask = mask_ops::combine(Some(&mask), &lasso, SelectionMode::Intersect).expect("an intersection with a mask");
        }
        self.base.apply_selection(host, mask, pending.mode, tr(s::AutoSelectionTools_ObjectSelection));
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging {
            return;
        }
        if self.lasso_mode {
            overlay.polygon(&self.lasso, false, OverlayPen::Light);
        } else {
            overlay.rect(drag_rect(self.start, self.current, false, false), OverlayPen::Light);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::SelectionMode { id: "mode", value: self.base.mode },
            ToolOption::Separator,
            ToolOption::Combo {
                id: "lasso",
                label: Some(tr(s::EditorCommands_ModeColon).into()),
                items: vec![tr(s::Enum_ShapeKind_Rectangle).into(), tr(s::AutoSelectionTools_Lasso).into()],
                selected: self.lasso_mode as usize,
                width: 100.0,
                tooltip: None,
            },
            ToolOption::check("alllayers", s::Tools_SampleAllLayers, self.sample_all_layers),
            ToolOption::Separator,
            select_subject_button(),
            select_and_mask_button(None),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if self.base.set_common_option(id, &value) || run_select_buttons(host, id) {
            return;
        }
        match (id, value) {
            ("lasso", OptionValue::Index(i)) if i < 2 => self.lasso_mode = i == 1,
            ("alllayers", OptionValue::Bool(v)) => self.sample_all_layers = v,
            _ => {}
        }
    }

}

/// Quick Selection (`QuickSelectionTool`): paint over an area to grow a selection that stops at edges.
pub struct QuickSelectionTool {
    pub base: SelectionBase,
    stroke: Vec<Point>,
    edges: Option<LiveWire>,
    sample: Option<Pixmap>,
    mode: SelectionMode,
    start_selection: Option<Mask>,
    /// The document's state generation when the drag began: an undo or redo during it restores another state.
    generation: u64,
    hover: Option<Point>,
    pub size: f32,
    pub sample_all_layers: bool,
    pub auto_enhance: bool,
}

impl Default for QuickSelectionTool {
    fn default() -> Self {
        Self {
            base: SelectionBase::with_mode(SelectionMode::Add),
            stroke: Vec::new(),
            edges: None,
            sample: None,
            mode: SelectionMode::Replace,
            start_selection: None,
            generation: 0,
            hover: None,
            size: 30.0,
            sample_all_layers: true,
            auto_enhance: true,
        }
    }
}

impl QuickSelectionTool {
    /// Drops a drag an undo or redo has replaced the document's state under (see `generation`).
    fn drop_stale(&mut self, host: &dyn EditorHost) {
        if host.document().is_none_or(|d| d.state_generation() != self.generation) {
            self.sample = None;
            self.edges = None;
        }
    }

    fn grow(&self, host: &mut dyn EditorHost) {
        let (Some(sample), Some(edges)) = (&self.sample, &self.edges) else { return };
        let Some(doc) = host.document_mut() else { return };
        let mut grown = retouch::quick_select(sample, &self.stroke, self.size / 2.0, edges);
        if self.auto_enhance {
            mask_ops::blur(grown.make_mut(), 1.0);
        }
        doc.set_selection(mask_ops::combine(self.start_selection.as_ref(), &grown, self.mode));
        // The canvas shows the selection only as the quick mask.
        if doc.quick_mask {
            host.invalidate_canvas(None);
        } else {
            host.invalidate_overlay();
        }
    }
}

impl Tool for QuickSelectionTool {
    fn id(&self) -> ToolId {
        ToolId::QuickSelection
    }
    fn name(&self) -> &'static str {
        tr(s::AutoSelectionTools_QuickSelectionTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AutoSelectionTools_QuickSelectionHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Brush
    }
    fn brush_outline_size(&self, _host: &dyn EditorHost) -> f32 {
        self.size
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        self.mode = if input.alt() {
            SelectionMode::Subtract
        } else if doc.selection().is_none() {
            SelectionMode::Replace
        } else if self.base.mode == SelectionMode::Replace {
            SelectionMode::Add
        } else {
            self.base.mode
        };
        self.start_selection = doc.selection().cloned();
        self.generation = doc.state_generation();
        let sample = host.sample_image(self.sample_all_layers);
        self.edges = Some(LiveWire::new(&sample));
        self.sample = Some(sample);
        self.stroke.clear();
        self.stroke.push(input.doc);
        self.grow(host);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = Some(input.doc);
        self.drop_stale(host);
        if self.sample.is_none() {
            host.invalidate_overlay();
            return;
        }
        if Point::distance(*self.stroke.last().unwrap(), input.doc) < self.size / 4.0 {
            return;
        }
        self.stroke.push(input.doc);
        self.grow(host);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.drop_stale(host);
        if self.sample.take().is_none() {
            return;
        }
        self.edges = None;
        push_history(host, tr(s::AutoSelectionTools_QuickSelection));
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if let Some(p) = self.hover {
            let radius = (self.size / 2.0) as f64 * overlay.zoom();
            overlay.circle(p, radius, OverlayPen::White, None);
        }
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        match key {
            Key::OpenBracket => self.size = color_math::max_nan(1.0, self.size * 0.9 - 1.0),
            Key::CloseBracket => self.size = color_math::min_nan(5000.0, self.size * 1.1 + 1.0),
            _ => return base_key_down(self, host, key),
        }
        host.refresh_options();
        true
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::SelectionMode { id: "mode", value: self.base.mode },
            ToolOption::Separator,
            ToolOption::number("size", tr(s::PropertiesPanel_SizeColon).into(), 1.0, 2500.0, self.size as f64, "0", Some("px".into())),
            ToolOption::check("alllayers", s::Tools_SampleAllLayers, self.sample_all_layers),
            ToolOption::check("enhance", s::AutoSelectionTools_EnhanceEdge, self.auto_enhance),
            ToolOption::Separator,
            select_subject_button(),
            select_and_mask_button(None),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if self.base.set_common_option(id, &value) || run_select_buttons(host, id) {
            return;
        }
        match (id, value) {
            ("size", OptionValue::Number(v)) => self.size = v as f32,
            ("alllayers", OptionValue::Bool(v)) => self.sample_all_layers = v,
            ("enhance", OptionValue::Bool(v)) => self.auto_enhance = v,
            _ => {}
        }
    }

}

/// The Selection Brush (`SelectionBrushTool`): paints the selection, adding or subtracting.
pub struct SelectionBrushTool {
    pub base: SelectionBase,
    stroke: Option<BrushStroke>,
    /// The selection being painted; the document holds a copy between events.
    target: Option<Mask>,
    /// The document's state generation when the stroke began: an undo or redo during the drag restores another
    /// state, and the stroke, made for the old one (another size after a crop), is dropped instead of committed.
    generation: u64,
    hover: Option<Point>,
    pub size: f32,
    pub hardness: f32,
}

impl Default for SelectionBrushTool {
    fn default() -> Self {
        Self { base: SelectionBase::with_mode(SelectionMode::Add), stroke: None, target: None, generation: 0, hover: None, size: 40.0, hardness: 1.0 }
    }
}

impl SelectionBrushTool {
    /// `SetLiveSelection`: shown without the emptiness check, so the selection survives while it is empty.
    fn set_live_selection(&self, host: &mut dyn EditorHost) {
        let (Some(stroke), Some(target)) = (&self.stroke, &self.target) else { return };
        let Some(doc) = host.document_mut() else { return };
        doc.set_selection_live(Some(target.clone()));
        host.invalidate_canvas(Some(stroke.dirty()));
    }
}

impl SelectionBrushTool {
    /// Drops a stroke an undo or redo has replaced the document's state under (see `generation`). True when it did.
    fn drop_stale_stroke(&mut self, host: &dyn EditorHost) -> bool {
        if self.stroke.is_none() || host.document().is_some_and(|d| d.state_generation() == self.generation) {
            return false;
        }
        self.stroke = None;
        self.target = None;
        true
    }
}

impl Tool for SelectionBrushTool {
    fn id(&self) -> ToolId {
        ToolId::SelectionBrush
    }
    fn name(&self) -> &'static str {
        tr(s::AutoSelectionTools_SelectionBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AutoSelectionTools_SelectionBrushHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Brush
    }
    fn brush_outline_size(&self, _host: &dyn EditorHost) -> f32 {
        self.size
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document_mut() else { return };
        if !input.left_button {
            return;
        }
        let subtract = input.alt() || self.base.mode == SelectionMode::Subtract;
        let mut target = doc.selection().cloned().unwrap_or_else(|| Mask::new(doc.width(), doc.height(), 0));
        doc.set_selection(None);
        let tip = BrushPreset { hardness: self.hardness, spacing: 0.1, pressure_opacity: false, ..BrushPreset::default() };
        let mut stroke = BrushStroke::new(&StrokeTarget::Mask(target.make_mut()), crate::geometry::PointI::new(0, 0), tip, StrokeMode::Accumulate);
        stroke.size = self.size;
        stroke.color = if subtract { Color::BLACK } else { Color::WHITE };
        stroke.begin(&mut StrokeTarget::Mask(target.make_mut()), input.doc, input.pressure);
        self.stroke = Some(stroke);
        self.target = Some(target);
        self.generation = doc.state_generation();
        self.set_live_selection(host);
    }


    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.hover = Some(input.doc);
        self.drop_stale_stroke(host);
        let (Some(stroke), Some(target)) = (&mut self.stroke, &mut self.target) else {
            host.invalidate_overlay();
            return;
        };
        // Drop the document's copy first, so the next dab writes in place.
        if let Some(doc) = host.document_mut() {
            doc.set_selection_live(None);
        }
        stroke.line_to(&mut StrokeTarget::Mask(target.make_mut()), input.doc, input.pressure);
        self.set_live_selection(host);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.drop_stale_stroke(host) {
            return;
        }
        let (Some(_), Some(target)) = (self.stroke.take(), self.target.take()) else { return };
        let Some(doc) = host.document_mut() else { return };
        doc.set_selection(Some(target));
        push_history(host, tr(s::AutoSelectionTools_SelectionBrush));
        host.invalidate_canvas(None);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if let Some(p) = self.hover {
            let radius = (self.size / 2.0) as f64 * overlay.zoom();
            overlay.circle(p, radius, OverlayPen::White, None);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let modes = [SelectionMode::Add, SelectionMode::Subtract];
        vec![
            ToolOption::Combo {
                id: "mode",
                label: Some(tr(s::EditorCommands_ModeColon).into()),
                items: vec![tr(s::AutoSelectionTools_Add).into(), tr(s::BlendModes_Subtract).into()],
                selected: modes.iter().position(|&m| m == self.base.mode).unwrap_or(0),
                width: 100.0,
                tooltip: None,
            },
            ToolOption::number("size", tr(s::PropertiesPanel_SizeColon).into(), 1.0, 2500.0, self.size as f64, "0", Some("px".into())),
            // `Percent`: the value times 100 in single precision.
            ToolOption::number("hardness", tr(s::OptionsBuilder_HardnessColon).into(), 0.0, 100.0, (self.hardness * 100.0) as f64, "0", Some("%".into()))
                .with_width(40.0),
        ]
    }

    fn set_option(&mut self, _host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("mode", OptionValue::Index(i)) if i < 2 => self.base.mode = [SelectionMode::Add, SelectionMode::Subtract][i],
            ("size", OptionValue::Number(v)) => self.size = v as f32,
            ("hardness", OptionValue::Number(v)) => self.hardness = (v / 100.0) as f32,
            _ => {}
        }
    }

}
