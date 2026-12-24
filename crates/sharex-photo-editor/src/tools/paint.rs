//! The erasers (`Tools/EraserTools.cs`), the toning tools (`Tools/ToningTools.cs`) and the history brushes
//! (`Tools/HistoryBrushTools.cs`), as kinds of [`Painting`].

use std::sync::Arc;

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;
use tiny_skia::{LineCap, PathBuilder, Pixmap, Stroke, Transform};

use super::brush::{BrushBase, BrushKind, Painting, airbrush_button, clock_random, percent};
use super::{EditorHost, OptionValue, Overlay, OverlayPen, ToolId, ToolInput, ToolOption, zoom};
use crate::blend::LayerBlendMode;
use crate::color::Color;
use crate::document::PhotoDocument;
use crate::geometry::{Point, Rect, RectI};
use crate::history::DocumentState;
use crate::imaging::brush_engine::{BackgroundEraser, Blur, BrushStroke, DabInfo, DabProcessor, DodgeBurn, Sharpen, Smudge, Sponge, StrokeMode, ToneRange};
use crate::imaging::{color_math, image_ops};
use crate::layer::LayerId;
use crate::resources::BrushPreset;
use crate::shape::paint;

/// Whether the History source can be painted from: it is set and has the document's size (not from before a crop). Says
/// so otherwise.
fn history_source_fits(host: &mut dyn EditorHost) -> bool {
    let Some(doc) = host.document() else { return false };
    let Some(source) = doc.history().source() else {
        host.show_message(tr(s::HistoryBrushTools_SetSourceFirst).into());
        return false;
    };
    if source.state().width() != doc.width() || source.state().height() != doc.height() {
        host.show_message(tr(s::HistoryBrushTools_CanvasSizeMismatch).into());
        return false;
    }
    true
}

/// `HistoryBrushTool.HistorySampler`: the history source's pixels, of the same layer in that state if it has one,
/// otherwise of the whole flattened state, by document position.
pub fn history_sampler(doc: &PhotoDocument, layer: Option<LayerId>) -> Option<Box<dyn Fn(i32, i32) -> u32>> {
    let state: Arc<DocumentState> = doc.history().source()?.state().clone();
    if let Some(raster) = layer.and_then(|id| state.find_raster_layer(id)) {
        // The layer's pixels, looked up once.
        let (surface, offset) = (raster.surface.clone(), raster.offset);
        return Some(Box::new(move |x, y| image_ops::get_pixel(surface.pixmap(), x - offset.x, y - offset.y)));
    }
    Some(Box::new(move |x, y| image_ops::get_pixel(state.composite(), x, y)))
}

/// The eraser modes (`EraserMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EraserMode {
    #[default]
    Brush,
    Pencil,
    Block,
}

const ERASER_MODES: [EraserMode; 3] = [EraserMode::Brush, EraserMode::Pencil, EraserMode::Block];

/// The Eraser (`EraserTool`): erases to transparency, to the background colour on locked layers and masks, or to
/// the history source.
#[derive(Default)]
pub struct EraserKind {
    pub erase_mode: EraserMode,
    pub erase_to_history: bool,
}

pub type EraserTool = Painting<EraserKind>;

impl EraserTool {
    pub fn eraser() -> Self {
        let base = BrushBase { tip: BrushPreset { hardness: 1.0, spacing: 0.1, ..BrushPreset::default() }, smoothing: 0.0, ..BrushBase::default() };
        Painting::with_base(base, EraserKind::default())
    }
}

impl BrushKind for EraserKind {
    fn id(&self) -> ToolId {
        ToolId::Eraser
    }
    fn name(&self) -> &'static str {
        tr(s::EraserTools_EraserTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::EraserTools_EraserHint)
    }
    fn brush_outline_size(&self, base: &BrushBase, host: &dyn EditorHost) -> f32 {
        if self.erase_mode == EraserMode::Block { (16.0 / zoom(host)) as f32 } else { base.size }
    }

    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, input: &ToolInput) -> bool {
        !(self.erase_to_history || input.alt()) || history_source_fits(host)
    }
    fn configure_stroke(&mut self, base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        if self.erase_mode == EraserMode::Block {
            stroke.size = (16.0 / zoom(host)) as f32;
            stroke.aliased = true;
        }
        if self.erase_mode == EraserMode::Pencil {
            stroke.aliased = true;
        }
        if self.erase_to_history || input.alt() {
            if let Some(doc) = host.document() {
                let layer = base.target.as_ref().and_then(|t| t.layer);
                if let Some(sampler) = history_sampler(doc, layer) {
                    stroke.source = Some(sampler);
                }
            }
            return;
        }
        if base.target.as_ref().is_some_and(|t| t.is_mask()) {
            stroke.color = host.background();
            return;
        }
        if stroke.lock_transparency {
            // Layers with locked transparency (the background) are erased to the background colour.
            stroke.color = host.background();
            stroke.blend_mode = LayerBlendMode::Normal;
        } else {
            stroke.blend_mode = LayerBlendMode::Clear;
            stroke.color = Color::BLACK;
        }
    }

    fn draw_overlay(&self, base: &BrushBase, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.erase_mode == EraserMode::Block
            && let Some(p) = base.hover
        {
            let half = overlay.doc_length(8.0);
            overlay.rect(Rect::new(p.x - half, p.y - half, p.x + half, p.y + half), OverlayPen::Light);
            return;
        }
        base.draw_outline(overlay);
    }

    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let name = |m: EraserMode| {
            tr(match m {
                EraserMode::Brush => s::Enum_EraserMode_Brush,
                EraserMode::Pencil => s::Enum_EraserMode_Pencil,
                EraserMode::Block => s::Enum_EraserMode_Block,
            })
            .to_string()
        };
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "erasemode",
                Some(tr(s::EditorCommands_ModeColon)),
                ERASER_MODES.iter().map(|&m| name(m)).collect(),
                ERASER_MODES.iter().position(|&m| m == self.erase_mode).unwrap(),
                90.0,
            ),
            percent("opacity", s::EditorCommands_OpacityColon, base.opacity, None),
            percent("flow", s::Tools_FlowColon, base.flow, None),
            percent("smoothing", s::BrushToolBase_SmoothingColon, base.smoothing, None),
            ToolOption::check("history", s::EraserTools_EraseToHistory, self.erase_to_history),
        ]
    }

    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("erasemode", OptionValue::Index(i)) if *i < 3 => self.erase_mode = ERASER_MODES[*i],
            ("history", OptionValue::Bool(v)) => self.erase_to_history = *v,
            _ => {}
        }
    }
}

/// How the Background Eraser samples (`BackgroundEraserTool.Sampling`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EraserSampling {
    #[default]
    Continuous,
    Once,
    BackgroundSwatch,
}

const SAMPLINGS: [EraserSampling; 3] = [EraserSampling::Continuous, EraserSampling::Once, EraserSampling::BackgroundSwatch];

/// The Background Eraser (`BackgroundEraserTool`).
pub struct BackgroundEraserKind {
    pub sample_mode: EraserSampling,
    pub contiguous: bool,
    pub tolerance: i32,
    pub protect_foreground: bool,
    /// The Background layer this stroke made a normal one, and its name.
    unlocked: Option<(LayerId, String)>,
}

impl Default for BackgroundEraserKind {
    fn default() -> Self {
        Self { sample_mode: EraserSampling::Continuous, contiguous: true, tolerance: 50, protect_foreground: false, unlocked: None }
    }
}

pub type BackgroundEraserTool = Painting<BackgroundEraserKind>;

impl BackgroundEraserTool {
    pub fn background_eraser() -> Self {
        let base = BrushBase { tip: BrushPreset { hardness: 1.0, spacing: 0.25, ..BrushPreset::default() }, size: 50.0, smoothing: 0.0, ..BrushBase::default() };
        Painting::with_base(base, BackgroundEraserKind::default())
    }
}

impl BrushKind for BackgroundEraserKind {
    fn id(&self) -> ToolId {
        ToolId::BackgroundEraser
    }
    fn name(&self) -> &'static str {
        tr(s::EraserTools_BackgroundEraserTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::EraserTools_BackgroundEraserHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }

    /// A locked Background layer becomes a normal layer, so it can be erased to transparency.
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        self.unlocked = None;
        let Some(doc) = host.document_mut() else { return true };
        if let Some(layer) = doc.active_layer.and_then(|id| doc.find_layer_mut(id))
            && layer.is_raster()
            && layer.is_background
        {
            layer.set_background(false);
            self.unlocked = Some((layer.id(), std::mem::replace(&mut layer.name, tr(s::LayerNames_Layer0).into())));
            host.refresh_panels();
        }
        true
    }

    fn undo_start(&mut self, host: &mut dyn EditorHost) {
        let Some((id, name)) = self.unlocked.take() else { return };
        let Some(layer) = host.document_mut().and_then(|d| d.find_layer_mut(id)) else { return };
        layer.set_background(true);
        layer.name = name;
        host.refresh_panels();
    }

    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(BackgroundEraser::new(
            (self.tolerance as f32 * 2.55) as i32,
            self.sample_mode == EraserSampling::Continuous,
            self.contiguous,
            self.protect_foreground.then(|| host.foreground()),
            (self.sample_mode == EraserSampling::BackgroundSwatch).then(|| host.background()),
        )));
        stroke.lock_transparency = false;
    }

    fn draw_overlay(&self, base: &BrushBase, _host: &dyn EditorHost, overlay: &mut Overlay) {
        base.draw_outline(overlay);
        if let Some(p) = base.hover {
            let s = overlay.doc_length(4.0);
            overlay.line(Point::new(p.x - s, p.y), Point::new(p.x + s, p.y), OverlayPen::Light);
            overlay.line(Point::new(p.x, p.y - s), Point::new(p.x, p.y + s), OverlayPen::Light);
        }
    }

    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let name = |m: EraserSampling| {
            tr(match m {
                EraserSampling::Continuous => s::Enum_Sampling_Continuous,
                EraserSampling::Once => s::Enum_Sampling_Once,
                EraserSampling::BackgroundSwatch => s::Enum_Sampling_BackgroundSwatch,
            })
            .to_string()
        };
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "sampling",
                Some(tr(s::BrushTools_SamplingColon)),
                SAMPLINGS.iter().map(|&m| name(m)).collect(),
                SAMPLINGS.iter().position(|&m| m == self.sample_mode).unwrap(),
                140.0,
            ),
            ToolOption::combo(
                "limits",
                Some(tr(s::EraserTools_LimitsColon)),
                vec![tr(s::Tools_Contiguous).into(), tr(s::EraserTools_Discontiguous).into()],
                if self.contiguous { 0 } else { 1 },
                110.0,
            ),
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 0.0, 100.0, self.tolerance as f64, "0", Some("%".into())),
            ToolOption::check("protect", s::EraserTools_ProtectForeground, self.protect_foreground),
        ]
    }

    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("sampling", OptionValue::Index(i)) if *i < 3 => self.sample_mode = SAMPLINGS[*i],
            ("limits", OptionValue::Index(i)) if *i < 2 => self.contiguous = *i == 0,
            ("tolerance", OptionValue::Number(v)) => self.tolerance = *v as i32,
            ("protect", OptionValue::Bool(v)) => self.protect_foreground = *v,
            _ => {}
        }
    }
}

/// The Blur tool (`BlurTool`).
pub struct BlurKind {
    pub strength: f32,
}

impl Default for BlurKind {
    fn default() -> Self {
        Self { strength: 0.5 }
    }
}

pub type BlurTool = Painting<BlurKind>;

impl BrushKind for BlurKind {
    fn id(&self) -> ToolId {
        ToolId::Blur
    }
    fn name(&self) -> &'static str {
        tr(s::ToningTools_BlurTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::ToningTools_BlurHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(Blur(self.strength)));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![base.brush_picker(), percent("strength", s::HdrToningEditor_StrengthColon, self.strength, None)]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        if let ("strength", OptionValue::Number(v)) = (id, value) {
            self.strength = (*v / 100.0) as f32;
        }
    }
}

/// The Sharpen tool (`SharpenTool`).
pub struct SharpenKind {
    pub strength: f32,
    pub protect_detail: bool,
}

impl Default for SharpenKind {
    fn default() -> Self {
        Self { strength: 0.5, protect_detail: true }
    }
}

pub type SharpenTool = Painting<SharpenKind>;

impl BrushKind for SharpenKind {
    fn id(&self) -> ToolId {
        ToolId::Sharpen
    }
    fn name(&self) -> &'static str {
        tr(s::ToningTools_SharpenTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::ToningTools_SharpenHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(Sharpen { strength: self.strength, protect_detail: self.protect_detail }));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            base.brush_picker(),
            percent("strength", s::HdrToningEditor_StrengthColon, self.strength, None),
            ToolOption::check("protect", s::ToningTools_ProtectDetail, self.protect_detail),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("strength", OptionValue::Number(v)) => self.strength = (*v / 100.0) as f32,
            ("protect", OptionValue::Bool(v)) => self.protect_detail = *v,
            _ => {}
        }
    }
}

/// The Smudge tool (`SmudgeTool`): with Finger Painting (or Alt) it starts with the foreground colour.
pub struct SmudgeKind {
    pub strength: f32,
    pub finger_painting: bool,
}

impl Default for SmudgeKind {
    fn default() -> Self {
        Self { strength: 0.5, finger_painting: false }
    }
}

pub type SmudgeTool = Painting<SmudgeKind>;

impl SmudgeTool {
    pub fn smudge() -> Self {
        let base = BrushBase { tip: BrushPreset { hardness: 0.3, spacing: 0.05, ..BrushPreset::default() }, ..BrushBase::default() };
        Painting::with_base(base, SmudgeKind::default())
    }
}

impl BrushKind for SmudgeKind {
    fn id(&self) -> ToolId {
        ToolId::Smudge
    }
    fn name(&self) -> &'static str {
        tr(s::ToningTools_SmudgeTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::ToningTools_SmudgeHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        let finger = (self.finger_painting || input.alt()).then(|| host.foreground());
        stroke.processor = Some(Box::new(Smudge::new(self.strength, finger)));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            base.brush_picker(),
            percent("strength", s::HdrToningEditor_StrengthColon, self.strength, None),
            ToolOption::check("finger", s::ToningTools_FingerPainting, self.finger_painting),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("strength", OptionValue::Number(v)) => self.strength = (*v / 100.0) as f32,
            ("finger", OptionValue::Bool(v)) => self.finger_painting = *v,
            _ => {}
        }
    }
}

const TONE_RANGES: [ToneRange; 3] = [ToneRange::Shadows, ToneRange::Midtones, ToneRange::Highlights];

/// The Dodge and Burn tools (`DodgeBurnTool`): Alt does the other.
pub struct DodgeBurnKind {
    dodge: bool,
    pub range: ToneRange,
    pub exposure: f32,
    pub protect_tones: bool,
}

pub type DodgeBurnTool = Painting<DodgeBurnKind>;

impl DodgeBurnTool {
    pub fn dodge_burn(dodge: bool) -> Self {
        let base = BrushBase { size: 65.0, ..BrushBase::default() };
        Painting::with_base(base, DodgeBurnKind { dodge, range: ToneRange::Midtones, exposure: 0.5, protect_tones: true })
    }
}

impl BrushKind for DodgeBurnKind {
    fn id(&self) -> ToolId {
        if self.dodge { ToolId::Dodge } else { ToolId::Burn }
    }
    fn name(&self) -> &'static str {
        tr(if self.dodge { s::ToningTools_DodgeTool } else { s::ToningTools_BurnTool })
    }
    fn hint(&self) -> &'static str {
        tr(if self.dodge { s::ToningTools_DodgeHint } else { s::ToningTools_BurnHint })
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        stroke.processor =
            Some(Box::new(DodgeBurn { dodge: self.dodge != input.alt(), range: self.range, exposure: self.exposure, protect_tones: self.protect_tones }));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let name = |r: ToneRange| {
            tr(match r {
                ToneRange::Shadows => s::Enum_ToneRange_Shadows,
                ToneRange::Midtones => s::Enum_ToneRange_Midtones,
                ToneRange::Highlights => s::Enum_ToneRange_Highlights,
            })
            .to_string()
        };
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "range",
                Some(tr(s::ToningTools_RangeColon)),
                TONE_RANGES.iter().map(|&r| name(r)).collect(),
                TONE_RANGES.iter().position(|&r| r == self.range).unwrap(),
                110.0,
            ),
            percent("exposure", s::AdjustmentEditor_ExposureColon, self.exposure, None),
            airbrush_button(base.airbrush),
            ToolOption::check("protect", s::ToningTools_ProtectTones, self.protect_tones),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("range", OptionValue::Index(i)) if *i < 3 => self.range = TONE_RANGES[*i],
            ("exposure", OptionValue::Number(v)) => self.exposure = (*v / 100.0) as f32,
            ("protect", OptionValue::Bool(v)) => self.protect_tones = *v,
            _ => {}
        }
    }
}

/// The Sponge (`SpongeTool`): saturates or desaturates, at twice the flow.
pub struct SpongeKind {
    pub saturate: bool,
    pub vibrance: bool,
}

pub type SpongeTool = Painting<SpongeKind>;

impl SpongeTool {
    pub fn sponge() -> Self {
        let base = BrushBase { size: 65.0, ..BrushBase::default() };
        Painting::with_base(base, SpongeKind { saturate: false, vibrance: true })
    }
}

impl BrushKind for SpongeKind {
    fn id(&self) -> ToolId {
        ToolId::Sponge
    }
    fn name(&self) -> &'static str {
        tr(s::ToningTools_SpongeTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::ToningTools_SpongeHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(Sponge { saturate: self.saturate, flow: base.flow * 2.0, vibrance: self.vibrance }));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "saturate",
                Some(tr(s::EditorCommands_ModeColon)),
                vec![tr(s::Adjustments_Desaturate).into(), tr(s::ToningTools_Saturate).into()],
                self.saturate as usize,
                110.0,
            ),
            percent("flow", s::Tools_FlowColon, base.flow, None),
            ToolOption::check("vibrance", s::Adjustments_Vibrance, self.vibrance),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("saturate", OptionValue::Index(i)) if *i < 2 => self.saturate = *i == 1,
            ("vibrance", OptionValue::Bool(v)) => self.vibrance = *v,
            _ => {}
        }
    }
}

/// The History Brush (`HistoryBrushTool`): paints the history source back in.
#[derive(Default)]
pub struct HistoryBrushKind;

pub type HistoryBrushTool = Painting<HistoryBrushKind>;

impl BrushKind for HistoryBrushKind {
    fn id(&self) -> ToolId {
        ToolId::HistoryBrush
    }
    fn name(&self) -> &'static str {
        tr(s::HistoryBrushTools_HistoryBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::HistoryBrushTools_HistoryBrushHint)
    }
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        history_source_fits(host)
    }
    fn configure_stroke(&mut self, base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        stroke.source = history_sampler(doc, base.target.as_ref().and_then(|t| t.layer));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        base.brush_options(true, true, true, true)
    }
}

/// The Art History Brush's styles (`ArtStyle`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArtStyle {
    #[default]
    TightShort,
    TightMedium,
    TightLong,
    LooseMedium,
    LooseLong,
    Dab,
    TightCurl,
    LooseCurl,
}

const ART_STYLES: [ArtStyle; 8] =
    [ArtStyle::TightShort, ArtStyle::TightMedium, ArtStyle::TightLong, ArtStyle::LooseMedium, ArtStyle::LooseLong, ArtStyle::Dab, ArtStyle::TightCurl, ArtStyle::LooseCurl];

/// The Art History Brush (`ArtHistoryBrushTool`): stylised strokes in the history source's colours. C# draws them
/// with an unseeded `Random`, so they differ every time; this seeds .NET's `Random` from the clock to the same end.
pub struct ArtHistoryBrushKind {
    pub style: ArtStyle,
    pub area: f32,
    pub tolerance: i32,
}

pub type ArtHistoryBrushTool = Painting<ArtHistoryBrushKind>;

impl ArtHistoryBrushTool {
    pub fn art_history_brush() -> Self {
        let base = BrushBase { size: 10.0, tip: BrushPreset { hardness: 0.5, spacing: 0.5, ..BrushPreset::default() }, ..BrushBase::default() };
        Painting::with_base(base, ArtHistoryBrushKind { style: ArtStyle::TightShort, area: 50.0, tolerance: 0 })
    }
}

impl ArtStyle {
    /// The length, the curl and the spread (a part of the area) of its strokes at a brush size.
    fn shape(self, size: f32) -> (f32, f32, f32) {
        match self {
            ArtStyle::TightShort => (size * 1.5, 0.0, 0.5),
            ArtStyle::TightMedium => (size * 3.0, 0.0, 0.5),
            ArtStyle::TightLong => (size * 5.0, 0.0, 0.5),
            ArtStyle::LooseMedium => (size * 3.0, 0.3, 1.0),
            ArtStyle::LooseLong => (size * 5.0, 0.3, 1.0),
            ArtStyle::TightCurl => (size * 3.0, 1.2, 0.5),
            ArtStyle::LooseCurl => (size * 4.0, 1.6, 1.0),
            ArtStyle::Dab => (size * 0.2, 0.0, 1.0),
        }
    }
}

fn art_stroke_width(size: f32) -> f32 {
    (size / 3.0).max(1.0)
}

/// The dabs of the Art History Brush: short stroked paths in the source's colours.
struct ArtDabs {
    sample: Box<dyn Fn(i32, i32) -> u32>,
    random: sharex_imaging::effects::skia::DotNetRandom,
    area: f32,
    size: f32,
    style: ArtStyle,
    tolerance: i32,
}

impl DabProcessor for ArtDabs {
    fn process(&mut self, s: &DabInfo, pixels: &mut Pixmap, _rect: RectI, _alpha: &[f32], center: Point) {
        let count = (self.area / 4.0).clamp(4.0, 40.0) as i32;
        let size = self.size;
        let (length, curl, spread) = self.style.shape(size);
        let stroke = Stroke { width: art_stroke_width(size), line_cap: LineCap::Round, ..Stroke::default() };
        for _ in 0..count {
            let px = center.x + (self.random.next_single() * 2.0 - 1.0) * self.area * spread;
            let py = center.y + (self.random.next_single() * 2.0 - 1.0) * self.area * spread;
            let c = (self.sample)(px as i32 + s.offset.x, py as i32 + s.offset.y);
            if c >> 24 == 0 {
                continue;
            }
            let current = image_ops::get_pixel(pixels, px as i32, py as i32);
            if self.tolerance > 0 && color_math::distance(current, c) as f32 <= self.tolerance as f32 * 2.55 {
                continue;
            }
            if s.selection.is_some_and(|m| m.get(px as i32 + s.offset.x, py as i32 + s.offset.y) < 128) {
                continue;
            }
            let color = color_math::to_color(c).with_alpha((s.opacity * 255.0) as u8);
            let mut angle = self.random.next_single() * std::f32::consts::PI * 2.0;
            let mut b = PathBuilder::new();
            b.move_to(px, py);
            let (mut x, mut y) = (px, py);
            for _ in 0..6 {
                angle += curl * (self.random.next_single() - 0.3);
                x += angle.cos() * length / 6.0;
                y += angle.sin() * length / 6.0;
                b.line_to(x, y);
            }
            if let Some(path) = b.finish() {
                pixels.stroke_path(&path, &paint(color), &stroke, Transform::identity(), None);
            }
        }
    }
}

impl BrushKind for ArtHistoryBrushKind {
    fn id(&self) -> ToolId {
        ToolId::ArtHistoryBrush
    }
    fn name(&self) -> &'static str {
        tr(s::HistoryBrushTools_ArtHistoryBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::HistoryBrushTools_ArtHistoryBrushHint)
    }
    fn dab_reach(&self, base: &BrushBase) -> f32 {
        let (length, _, spread) = self.style.shape(base.size);
        self.area * spread + length + art_stroke_width(base.size)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        history_source_fits(host)
    }
    fn configure_stroke(&mut self, base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        let Some(sample) = history_sampler(doc, base.target.as_ref().and_then(|t| t.layer)) else { return };
        stroke.spacing_pixels = crate::imaging::color_math::max_nan(4.0, self.area / 3.0);
        stroke.processor = Some(Box::new(ArtDabs {
            sample,
            random: clock_random(),
            area: self.area,
            size: base.size,
            style: self.style,
            tolerance: self.tolerance,
        }));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let name = |a: ArtStyle| {
            tr(match a {
                ArtStyle::TightShort => s::Enum_ArtStyle_TightShort,
                ArtStyle::TightMedium => s::Enum_ArtStyle_TightMedium,
                ArtStyle::TightLong => s::Enum_ArtStyle_TightLong,
                ArtStyle::LooseMedium => s::Enum_ArtStyle_LooseMedium,
                ArtStyle::LooseLong => s::Enum_ArtStyle_LooseLong,
                ArtStyle::Dab => s::Enum_ArtStyle_Dab,
                ArtStyle::TightCurl => s::Enum_ArtStyle_TightCurl,
                ArtStyle::LooseCurl => s::Enum_ArtStyle_LooseCurl,
            })
            .to_string()
        };
        vec![
            base.brush_picker(),
            percent("opacity", s::EditorCommands_OpacityColon, base.opacity, None),
            ToolOption::combo(
                "style",
                Some(tr(s::MarqueeTools_StyleColon)),
                ART_STYLES.iter().map(|&a| name(a)).collect(),
                ART_STYLES.iter().position(|&a| a == self.style).unwrap(),
                120.0,
            ),
            ToolOption::number("area", tr(s::HistoryBrushTools_AreaColon).into(), 1.0, 500.0, self.area as f64, "0", Some("px".into())),
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 0.0, 100.0, self.tolerance as f64, "0", Some("%".into())),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("style", OptionValue::Index(i)) if *i < ART_STYLES.len() => self.style = ART_STYLES[*i],
            ("area", OptionValue::Number(v)) => self.area = *v as f32,
            ("tolerance", OptionValue::Number(v)) => self.tolerance = *v as i32,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::Tool;
    use super::*;

    #[test]
    fn a_background_eraser_stroke_that_paints_nothing_leaves_the_background_layer() {
        let mut host = TestHost::new(crate::surface::new_pixmap(40, 30));
        let id = host.doc.active_layer.unwrap();
        host.doc.find_layer_mut(id).unwrap().set_background(true);
        let mut tool = BackgroundEraserTool::background_eraser();
        for (x, background, name) in [(-500.0, true, "Layer"), (20.0, false, tr(s::LayerNames_Layer0))] {
            tool.pointer_down(&mut host, &at(x, 15.0));
            tool.pointer_up(&mut host, &at(x, 15.0));
            let layer = host.doc.find_layer(id).unwrap();
            assert_eq!((layer.is_background, layer.lock_transparency, layer.name.as_str()), (background, background, name), "{x}");
        }
    }
}
