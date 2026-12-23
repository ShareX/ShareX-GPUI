//! The stamps and the healing brushes (`Tools/StampTools.cs`), as kinds of [`Painting`].

use std::sync::Arc;

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;
use tiny_skia::Pixmap;

use super::brush::{BrushBase, BrushKind, Painting};
use super::{BusyJob, BusyResult, EditorHost, OptionValue, Overlay, OverlayPen, ToolId, ToolInput, ToolOption, dotnet_fixed, format_args, push_history, report_failure};
use crate::blend::LayerBlendMode;
use crate::color::{self, Color};
use crate::geometry::{Point, RectI};
use crate::imaging::brush_engine::{BrushStroke, StrokeTarget};
use sharex_imaging::effects::skia::DotNetRandom;
use crate::imaging::{image_ops, inpainting, mask_ops, retouch};
use crate::resources::BrushPreset;

/// `SourceBrushToolBase.Sampler`: the sample image's pixel at a point the map gives for a document position.
fn source_sampler(image: Arc<Pixmap>, offset: Point) -> Box<dyn Fn(i32, i32) -> u32> {
    // `(int)MathF.Round(x + offset)`: half to even.
    Box::new(move |x, y| image_ops::get_pixel(&image, (x as f32 + offset.x).round_ties_even() as i32, (y as f32 + offset.y).round_ties_even() as i32))
}

/// The Sample combo the source tools share (Current Layer, All Layers).
fn sample_combo(all_layers: bool) -> ToolOption {
    ToolOption::Combo {
        id: "sample",
        label: Some(tr(s::SamplingTools_SampleColon).into()),
        items: vec![tr(s::SamplingTools_CurrentLayer).into(), tr(s::EditorCommands_AllLayers).into()],
        selected: all_layers as usize,
        width: 130.0,
        tooltip: None,
    }
}

/// The source point an Alt-click set, and the offset to it the stroke keeps (aligned) or takes anew.
#[derive(Default)]
struct CloneSource {
    source: Option<Point>,
    offset: Option<Point>,
    aligned: bool,
    sample_all_layers: bool,
}

impl CloneSource {
    fn new() -> Self {
        Self { aligned: true, ..Self::default() }
    }

    /// `ConfigureStroke`: the sample image and the offset from this press.
    fn sampler(&mut self, host: &dyn EditorHost, input: &ToolInput) -> Box<dyn Fn(i32, i32) -> u32> {
        let image = Arc::new(host.sample_image(self.sample_all_layers));
        let source = self.source.unwrap();
        if self.offset.is_none() || !self.aligned {
            self.offset = Some(Point::new(source.x - input.doc.x, source.y - input.doc.y));
        }
        source_sampler(image, self.offset.unwrap())
    }

    /// Where the source is under the pointer.
    fn under(&self, hover: Point) -> Option<Point> {
        match (self.offset, self.source) {
            (Some(o), _) => Some(Point::new(hover.x + o.x, hover.y + o.y)),
            (None, Some(s)) => Some(s),
            _ => None,
        }
    }

    fn set_option(&mut self, id: &str, value: &OptionValue) {
        match (id, value) {
            ("aligned", OptionValue::Bool(v)) => self.aligned = *v,
            ("sample", OptionValue::Index(i)) if *i < 2 => self.sample_all_layers = *i == 1,
            _ => {}
        }
    }
}

/// The Clone Stamp (`CloneStampTool`): Alt-click sets the source, then painting clones it.
pub struct CloneStampKind {
    clone: CloneSource,
}

impl Default for CloneStampKind {
    fn default() -> Self {
        Self { clone: CloneSource::new() }
    }
}

pub type CloneStampTool = Painting<CloneStampKind>;

impl BrushKind for CloneStampKind {
    fn id(&self) -> ToolId {
        ToolId::CloneStamp
    }
    fn name(&self) -> &'static str {
        tr(s::StampTools_CloneStampTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::StampTools_CloneStampHint)
    }
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, input: &ToolInput) -> bool {
        if input.alt() {
            self.clone.source = Some(input.doc);
            self.clone.offset = None;
            host.set_status(Some(format_args(tr(s::StampTools_CloneSourceInfo), &[&dotnet_fixed(input.doc.x, 0), &dotnet_fixed(input.doc.y, 0)])));
            return false;
        }
        if self.clone.source.is_none() {
            host.show_message(tr(s::StampTools_NoCloneSource).into());
            return false;
        }
        true
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        stroke.source = Some(self.clone.sampler(host, input));
    }
    fn draw_overlay(&self, base: &BrushBase, _host: &dyn EditorHost, overlay: &mut Overlay) {
        base.draw_outline(overlay);
        if let Some(src) = base.hover.and_then(|h| self.clone.under(h)) {
            let d = overlay.doc_length(6.0);
            overlay.line(Point::new(src.x - d, src.y), Point::new(src.x + d, src.y), OverlayPen::Light);
            overlay.line(Point::new(src.x, src.y - d), Point::new(src.x, src.y + d), OverlayPen::Light);
        }
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = base.brush_options(true, true, true, true);
        options.push(ToolOption::check("aligned", s::StampTools_Aligned, self.clone.aligned));
        options.push(sample_combo(self.clone.sample_all_layers));
        options
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        self.clone.set_option(id, value);
    }
}

/// The Pattern Stamp (`PatternStampTool`): paints the pattern, aligned to the document or to each stroke;
/// Impressionist jitters it (C#'s unseeded `Random`, seeded from the clock here).
pub struct PatternStampKind {
    pub aligned: bool,
    pub impressionist: bool,
}

impl Default for PatternStampKind {
    fn default() -> Self {
        Self { aligned: true, impressionist: false }
    }
}

pub type PatternStampTool = Painting<PatternStampKind>;

impl BrushKind for PatternStampKind {
    fn id(&self) -> ToolId {
        ToolId::PatternStamp
    }
    fn name(&self) -> &'static str {
        tr(s::StampTools_PatternStampTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::StampTools_PatternStampHint)
    }
    /// C#'s window always has its default patterns (`Host.Patterns[0]`); with none there is nothing to paint.
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        host.pattern().is_some() || !host.patterns().is_empty()
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        let Some(pattern) = host.pattern().or_else(|| host.patterns().first().cloned()) else { return };
        let origin = if self.aligned { Point::default() } else { input.doc };
        let (ox, oy) = (origin.x as i32, origin.y as i32);
        if self.impressionist {
            let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as i32);
            let random = std::cell::RefCell::new(DotNetRandom::new(seed));
            stroke.source = Some(Box::new(move |x, y| {
                let mut r = random.borrow_mut();
                let jx = r.next_range(-3, 4);
                let jy = r.next_range(-3, 4);
                pattern.sample(x - ox + jx, y - oy + jy)
            }));
        } else {
            stroke.source = Some(Box::new(move |x, y| pattern.sample(x - ox, y - oy)));
        }
    }
    fn options(&self, base: &BrushBase, host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = base.brush_options(true, true, true, true);
        let patterns = host.patterns();
        let current = host.pattern();
        let selected = current.and_then(|c| patterns.iter().position(|p| p.name == c.name && Arc::ptr_eq(&p.tile, &c.tile))).unwrap_or(0);
        options.push(ToolOption::Combo {
            id: "pattern",
            label: Some(tr(s::FillDialog_PatternColon).into()),
            items: patterns.iter().map(|p| p.name.clone()).collect(),
            selected,
            width: 130.0,
            tooltip: None,
        });
        options.push(ToolOption::check("aligned", s::StampTools_Aligned, self.aligned));
        options.push(ToolOption::check("impressionist", s::StampTools_Impressionist, self.impressionist));
        options
    }
    fn set_option(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("pattern", OptionValue::Index(i)) => {
                if let Some(p) = host.patterns().get(*i).cloned() {
                    host.set_pattern(Some(p));
                }
            }
            ("aligned", OptionValue::Bool(v)) => self.aligned = *v,
            ("impressionist", OptionValue::Bool(v)) => self.impressionist = *v,
            _ => {}
        }
    }
}

/// The stroke's dirty area in its target's coordinates.
fn local_dirty(stroke: &BrushStroke, base: &BrushBase) -> RectI {
    let mut local = stroke.dirty();
    let offset = base.target.as_ref().map_or(Default::default(), |t| t.offset);
    local.offset(-offset.x, -offset.y);
    local
}

/// The Healing Brush (`HealingBrushTool`): clones like the Clone Stamp, then blends the texture into its
/// surroundings (Poisson) when the stroke ends.
pub struct HealingBrushKind {
    clone: CloneSource,
}

pub type HealingBrushTool = Painting<HealingBrushKind>;

impl HealingBrushTool {
    pub fn healing_brush() -> Self {
        let base = BrushBase { tip: BrushPreset { hardness: 1.0, spacing: 0.15, ..BrushPreset::default() }, size: 19.0, ..BrushBase::default() };
        Painting::with_base(base, HealingBrushKind { clone: CloneSource::new() })
    }
}

impl BrushKind for HealingBrushKind {
    fn id(&self) -> ToolId {
        ToolId::HealingBrush
    }
    fn name(&self) -> &'static str {
        tr(s::StampTools_HealingBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::StampTools_HealingBrushHint)
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, input: &ToolInput) -> bool {
        if input.alt() {
            self.clone.source = Some(input.doc);
            self.clone.offset = None;
            return false;
        }
        if self.clone.source.is_none() {
            host.show_message(tr(s::StampTools_NoHealingSource).into());
            return false;
        }
        true
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        stroke.source = Some(self.clone.sampler(host, input));
    }
    fn on_stroke_finished(&mut self, base: &mut BrushBase, host: &mut dyn EditorHost) {
        // Seamless (Poisson) blend of the cloned texture into the original pixels.
        if let Some(stroke) = base.stroke.take() {
            let mut original = stroke.base_pixmap();
            let mask = stroke.local_coverage_mask(8);
            let local = local_dirty(&stroke, base);
            let mut fits = false;
            base.with_target(host, |t| {
                // The target is gone or resized: nothing to blend into.
                fits = stroke.fits(t);
                let StrokeTarget::Color(pixels) = t else { return };
                if !fits {
                    return;
                }
                retouch::poisson_blend(&mut original, pixels, &mask, Some(local));
                // `DrawBitmap` with Src, clipped to the area: the blended pixels replace the painted ones.
                let area = RectI::intersection(local, RectI::new(0, 0, pixels.width() as i32, pixels.height() as i32));
                let w = pixels.width() as usize;
                for y in area.top.max(0)..area.bottom {
                    for x in area.left.max(0)..area.right {
                        let i = (y as usize * w + x as usize) * 4;
                        let p = color::load(&original.data()[i..i + 4]);
                        color::store(&mut pixels.data_mut()[i..i + 4], p);
                    }
                }
            });
            base.stroke = Some(stroke);
            if !fits {
                return;
            }
        }
        base.apply_target(host);
        push_history(host, &self.history_name());
    }
    fn draw_overlay(&self, base: &BrushBase, _host: &dyn EditorHost, overlay: &mut Overlay) {
        base.draw_outline(overlay);
        if let Some(src) = base.hover.and_then(|h| self.clone.under(h)) {
            overlay.circle(src, 3.0, OverlayPen::White, None);
        }
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![base.brush_picker(), ToolOption::check("aligned", s::StampTools_Aligned, self.clone.aligned), sample_combo(self.clone.sample_all_layers)]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        self.clone.set_option(id, value);
    }
}

/// How the Spot Healing Brush fills (`SpotHealingTool.HealType`): the patch size it inpaints with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HealType {
    #[default]
    ContentAware,
    CreateTexture,
    ProximityMatch,
}

const HEAL_TYPES: [HealType; 3] = [HealType::ContentAware, HealType::CreateTexture, HealType::ProximityMatch];

/// A Spot Healing fill waiting for its busy job.
struct PendingHeal {
    target: super::PaintTarget,
    /// The stroke's area and the grown hole, in document coordinates.
    dirty: RectI,
    message: String,
}

/// The Spot Healing Brush and the Remove tool (`SpotHealingTool`): paint over a blemish, and on release it is
/// filled by Content-Aware Fill.
pub struct SpotHealingKind {
    remove: bool,
    pub heal_type: HealType,
    /// Kept as C# keeps it; the fill reads the target layer.
    pub sample_all_layers: bool,
    pending: Option<PendingHeal>,
}

pub type SpotHealingTool = Painting<SpotHealingKind>;

impl SpotHealingTool {
    pub fn spot_healing(remove: bool) -> Self {
        let base = BrushBase {
            tip: BrushPreset { hardness: if remove { 0.8 } else { 1.0 }, spacing: 0.1, pressure_opacity: false, ..BrushPreset::default() },
            size: if remove { 60.0 } else { 25.0 },
            smoothing: 0.0,
            ..BrushBase::default()
        };
        Painting::with_base(base, SpotHealingKind { remove, heal_type: HealType::ContentAware, sample_all_layers: false, pending: None })
    }
}

impl BrushKind for SpotHealingKind {
    fn id(&self) -> ToolId {
        if self.remove { ToolId::Remove } else { ToolId::SpotHealingBrush }
    }
    fn name(&self) -> &'static str {
        tr(if self.remove { s::StampTools_RemoveTool } else { s::StampTools_SpotHealingBrushTool })
    }
    fn hint(&self) -> &'static str {
        tr(if self.remove { s::StampTools_RemoveHint } else { s::StampTools_SpotHealingHint })
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        // The painted area shows as a translucent preview; the pixels are put back before healing.
        stroke.color = if self.remove { Color::rgb(255, 80, 120) } else { Color::rgb(60, 60, 60) };
        stroke.opacity = 0.5;
        stroke.blend_mode = LayerBlendMode::Normal;
    }
    fn on_stroke_finished(&mut self, base: &mut BrushBase, host: &mut dyn EditorHost) {
        let Some(stroke) = base.stroke.take() else { return };
        let local = local_dirty(&stroke, base);
        let mut pixels = None;
        base.with_target(host, |t| {
            if stroke.fits(t)
                && let StrokeTarget::Color(p) = t
            {
                stroke.restore_base(p, local);
                pixels = Some((*p).clone());
            }
        });
        let mask = stroke.local_coverage_mask(10);
        // Grow the hole a little, so the blemish's edges are replaced too.
        let grown = mask_ops::morph(&mask, if self.remove { 3.0 } else { 2.0 });
        let patch = match self.heal_type {
            HealType::CreateTexture => 2,
            HealType::ProximityMatch => 4,
            HealType::ContentAware => 3,
        };
        let dirty = stroke.dirty();
        base.stroke = Some(stroke);
        let (Some(mut bitmap), Some(target)) = (pixels, base.target.clone()) else { return };
        // The grown hole can reach past the stroke.
        let mut hole = grown.bounds();
        hole.offset(target.offset.x, target.offset.y);
        let dirty = if hole.is_empty() { dirty } else { RectI::union(dirty, hole) };
        host.invalidate_canvas(Some(dirty));
        let message = tr(if self.remove { s::StampTools_Removing } else { s::StampTools_Healing }).to_string();
        self.pending = Some(PendingHeal { target, dirty, message: message.clone() });
        host.run_busy(BusyJob {
            tool: self.id(),
            message,
            work: Box::new(move |progress| {
                let filled = inpainting::fill(&mut bitmap, &grown, patch, None, Some(progress));
                Box::new(filled.map(|_| bitmap)) as BusyResult
            }),
        });
    }
    fn busy_finished(&mut self, base: &mut BrushBase, host: &mut dyn EditorHost, result: BusyResult) {
        let Some(pending) = self.pending.take() else { return };
        let Ok(result) = result.downcast::<Result<Pixmap, inpainting::FillError>>() else { return };
        // A failed fill (no source pixels) is reported as C#'s window reports the exception. The pixels are back as they
        // were, so there is no step to undo, though C# records one.
        let filled = match *result {
            Ok(filled) => filled,
            Err(e) => return report_failure(host, &pending.message, e.message()),
        };
        let saved = base.target.replace(pending.target);
        base.with_target(host, |t| {
            if let StrokeTarget::Color(p) = t
                && (p.width(), p.height()) == (filled.width(), filled.height())
            {
                p.data_mut().copy_from_slice(filled.data());
            }
        });
        base.apply_target(host);
        base.target = saved;
        push_history(host, &self.history_name());
        host.invalidate_canvas(Some(pending.dirty));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = vec![base.brush_picker()];
        if !self.remove {
            let name = |t: HealType| {
                tr(match t {
                    HealType::ContentAware => s::Enum_HealType_ContentAware,
                    HealType::CreateTexture => s::Enum_HealType_CreateTexture,
                    HealType::ProximityMatch => s::Enum_HealType_ProximityMatch,
                })
                .to_string()
            };
            options.push(ToolOption::Combo {
                id: "type",
                label: Some(tr(s::StampTools_TypeColon).into()),
                items: HEAL_TYPES.iter().map(|&t| name(t)).collect(),
                selected: HEAL_TYPES.iter().position(|&t| t == self.heal_type).unwrap(),
                width: 130.0,
                tooltip: None,
            });
        }
        options.push(ToolOption::check("alllayers", s::Tools_SampleAllLayers, self.sample_all_layers));
        options
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("type", OptionValue::Index(i)) if *i < 3 => self.heal_type = HEAL_TYPES[*i],
            ("alllayers", OptionValue::Bool(v)) => self.sample_all_layers = *v,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::{ToolId, ToolManager};

    #[test]
    fn a_fill_without_source_pixels_records_no_step() {
        let mut image = tiny_skia::Pixmap::new(12, 12).unwrap();
        image.fill(tiny_skia::Color::BLACK);
        let mut host = TestHost::new(image.clone());
        let mut tools = ToolManager::new(&host);
        tools.select(&mut host, ToolId::SpotHealingBrush);
        // The 25 pixel brush covers the whole layer.
        tools.pointer_down(&mut host, &at(6.0, 6.0));
        tools.pointer_up(&mut host, &at(6.0, 6.0));
        let (tool, result) = host.busy.take().expect("the fill ran");
        tools.busy_finished(&mut host, tool, result);
        assert_eq!(host.messages.len(), 1, "it says why");
        assert_eq!(host.doc.history().entries().len(), 1);
        let layer = host.doc.active_layer.unwrap();
        assert!(host.doc.raster_mut(layer).unwrap().surface.pixmap().data() == image.data(), "the pixels are back");
    }
}
