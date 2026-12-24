//! What the painting tools share (`Tools/BrushToolBase.cs`) and the brush tools (`Tools/BrushTools.cs`).
//!
//! A painting tool is [`Painting`]: the shared brush state ([`BrushBase`]) and a [`BrushKind`] that says what its
//! strokes do. The stroke itself is the brush engine's, painting into the target chosen when it starts.

use std::any::Any;
use std::collections::HashSet;

use sharex_imaging::effects::skia::DotNetRandom;
use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{
    EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, format1,
    push_history, require_editable_layer,
};
use crate::adjustment::{AdjustmentKind, AdjustmentSettings};
use crate::blend::{self, LayerBlendMode};
use crate::color::Color;
use crate::geometry::{Point, PointI, RectI};
use crate::imaging::brush_engine::{BrushStroke, ColorReplace, Mixer, ReplaceMode, StrokeMode, StrokeTarget};
use crate::imaging::color_math::{self, clamp, max_nan};
use crate::imaging::image_ops;
use crate::layer::{Layer, LayerContent, LayerId};
use crate::resources::{BrushPreset, BrushTipShape};
use crate::surface::Mask;

/// Where a stroke paints (`PaintTarget.Surface`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintSurface {
    /// A raster layer's pixels.
    Layer(LayerId),
    /// A layer's mask.
    LayerMask(LayerId),
    /// The quick mask: the selection, painted in the brush base's own copy.
    QuickMask,
    /// An alpha channel, by index.
    Channel(usize),
}

/// The surface a painting tool writes to (`PaintTarget`).
#[derive(Clone, Debug, PartialEq)]
pub struct PaintTarget {
    pub surface: PaintSurface,
    /// The document position of the surface's top-left pixel.
    pub offset: PointI,
    /// The raster layer painted, for its pixels.
    pub layer: Option<LayerId>,
    pub lock_transparency: bool,
}

impl PaintTarget {
    pub fn is_mask(&self) -> bool {
        !matches!(self.surface, PaintSurface::Layer(_))
    }
}

/// The brush state every painting tool has (`BrushToolBase`).
pub struct BrushBase {
    pub tip: BrushPreset,
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    pub blend_mode: LayerBlendMode,
    /// Lazy-mouse smoothing, 0 to 1.
    pub smoothing: f32,
    pub airbrush: bool,
    pub(crate) stroke: Option<BrushStroke>,
    pub(crate) target: Option<PaintTarget>,
    pub(crate) quick_mask: Option<Mask>,
    pub(crate) hover: Option<Point>,
    pub(crate) smoothed: Point,
    pub(crate) last_input: Point,
    pub(crate) last_stroke_end: Option<Point>,
    pub(crate) last_pressure: f32,
    pub(crate) timer: bool,
    /// How far past the brush the stroke's dabs paint ([`BrushKind::dab_reach`]).
    pub(crate) reach: f32,
    /// The document's state and layer tree generations when the stroke started
    /// ([`crate::document::PhotoDocument::state_generation`], [`crate::document::PhotoDocument::layers_generation`]).
    pub(crate) stroke_generation: (u64, u64),
}

impl Default for BrushBase {
    fn default() -> Self {
        Self {
            tip: BrushPreset { name: tr(s::Resources_SoftRound).into(), hardness: 0.0, spacing: 0.1, ..BrushPreset::default() },
            size: 30.0,
            opacity: 1.0,
            flow: 1.0,
            blend_mode: LayerBlendMode::Normal,
            smoothing: 0.1,
            airbrush: false,
            stroke: None,
            target: None,
            quick_mask: None,
            hover: None,
            smoothed: Point::default(),
            last_input: Point::default(),
            last_stroke_end: None,
            last_pressure: 1.0,
            timer: false,
            reach: 0.0,
            stroke_generation: (0, 0),
        }
    }
}

/// What makes one painting tool differ from another (the overrides of `BrushToolBase`).
pub trait BrushKind: Any {
    fn id(&self) -> ToolId;
    fn name(&self) -> &'static str;
    fn hint(&self) -> &'static str;
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Accumulate
    }

    /// Whether the tool paints on masks: the quick mask, layer masks and channels.
    fn supports_mask_targets(&self) -> bool {
        true
    }
    fn show_flow(&self) -> bool {
        true
    }

    /// The history entry's name: the tool's name without " Tool".
    fn history_name(&self) -> String {
        self.name().replace(" Tool", "")
    }
    fn can_start(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        true
    }

    /// Takes back what [`Self::can_start`] changed in the document, as the stroke painted nothing and so records no
    /// history step (C# leaves the change there without one).
    fn undo_start(&mut self, _host: &mut dyn EditorHost) {}
    fn configure_stroke(&mut self, base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput);
    /// The stroke has painted: by default the target is applied and the history recorded.
    fn on_stroke_finished(&mut self, base: &mut BrushBase, host: &mut dyn EditorHost) {
        base.apply_target(host);
        push_history(host, &self.history_name());
    }

    /// How far past the brush a dab paints.
    fn dab_reach(&self, _base: &BrushBase) -> f32 {
        0.0
    }
    fn brush_outline_size(&self, base: &BrushBase, _host: &dyn EditorHost) -> f32 {
        base.size
    }

    /// After the brush base has finished a release (`SourceBrushToolBase.PointerUp`).
    fn after_pointer_up(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost) {}
    /// The result of a busy job the kind started.
    fn busy_finished(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, _result: super::BusyResult) {}
    fn draw_overlay(&self, base: &BrushBase, _host: &dyn EditorHost, overlay: &mut Overlay) {
        base.draw_outline(overlay);
    }
    fn options(&self, base: &BrushBase, host: &dyn EditorHost) -> Vec<ToolOption>;
    /// The tool's own options; the brush base handles the picker and its common options first.
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, _id: &str, _value: &OptionValue) {}
}

impl BrushBase {
    /// `ResolveTarget`: where painting goes, creating masks when needed.
    fn resolve_target(&mut self, host: &mut dyn EditorHost, kind: &dyn BrushKind) -> Option<PaintTarget> {
        let doc = host.document_mut()?;
        let (w, h) = (doc.width(), doc.height());
        let masks = kind.supports_mask_targets();
        if masks && doc.quick_mask {
            self.quick_mask = Some(doc.selection().cloned().unwrap_or_else(|| Mask::new(w, h, 255)));
            return Some(PaintTarget { surface: PaintSurface::QuickMask, offset: PointI::new(0, 0), layer: None, lock_transparency: false });
        }
        if masks && let Some(i) = doc.active_channel.filter(|&i| i < doc.channels.len()) {
            return Some(PaintTarget { surface: PaintSurface::Channel(i), offset: PointI::new(0, 0), layer: None, lock_transparency: false });
        }
        if doc.editing_mask
            && let Some(id) = doc.active_layer.filter(|&id| doc.find_layer(id).is_some_and(|l| l.mask.is_some()))
        {
            if !masks {
                let message = format1(tr(s::BrushToolBase_CannotPaintOnMask), kind.name());
                host.show_message(message);
                return None;
            }
            return Some(PaintTarget { surface: PaintSurface::LayerMask(id), offset: PointI::new(0, 0), layer: None, lock_transparency: false });
        }
        let id = require_editable_layer(host, kind.name())?;
        let doc = host.document_mut()?;
        let bounds = doc.bounds();
        let raster = doc.raster_mut(id)?;
        raster.ensure_covers(bounds);
        let offset = raster.offset;
        let layer = doc.find_layer(id)?;
        Some(PaintTarget { surface: PaintSurface::Layer(id), offset, layer: Some(id), lock_transparency: layer.lock_transparency })
    }

    /// Runs `f` on the target's pixels (`PaintTarget.Surface`). The quick mask is the base's own copy; the
    /// document gets it back through [`Self::apply_target`].
    pub(crate) fn with_target<R>(&mut self, host: &mut dyn EditorHost, f: impl FnOnce(&mut StrokeTarget) -> R) -> Option<R> {
        let target = self.target.clone()?;
        let doc = host.document_mut()?;
        let (w, h) = (doc.width(), doc.height());
        Some(match target.surface {
            PaintSurface::Layer(id) => f(&mut StrokeTarget::Color(doc.raster_mut(id)?.surface.make_mut())),
            PaintSurface::LayerMask(id) => f(&mut StrokeTarget::Mask(doc.find_layer_mut(id)?.writable_mask(w, h))),
            PaintSurface::Channel(i) => f(&mut StrokeTarget::Mask(doc.channels.get_mut(i)?.mask.make_mut())),
            PaintSurface::QuickMask => {
                // The document's copy goes first, so the mask is written in place, and it comes straight back: C#
                // paints the live selection itself.
                let mask = self.quick_mask.as_mut().filter(|m| (m.width(), m.height()) == (w, h))?;
                doc.set_selection_live(None);
                let result = f(&mut StrokeTarget::Mask(mask.make_mut()));
                doc.set_selection_live(Some(mask.clone()));
                result
            }
        })
    }

    /// True when the stroke's surface was replaced since the stroke started: a restored state (an undo, say) replaces
    /// layers and channels, a new layer tree (Flatten Image) only layers. C#'s stroke kept the surface it started on,
    /// which is no longer in the document, so the rest of the stroke must not write into what replaced it. The quick
    /// mask is the stroke's own copy in C# too, and goes on being painted and shown.
    fn state_replaced(&self, host: &dyn EditorHost) -> bool {
        let Some(doc) = host.document() else { return true };
        match self.target.as_ref().map(|t| &t.surface) {
            Some(PaintSurface::QuickMask) => false,
            Some(PaintSurface::Channel(_)) => doc.state_generation() != self.stroke_generation.0,
            _ => doc.layers_generation() != self.stroke_generation.1,
        }
    }

    /// Drops a stroke a restored state replaced the surface of (see [`Self::state_replaced`]): the rest of it would
    /// have gone to the surface C# kept, out of the document. True when it was dropped.
    fn drop_stale_stroke(&mut self, host: &mut dyn EditorHost, id: ToolId) -> bool {
        if self.stroke.is_none() || !self.state_replaced(host) {
            return false;
        }
        self.stop_timer(host, id);
        self.stroke = None;
        self.target = None;
        self.quick_mask = None;
        true
    }

    /// `PaintTarget.Apply`: the quick mask shown as the selection.
    pub(crate) fn apply_target(&mut self, host: &mut dyn EditorHost) {
        if self.target.as_ref().is_some_and(|t| t.surface == PaintSurface::QuickMask)
            && let (Some(mask), Some(doc)) = (&self.quick_mask, host.document_mut())
            && (mask.width(), mask.height()) == (doc.width(), doc.height())
        {
            doc.set_selection_live(Some(mask.clone()));
        }
    }

    /// `DabRect`: the area a dab at `p` can change.
    fn dab_rect(&self, p: Point) -> RectI {
        let r = (self.size / 2.0 + self.tip.scatter * self.size + self.reach + 2.0).ceil() as i32;
        RectI::new(p.x as i32 - r, p.y as i32 - r, p.x as i32 + r, p.y as i32 + r)
    }

    /// The area a stroke has changed, with what its dabs paint past the brush.
    fn painted_area(&self, stroke: &BrushStroke) -> RectI {
        let (mut area, reach) = (stroke.dirty(), self.reach.ceil() as i32);
        if !area.is_empty() {
            area.inflate(reach, reach);
        }
        area
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput, kind: &mut dyn BrushKind) {
        self.hover = Some(input.doc);
        if !input.left_button || host.document().is_none() || !kind.can_start(self, host, input) {
            return;
        }
        let Some(target) = self.resolve_target(host, kind) else {
            kind.undo_start(host);
            return;
        };
        self.target = Some(target.clone());
        let quick = target.surface == PaintSurface::QuickMask;
        let selection = if quick { None } else { host.document().and_then(|d| d.selection().cloned()) };
        let (tip, mode) = (self.tip.clone(), kind.stroke_mode());
        let Some(mut stroke) = self.with_target(host, |t| BrushStroke::new(t, target.offset, tip, mode)) else { return };
        stroke.size = self.size;
        stroke.opacity = self.opacity;
        stroke.flow = if kind.show_flow() { self.flow } else { 1.0 };
        stroke.blend_mode = self.blend_mode;
        stroke.lock_transparency = target.lock_transparency;
        stroke.selection = selection;
        kind.configure_stroke(self, host, &mut stroke, input);
        self.smoothed = input.doc;
        self.last_input = input.doc;
        self.last_pressure = input.pressure;
        let from = if input.shift() { self.last_stroke_end } else { None };
        self.with_target(host, |t| match from {
            Some(last) => {
                stroke.begin(t, last, input.pressure);
                stroke.line_to(t, input.doc, input.pressure);
            }
            None => stroke.begin(t, input.doc, input.pressure),
        });
        self.reach = kind.dab_reach(self);
        let dirty = self.painted_area(&stroke);
        self.stroke = Some(stroke);
        self.stroke_generation = host.document().map_or((0, 0), |d| (d.state_generation(), d.layers_generation()));
        self.apply_target(host);
        host.invalidate_canvas(Some(dirty));
        if self.airbrush {
            self.timer = true;
            host.start_timer(kind.id(), 40);
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput, id: ToolId) -> bool {
        self.hover = Some(input.doc);
        if self.stroke.is_none() || self.drop_stale_stroke(host, id) {
            host.invalidate_overlay();
            return false;
        }
        self.last_input = input.doc;
        self.last_pressure = input.pressure;
        let mut target = input.doc;
        if self.smoothing > 0.0 {
            // Pulled-string smoothing: the brush follows only once the pointer is beyond a radius.
            let radius = self.smoothing * max_nan(10.0, self.size) * 0.8;
            let (dx, dy) = (target.x - self.smoothed.x, target.y - self.smoothed.y);
            let distance = (dx * dx + dy * dy).sqrt();
            if distance <= radius {
                return false;
            }
            let step = distance - radius;
            target = Point::new(self.smoothed.x + dx / distance * step, self.smoothed.y + dy / distance * step);
        }
        let mut stroke = self.stroke.take().unwrap();
        // A stroke left from before a tool switch skips a surface an undo has since resized.
        self.with_target(host, |t| if stroke.fits(t) { stroke.line_to(t, target, input.pressure) });
        self.stroke = Some(stroke);
        let previous = std::mem::replace(&mut self.smoothed, target);
        self.apply_target(host);
        // The dabs run from the previous point to this one, so the canvas is redrawn over both ends (what C#'s
        // `changed.Union(DabRect(_smoothed))` meant to cover): only the dirty area is composited again.
        host.invalidate_canvas(Some(RectI::union(self.dab_rect(previous), self.dab_rect(target))));
        true
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, kind: &mut dyn BrushKind) {
        self.stop_timer(host, kind.id());
        if self.stroke.is_none() || self.target.is_none() || self.drop_stale_stroke(host, kind.id()) {
            return;
        }
        let mut stroke = self.stroke.take().unwrap();
        if self.smoothing > 0.0 {
            let (p, pressure) = (self.last_input, self.last_pressure);
            self.with_target(host, |t| if stroke.fits(t) { stroke.line_to(t, p, pressure) });
        }
        self.last_stroke_end = Some(self.last_input);
        let dirty = self.painted_area(&stroke);
        if stroke.has_painted() {
            self.stroke = Some(stroke);
            kind.on_stroke_finished(self, host);
            self.stroke = None;
        } else {
            kind.undo_start(host);
        }
        self.target = None;
        self.quick_mask = None;
        host.invalidate_canvas(Some(dirty));
    }

    fn stop_timer(&mut self, host: &mut dyn EditorHost, id: ToolId) {
        if std::mem::take(&mut self.timer) {
            host.stop_timer(id);
        }
    }

    /// The airbrush timer: another dab where the brush is.
    fn timer_tick(&mut self, host: &mut dyn EditorHost, id: ToolId) {
        if self.drop_stale_stroke(host, id) {
            return;
        }
        let Some(mut stroke) = self.stroke.take() else { return };
        let (p, pressure) = (self.smoothed, self.last_pressure);
        self.with_target(host, |t| if stroke.fits(t) { stroke.dab(t, p, pressure) });
        self.stroke = Some(stroke);
        host.invalidate_canvas(Some(self.dab_rect(p)));
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> Option<bool> {
        let bracket = matches!(key, Key::OpenBracket | Key::CloseBracket);
        if bracket && !modifiers.shift {
            let s = self.size;
            self.size = if key == Key::OpenBracket {
                max_nan(1.0, if s < 10.0 { s - 1.0 } else if s < 100.0 { s - 5.0 } else { s * 0.9 })
            } else {
                let grown = if s < 10.0 { s + 1.0 } else if s < 100.0 { s + 5.0 } else { s * 1.1 };
                if grown.is_nan() { grown } else { grown.min(5000.0) }
            };
            host.refresh_options();
            host.invalidate_overlay();
            return Some(true);
        }
        if bracket {
            self.tip.hardness = clamp(self.tip.hardness + if key == Key::CloseBracket { 0.25 } else { -0.25 }, 0.0, 1.0);
            host.refresh_options();
            return Some(true);
        }
        if let Key::Digit(d) = key
            && modifiers == Modifiers::default()
        {
            self.opacity = if d == 0 { 1.0 } else { d as f32 / 10.0 };
            host.refresh_options();
            return Some(true);
        }
        None
    }

    /// The brush outline: the tip's shape at its angle, or a circle.
    pub(crate) fn draw_outline(&self, overlay: &mut Overlay) {
        let Some(p) = self.hover else { return };
        if (self.size as f64 * overlay.zoom()) < 3.0 {
            return;
        }
        if self.tip.roundness < 0.99 || self.tip.shape == BrushTipShape::Square {
            let r = self.size / 2.0;
            let angle = self.tip.angle * std::f32::consts::PI / 180.0;
            let points: Vec<Point> = (0..48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::PI * 2.0;
                    let (u, v) = (t.cos() * r, t.sin() * r * self.tip.roundness);
                    Point::new(p.x + u * angle.cos() - v * angle.sin(), p.y + u * angle.sin() + v * angle.cos())
                })
                .collect();
            overlay.polygon(&points, true, OverlayPen::Light);
        } else {
            overlay.brush_circle(p, self.size);
        }
    }

    /// `OptionsBuilder.BrushPicker`.
    pub fn brush_picker(&self) -> ToolOption {
        ToolOption::BrushPicker { id: "brush", preset: self.tip.clone(), size: self.size }
    }

    /// `BuildBrushOptions`.
    pub fn brush_options(&self, show_flow: bool, blend_mode: bool, opacity: bool, flow: bool) -> Vec<ToolOption> {
        let mut options = vec![self.brush_picker(), ToolOption::Separator];
        if blend_mode {
            options.push(blend_mode_option(self.blend_mode));
        }
        if opacity {
            options.push(percent("opacity", s::EditorCommands_OpacityColon, self.opacity, Some(s::BrushToolBase_OpacityTip)));
        }
        if flow && show_flow {
            options.push(percent("flow", s::Tools_FlowColon, self.flow, Some(s::BrushToolBase_FlowTip)));
            options.push(airbrush_button(self.airbrush));
        }
        options.push(percent("smoothing", s::BrushToolBase_SmoothingColon, self.smoothing, None));
        options.push(ToolOption::Check {
            id: "pressuresize",
            text: tr(s::BrushToolBase_PressureSize).into(),
            value: self.tip.pressure_size,
            tooltip: Some(tr(s::BrushesPanel_PressureSize).into()),
        });
        options
    }

    /// The options every painting tool may show; true when `id` was one of them.
    fn set_common_option(&mut self, host: &mut dyn EditorHost, id: &str, value: &OptionValue) -> bool {
        match (id, value) {
            // A preset from the picker: its tip and its size.
            ("brush", OptionValue::Brush(preset)) => {
                self.tip = preset.clone();
                self.size = preset.size;
                host.refresh_options();
            }
            ("brushsize", OptionValue::Number(v)) => {
                self.size = *v as f32;
                host.invalidate_overlay();
            }
            ("brushhardness", OptionValue::Number(v)) => self.tip.hardness = (*v / 100.0) as f32,
            ("blend", OptionValue::Index(i)) => set_blend_mode(&mut self.blend_mode, *i),
            ("opacity", OptionValue::Number(v)) => self.opacity = (*v / 100.0) as f32,
            ("flow", OptionValue::Number(v)) => self.flow = (*v / 100.0) as f32,
            ("airbrush", _) => {
                self.airbrush = !self.airbrush;
                host.refresh_options();
            }
            ("smoothing", OptionValue::Number(v)) => self.smoothing = (*v / 100.0) as f32,
            ("pressuresize", OptionValue::Bool(v)) => self.tip.pressure_size = *v,
            _ => return false,
        }
        true
    }
}

pub(crate) fn blend_mode_option(value: LayerBlendMode) -> ToolOption {
    let modes = blend::paint_modes();
    ToolOption::combo(
        "blend",
        Some(tr(s::EditorCommands_ModeColon)),
        modes.iter().map(|m| m.name().to_string()).collect(),
        modes.iter().position(|&m| m == value).unwrap_or(0),
        120.0,
    )
}

/// The combo of the host's patterns, on the one it paints with.
pub(crate) fn pattern_combo(host: &dyn EditorHost, label: Option<&str>, width: f64) -> ToolOption {
    let patterns = host.patterns();
    // `Equals`: the same pattern object.
    let selected = host.pattern().and_then(|c| patterns.iter().position(|p| p.name == c.name && std::sync::Arc::ptr_eq(&p.tile, &c.tile))).unwrap_or(0);
    ToolOption::combo("pattern", label, patterns.iter().map(|p| p.name.clone()).collect(), selected, width)
}

/// Sets `target` to the paint mode at `i` of the Mode combo, if there is one.
pub(crate) fn set_blend_mode(target: &mut LayerBlendMode, i: usize) {
    if let Some(&m) = blend::paint_modes().get(i) {
        *target = m;
    }
}

/// `OptionsBuilder.Percent`.
pub(crate) fn percent(id: &'static str, label: sharex_l10n::Key, value: f32, tooltip: Option<sharex_l10n::Key>) -> ToolOption {
    let mut option = ToolOption::number(id, tr(label).into(), 0.0, 100.0, (value * 100.0) as f64, "0", Some("%".into())).with_width(40.0);
    if let ToolOption::Number { tooltip: t, .. } = &mut option {
        *t = tooltip.map(|k| tr(k).to_string());
    }
    option
}

/// .NET's `new Random()`, which gives other numbers every time: seeded from the clock.
pub(crate) fn clock_random() -> DotNetRandom {
    DotNetRandom::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as i32))
}

pub(crate) fn airbrush_button(active: bool) -> ToolOption {
    ToolOption::IconButton { id: "airbrush", icon: "photo-editor/airbrush", tooltip: tr(s::BrushToolBase_AirbrushTip).into(), active }
}

/// `EditorCommands.StrokePath`: `brush`'s tip at its size, opacity and flow, in `color`, stamped along every contour
/// of `path` a pixel apart (`SKPathMeasure.GetPosition`) on raster `layer`, grown to cover the document first. The
/// layer's transparency lock and the selection hold. Returns the painted area in document coordinates (`None`: not
/// a raster layer, or nothing painted); the caller commits.
pub fn stroke_path(doc: &mut crate::document::PhotoDocument, layer: LayerId, path: &crate::vector::VectorPath, brush: &BrushBase, color: Color) -> Option<RectI> {
    let selection = doc.selection().cloned();
    let lock_transparency = doc.find_layer(layer)?.lock_transparency;
    let bounds = doc.bounds();
    let raster = doc.raster_mut(layer)?;
    // `EnsureCovers` comes first, as in C#: the layer grows even for a path with nothing to walk.
    raster.ensure_covers(bounds);
    let outline = path.to_path()?;
    let contours = crate::path_measure::contours(&outline);
    let offset = raster.offset;
    let mut target = StrokeTarget::Color(raster.surface.make_mut());
    let mut stroke = BrushStroke::new(&target, offset, brush.tip.clone(), StrokeMode::Accumulate);
    stroke.size = brush.size;
    stroke.opacity = brush.opacity;
    stroke.flow = brush.flow;
    stroke.color = color;
    stroke.lock_transparency = lock_transparency;
    stroke.selection = selection;
    for contour in &contours {
        let length = contour.length();
        let mut first = true;
        // `for (float d = 0; d <= length; d += 1)`, in floats as C# counts.
        let mut d = 0.0f32;
        while d <= length {
            if let Some(p) = contour.position(d) {
                if first {
                    stroke.begin(&mut target, p, 1.0);
                    first = false;
                } else {
                    stroke.line_to(&mut target, p, 1.0);
                }
            }
            d += 1.0;
        }
    }
    let dirty = stroke.dirty();
    if dirty.is_empty() {
        return None;
    }
    doc.invalidate(Some(dirty));
    Some(dirty)
}

/// A painting tool: the brush base and what its strokes do.
pub struct Painting<K: BrushKind> {
    pub base: BrushBase,
    pub kind: K,
}

impl<K: BrushKind> Painting<K> {
    pub fn new(kind: K) -> Self {
        Self { base: BrushBase::default(), kind }
    }

    pub fn with_base(base: BrushBase, kind: K) -> Self {
        Self { base, kind }
    }
}

impl<K: BrushKind> Tool for Painting<K> {
    fn id(&self) -> ToolId {
        self.kind.id()
    }
    fn brush(&self) -> Option<&BrushBase> {
        Some(&self.base)
    }
    fn brush_mut(&mut self) -> Option<&mut BrushBase> {
        Some(&mut self.base)
    }
    fn name(&self) -> &'static str {
        self.kind.name()
    }
    fn hint(&self) -> &'static str {
        self.kind.hint()
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Brush
    }
    fn brush_outline_size(&self, host: &dyn EditorHost) -> f32 {
        self.kind.brush_outline_size(&self.base, host)
    }

    fn deactivate(&mut self, host: &mut dyn EditorHost) {
        self.base.hover = None;
        self.base.last_stroke_end = None;
        self.base.stop_timer(host, self.kind.id());
        if self.has_pending_operation(host) {
            self.commit(host);
        }
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        self.base.pointer_down(host, input, &mut self.kind);
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let id = self.kind.id();
        self.base.pointer_move(host, input, id);
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        self.base.pointer_up(host, &mut self.kind);
        self.kind.after_pointer_up(&mut self.base, host);
    }

    fn busy_finished(&mut self, host: &mut dyn EditorHost, result: super::BusyResult) {
        self.kind.busy_finished(&mut self.base, host, result);
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, modifiers: Modifiers) -> bool {
        match self.base.key_down(host, key, modifiers) {
            Some(used) => used,
            None => base_key_down(self, host, key),
        }
    }

    fn timer_tick(&mut self, host: &mut dyn EditorHost) {
        let id = self.kind.id();
        self.base.timer_tick(host, id);
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        self.kind.draw_overlay(&self.base, host, overlay);
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        self.kind.options(&self.base, host)
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        if !self.base.set_common_option(host, id, &value) {
            self.kind.set_option(&mut self.base, host, id, &value);
        }
    }
}

/// The Brush (`BrushTool`): paints the foreground colour.
#[derive(Default)]
pub struct BrushKindBrush;

pub type BrushTool = Painting<BrushKindBrush>;

impl BrushKind for BrushKindBrush {
    fn id(&self) -> ToolId {
        ToolId::Brush
    }
    fn name(&self) -> &'static str {
        tr(s::BrushTools_BrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::BrushTools_BrushHint)
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.color = host.foreground();
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        base.brush_options(self.show_flow(), true, true, true)
    }
}

/// The Pencil (`PencilTool`): hard, aliased; Auto Erase paints the background over the foreground.
#[derive(Default)]
pub struct PencilKind {
    pub auto_erase: bool,
}

pub type PencilTool = Painting<PencilKind>;

impl PencilTool {
    pub fn pencil() -> Self {
        let base = BrushBase {
            size: 1.0,
            tip: BrushPreset { name: tr(s::Resources_HardPixel).into(), hardness: 1.0, spacing: 0.05, pressure_opacity: false, ..BrushPreset::default() },
            smoothing: 0.0,
            ..BrushBase::default()
        };
        Painting::with_base(base, PencilKind::default())
    }
}

impl BrushKind for PencilKind {
    fn id(&self) -> ToolId {
        ToolId::Pencil
    }
    fn name(&self) -> &'static str {
        tr(s::BrushTools_PencilTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::BrushTools_PencilHint)
    }
    fn show_flow(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        stroke.aliased = true;
        stroke.color = host.foreground();
        if !self.auto_erase {
            return;
        }
        // Auto Erase paints the background colour when the stroke starts on a foreground coloured pixel.
        let Some(doc) = host.document() else { return };
        let Some(layer) = doc.active_layer.and_then(|id| doc.find_layer(id)) else { return };
        let LayerContent::Raster(raster) = &layer.content else { return };
        let p = input.doc_pixel();
        let start = image_ops::get_pixel(raster.surface.pixmap(), p.x - raster.offset.x, p.y - raster.offset.y);
        if color_math::distance(start, color_math::from_color(host.foreground())) < 4 {
            stroke.color = host.background();
        }
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mut options = base.brush_options(self.show_flow(), true, true, true);
        options.push(ToolOption::check("autoerase", s::BrushTools_AutoErase, self.auto_erase));
        options
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        if let ("autoerase", OptionValue::Bool(v)) = (id, value) {
            self.auto_erase = *v;
        }
    }
}

const REPLACE_MODES: [ReplaceMode; 4] = [ReplaceMode::Hue, ReplaceMode::Saturation, ReplaceMode::Color, ReplaceMode::Luminosity];

/// Color Replacement (`ColorReplacementTool`): recolours the pixels like the one under the brush.
pub struct ColorReplacementKind {
    pub replace_mode: ReplaceMode,
    pub tolerance: i32,
    pub continuous: bool,
}

impl Default for ColorReplacementKind {
    fn default() -> Self {
        Self { replace_mode: ReplaceMode::Color, tolerance: 30, continuous: true }
    }
}

pub type ColorReplacementTool = Painting<ColorReplacementKind>;

impl ColorReplacementTool {
    pub fn color_replacement() -> Self {
        let base = BrushBase { tip: BrushPreset { hardness: 1.0, spacing: 0.25, ..BrushPreset::default() }, ..BrushBase::default() };
        Painting::with_base(base, ColorReplacementKind::default())
    }
}

impl BrushKind for ColorReplacementKind {
    fn id(&self) -> ToolId {
        ToolId::ColorReplacement
    }
    fn name(&self) -> &'static str {
        tr(s::BrushTools_ColorReplacementTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::BrushTools_ColorReplacementHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(ColorReplace::new(host.foreground(), self.replace_mode, (self.tolerance as f32 * 2.55) as i32, self.continuous)));
    }
    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        let mode_name = |m: ReplaceMode| {
            tr(match m {
                ReplaceMode::Hue => s::Enum_ReplaceMode_Hue,
                ReplaceMode::Saturation => s::Enum_ReplaceMode_Saturation,
                ReplaceMode::Color => s::Enum_ReplaceMode_Color,
                ReplaceMode::Luminosity => s::Enum_ReplaceMode_Luminosity,
            })
            .to_string()
        };
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "replacemode",
                Some(tr(s::EditorCommands_ModeColon)),
                REPLACE_MODES.iter().map(|&m| mode_name(m)).collect(),
                REPLACE_MODES.iter().position(|&m| m == self.replace_mode).unwrap(),
                100.0,
            ),
            ToolOption::combo(
                "sampling",
                Some(tr(s::BrushTools_SamplingColon)),
                vec![tr(s::Enum_Sampling_Continuous).into(), tr(s::Enum_Sampling_Once).into()],
                if self.continuous { 0 } else { 1 },
                120.0,
            ),
            ToolOption::number("tolerance", tr(s::Tools_ToleranceColon).into(), 1.0, 100.0, self.tolerance as f64, "0", Some("%".into())),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("replacemode", OptionValue::Index(i)) if *i < 4 => self.replace_mode = REPLACE_MODES[*i],
            ("sampling", OptionValue::Index(i)) if *i < 2 => self.continuous = *i == 0,
            ("tolerance", OptionValue::Number(v)) => self.tolerance = *v as i32,
            _ => {}
        }
    }
}

/// The Mixer Brush (`MixerBrushTool`): mixes a load of paint with the canvas.
pub struct MixerKind {
    pub wet: f32,
    pub load: f32,
    pub mix: f32,
    /// Kept as C# keeps it; nothing reads it.
    pub clean_after_stroke: bool,
}

impl Default for MixerKind {
    fn default() -> Self {
        Self { wet: 0.5, load: 0.5, mix: 0.5, clean_after_stroke: true }
    }
}

pub type MixerBrushTool = Painting<MixerKind>;

impl BrushKind for MixerKind {
    fn id(&self) -> ToolId {
        ToolId::MixerBrush
    }
    fn name(&self) -> &'static str {
        tr(s::BrushTools_MixerBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::BrushTools_MixerBrushHint)
    }
    fn stroke_mode(&self) -> StrokeMode {
        StrokeMode::Direct
    }
    fn supports_mask_targets(&self) -> bool {
        false
    }
    fn configure_stroke(&mut self, _base: &BrushBase, host: &mut dyn EditorHost, stroke: &mut BrushStroke, _input: &ToolInput) {
        stroke.processor = Some(Box::new(Mixer::new(host.foreground(), self.wet, self.load, self.mix, false)));
    }
    fn options(&self, base: &BrushBase, host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            base.brush_picker(),
            ToolOption::color("load", s::BrushTools_LoadColorTip, host.foreground()),
            percent("wet", s::BrushTools_WetColon, self.wet, None),
            percent("loadamount", s::BrushTools_LoadColon, self.load, None),
            percent("mix", s::BrushTools_MixColon, self.mix, None),
            percent("opacity", s::EditorCommands_OpacityColon, base.opacity, None),
            ToolOption::check("clean", s::BrushTools_CleanAfterStroke, self.clean_after_stroke),
        ]
    }
    fn set_option(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("load", OptionValue::Color(Some(c))) => host.set_foreground(*c),
            ("wet", OptionValue::Number(v)) => self.wet = (*v / 100.0) as f32,
            ("loadamount", OptionValue::Number(v)) => self.load = (*v / 100.0) as f32,
            ("mix", OptionValue::Number(v)) => self.mix = (*v / 100.0) as f32,
            ("clean", OptionValue::Bool(v)) => self.clean_after_stroke = *v,
            _ => {}
        }
    }
}

const ADJUSTMENT_KINDS: [AdjustmentKind; 5] =
    [AdjustmentKind::Exposure, AdjustmentKind::BrightnessContrast, AdjustmentKind::HueSaturation, AdjustmentKind::Vibrance, AdjustmentKind::ColorBalance];

/// The Adjustment Brush (`AdjustmentBrushTool`): paints the mask of an adjustment layer, a local adjustment.
pub struct AdjustmentBrushKind {
    pub adjustment: AdjustmentKind,
    pub amount: f32,
    pub new_layer_each_time: bool,
    added: Option<AddedLayer>,
}

/// The layer a stroke of the Adjustment Brush added, and what was active before it.
struct AddedLayer {
    layer: LayerId,
    active: Option<LayerId>,
    selected: HashSet<LayerId>,
    editing_mask: bool,
}

impl Default for AdjustmentBrushKind {
    fn default() -> Self {
        Self { adjustment: AdjustmentKind::Exposure, amount: 1.0, new_layer_each_time: false, added: None }
    }
}

pub type AdjustmentBrushTool = Painting<AdjustmentBrushKind>;

impl AdjustmentBrushKind {
    fn settings(&self) -> AdjustmentSettings {
        let mut settings = AdjustmentSettings::new(self.adjustment);
        match self.adjustment {
            AdjustmentKind::Exposure => settings.set("exposure", self.amount),
            AdjustmentKind::BrightnessContrast => settings.set("brightness", self.amount * 50.0),
            AdjustmentKind::HueSaturation => settings.set("saturation", self.amount * 40.0),
            AdjustmentKind::Vibrance => settings.set("vibrance", self.amount * 60.0),
            AdjustmentKind::ColorBalance => settings.set("midtones.cr", self.amount * 40.0),
            _ => {}
        }
        settings
    }
}

impl BrushKind for AdjustmentBrushKind {
    fn id(&self) -> ToolId {
        ToolId::AdjustmentBrush
    }
    fn name(&self) -> &'static str {
        tr(s::BrushTools_AdjustmentBrushTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::BrushTools_AdjustmentBrushHint)
    }

    fn can_start(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost, _input: &ToolInput) -> bool {
        self.added = None;
        let Some(doc) = host.document_mut() else { return false };
        let existing = doc.active_layer.filter(|&id| {
            doc.find_layer(id).is_some_and(|l| {
                l.mask.is_some() && matches!(&l.content, LayerContent::Adjustment(a) if a.settings.kind == self.adjustment)
            })
        });
        let id = match existing {
            Some(id) if !self.new_layer_each_time => id,
            _ => {
                let name = format1(tr(s::BrushTools_AdjustmentBrushLayerName), self.adjustment.name());
                let mut layer = Layer::adjustment(name, self.settings());
                layer.mask = Some(Mask::new(doc.width(), doc.height(), 0));
                let id = layer.id();
                self.added = Some(AddedLayer { layer: id, active: doc.active_layer, selected: doc.selected_layer_ids.clone(), editing_mask: doc.editing_mask });
                doc.add_layer(layer, None);
                id
            }
        };
        doc.active_layer = Some(id);
        doc.editing_mask = true;
        host.refresh_panels();
        true
    }

    fn undo_start(&mut self, host: &mut dyn EditorHost) {
        let (Some(added), Some(doc)) = (self.added.take(), host.document_mut()) else { return };
        if doc.remove_layer(added.layer).is_none() {
            return;
        }
        doc.active_layer = added.active;
        doc.selected_layer_ids = added.selected;
        doc.editing_mask = added.editing_mask;
        host.refresh_panels();
        host.invalidate_canvas(None);
    }

    fn configure_stroke(&mut self, _base: &BrushBase, _host: &mut dyn EditorHost, stroke: &mut BrushStroke, input: &ToolInput) {
        stroke.color = if input.alt() { Color::BLACK } else { Color::WHITE };
    }

    fn on_stroke_finished(&mut self, _base: &mut BrushBase, host: &mut dyn EditorHost) {
        push_history(host, tr(s::BrushTools_AdjustmentBrush));
    }

    fn options(&self, base: &BrushBase, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            base.brush_picker(),
            ToolOption::combo(
                "adjustment",
                Some(tr(s::BrushTools_AdjustmentColon)),
                ADJUSTMENT_KINDS.iter().map(|k| k.name().to_string()).collect(),
                ADJUSTMENT_KINDS.iter().position(|&k| k == self.adjustment).unwrap_or(0),
                150.0,
            ),
            ToolOption::number("amount", tr(s::BrushTools_AmountColon).into(), -3.0, 3.0, self.amount as f64, "0.00", None).with_increment(0.05),
            percent("opacity", s::EditorCommands_OpacityColon, base.opacity, None),
            percent("flow", s::Tools_FlowColon, base.flow, None),
            ToolOption::check("newlayer", s::BrushTools_NewLayerPerStroke, self.new_layer_each_time),
        ]
    }

    fn set_option(&mut self, _base: &mut BrushBase, _host: &mut dyn EditorHost, id: &str, value: &OptionValue) {
        match (id, value) {
            ("adjustment", OptionValue::Index(i)) if *i < ADJUSTMENT_KINDS.len() => self.adjustment = ADJUSTMENT_KINDS[*i],
            ("amount", OptionValue::Number(v)) => self.amount = *v as f32,
            ("newlayer", OptionValue::Bool(v)) => self.new_layer_each_time = *v,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::*;
    use crate::surface::new_pixmap;

    #[test]
    fn an_adjustment_stroke_that_paints_nothing_adds_no_layer() {
        let mut host = TestHost::new(new_pixmap(40, 30));
        let before = (host.doc.active_layer, host.doc.selected_layer_ids.clone(), host.doc.editing_mask, host.doc.all_layers().len());
        let mut tool = AdjustmentBrushTool::new(AdjustmentBrushKind::default());
        for (x, steps) in [(-500.0, 1), (20.0, 2)] {
            tool.pointer_down(&mut host, &at(x, 15.0));
            tool.pointer_up(&mut host, &at(x, 15.0));
            assert_eq!(host.doc.history().entries().len(), steps, "{x}");
            if steps == 1 {
                assert_eq!((host.doc.active_layer, host.doc.selected_layer_ids.clone(), host.doc.editing_mask, host.doc.all_layers().len()), before);
            }
        }
        assert_eq!(host.doc.all_layers().len(), before.3 + 1);
        assert!(host.doc.editing_mask);
    }
}
