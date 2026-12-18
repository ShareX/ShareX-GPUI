//! The brush engine (`Imaging/BrushEngine.cs`): one brush stroke painted onto a colour surface or a mask, with
//! spacing, size and opacity pressure, jitter and scatter, flow built up to the opacity, blend modes, locked
//! transparency and the selection; and the dab processors the retouching brushes use (blur, sharpen, smudge,
//! dodge and burn, sponge, colour replacement, background eraser, mixer).
//!
//! A [`BrushStroke`] holds the stroke's state but not its target: every call takes the target ([`StrokeTarget`]),
//! so a tool can write straight into a layer's surface ([`crate::Surface::make_mut`]) between dabs.

use tiny_skia::Pixmap;

use crate::blend::{self, LayerBlendMode};
use crate::color::{self, Color};
use crate::geometry::{Point, PointI, RectI};
use crate::imaging::color_math::{self as cm, clamp, max_nan};
use crate::imaging::dotnet_random::DotnetRandom;
use crate::imaging::filter_ops::skia_unpremultiply;
use crate::resources::{BrushPreset, BrushTipShape};
use crate::surface::{Mask, MaskData};

/// What a stroke paints (`StrokeMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeMode {
    /// Paint a colour or a sampled source; coverage builds up with the flow and is capped by the opacity.
    #[default]
    Accumulate,
    /// Each dab calls a processor that changes the target itself.
    Direct,
}

/// The surface a stroke paints into: a layer's pixels or a mask (a layer mask, a channel, the quick mask).
pub enum StrokeTarget<'a> {
    Color(&'a mut Pixmap),
    Mask(&'a mut MaskData),
}

impl StrokeTarget<'_> {
    fn size(&self) -> (i32, i32) {
        match self {
            StrokeTarget::Color(p) => (p.width() as i32, p.height() as i32),
            StrokeTarget::Mask(m) => (m.width(), m.height()),
        }
    }
}

/// What a dab processor can read of its stroke.
#[derive(Clone, Copy, Debug)]
pub struct DabInfo<'a> {
    pub size: f32,
    pub opacity: f32,
    pub lock_transparency: bool,
    /// The target's size.
    pub width: i32,
    pub height: i32,
    /// The document position of the target's top-left pixel.
    pub offset: PointI,
    /// The selection, in document coordinates.
    pub selection: Option<&'a Mask>,
}

/// A per-dab callback for tools that transform the pixels already there (`DabProcessor`). `alpha` is the dab's
/// coverage over `rect` (row by row, `rect`'s size), already times the flow, the pressure and the selection;
/// `center` is in target coordinates. The target is a colour surface.
pub trait DabProcessor {
    fn process(&mut self, stroke: &DabInfo, pixels: &mut Pixmap, rect: RectI, alpha: &[f32], center: Point);
}

/// One brush stroke (`BrushStroke`).
pub struct BrushStroke {
    width: i32,
    height: i32,
    /// The document position of the target's top-left pixel.
    pub offset: PointI,
    pub tip: BrushPreset,
    mode: StrokeMode,
    pub size: f32,
    pub opacity: f32,
    pub flow: f32,
    pub blend_mode: LayerBlendMode,
    pub lock_transparency: bool,
    /// Pencil mode: no antialiasing.
    pub aliased: bool,
    /// The paint colour (straight).
    pub color: Color,
    /// A colour per document pixel instead of `color` (premultiplied), for stamps and pattern brushes.
    pub source: Option<Box<dyn Fn(i32, i32) -> u32>>,
    /// The selection, in document coordinates (`None`: everything).
    pub selection: Option<Mask>,
    pub processor: Option<Box<dyn DabProcessor>>,
    /// A spacing in pixels instead of the tip's (0: the tip's).
    pub spacing_pixels: f32,
    dirty: RectI,
    coverage: Option<Vec<u16>>,
    base_color: Option<Vec<u32>>,
    base_mask: Option<Vec<u8>>,
    random: DotnetRandom,
    last: Option<Point>,
    last_pressure: f32,
    distance_carry: f32,
}

impl BrushStroke {
    /// A stroke onto `target`, whose top-left pixel is at `offset` in the document. In accumulate mode the target as
    /// it is now is kept, which the stroke paints over.
    pub fn new(target: &StrokeTarget, offset: PointI, tip: BrushPreset, mode: StrokeMode) -> BrushStroke {
        let (width, height) = target.size();
        let count = (width * height) as usize;
        let (mut coverage, mut base_color, mut base_mask) = (None, None, None);
        if mode == StrokeMode::Accumulate {
            coverage = Some(vec![0u16; count]);
            match target {
                StrokeTarget::Mask(m) => base_mask = Some(m.data().to_vec()),
                StrokeTarget::Color(p) => base_color = Some(p.data().chunks_exact(4).map(color::load).collect()),
            }
        }
        BrushStroke {
            width,
            height,
            offset,
            tip,
            mode,
            size: 30.0,
            opacity: 1.0,
            flow: 1.0,
            blend_mode: LayerBlendMode::Normal,
            lock_transparency: false,
            aliased: false,
            color: Color::BLACK,
            source: None,
            selection: None,
            processor: None,
            spacing_pixels: 0.0,
            dirty: RectI::EMPTY,
            coverage,
            base_color,
            base_mask,
            random: DotnetRandom::new(17),
            last: None,
            last_pressure: 1.0,
            distance_carry: 0.0,
        }
    }

    /// What the stroke paints; fixed when it starts, as the coverage and the base copy depend on it.
    pub fn mode(&self) -> StrokeMode {
        self.mode
    }

    /// Whether `target` is the size of the one the stroke started on (after an undo it may not be).
    pub fn fits(&self, target: &StrokeTarget) -> bool {
        target.size() == (self.width, self.height)
    }

    /// The area painted so far, in document coordinates (`Dirty`).
    pub fn dirty(&self) -> RectI {
        self.dirty
    }

    /// Whether a dab has painted anything (`HasPainted`).
    pub fn has_painted(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// Starts the stroke with a dab at a document point (`Begin`).
    pub fn begin(&mut self, target: &mut StrokeTarget, point: Point, pressure: f32) {
        self.last = Some(point);
        self.last_pressure = pressure;
        self.distance_carry = 0.0;
        self.dab(target, point, pressure);
    }

    /// Continues the stroke to a point, stamping dabs at the spacing (`LineTo`).
    pub fn line_to(&mut self, target: &mut StrokeTarget, point: Point, pressure: f32) {
        let Some(last) = self.last else {
            self.begin(target, point, pressure);
            return;
        };
        let distance = Point::distance(last, point);
        let spacing = if self.spacing_pixels > 0.0 {
            self.spacing_pixels
        } else {
            max_nan(0.5, self.effective_size(pressure) * max_nan(0.01, self.tip.spacing))
        };
        let mut travelled = spacing - self.distance_carry;
        while travelled <= distance {
            let t = if distance <= 0.0 { 1.0 } else { travelled / distance };
            let p = Point::new(last.x + (point.x - last.x) * t, last.y + (point.y - last.y) * t);
            self.dab(target, p, self.last_pressure + (pressure - self.last_pressure) * t);
            travelled += spacing;
        }
        self.distance_carry = distance - (travelled - spacing);
        self.last = Some(point);
        self.last_pressure = pressure;
    }

    fn effective_size(&self, pressure: f32) -> f32 {
        max_nan(1.0, self.size * if self.tip.pressure_size { max_nan(0.05, pressure) } else { 1.0 })
    }

    /// Stamps one dab centred at a document point (`Dab`).
    pub fn dab(&mut self, target: &mut StrokeTarget, point: Point, pressure: f32) {
        // Every call must hand over the target the stroke started on (or its copy).
        assert_eq!(target.size(), (self.width, self.height), "the stroke's target changed size");
        let mut size = self.effective_size(pressure);
        if self.tip.size_jitter > 0.0 {
            size *= 1.0 - self.random.next_single() * self.tip.size_jitter;
        }
        let mut center = Point::new(point.x - self.offset.x as f32, point.y - self.offset.y as f32);
        if self.tip.scatter > 0.0 {
            let angle = self.random.next_single() * std::f32::consts::PI * 2.0;
            let distance = self.random.next_single() * self.tip.scatter * size;
            center = center + Point::new(angle.cos() * distance, angle.sin() * distance);
        }
        let flow = self.flow * if self.tip.pressure_opacity { clamp(pressure, 0.05, 1.0) } else { 1.0 };

        let radius = size / 2.0;
        let rect = RectI::new(
            (center.x - radius - 1.0).floor() as i32,
            (center.y - radius - 1.0).floor() as i32,
            (center.x + radius + 1.0).ceil() as i32,
            (center.y + radius + 1.0).ceil() as i32,
        );
        let rect = RectI::intersection(rect, RectI::new(0, 0, self.width, self.height));
        // `SKRectI.IsEmpty` is only the zero rectangle: a dab that only touches the target's edge goes on with no
        // pixels, so a processor still samples and the dirty area still grows, as in C#.
        if rect.is_empty() {
            return;
        }
        let mut alpha = self.compute_dab(rect, center, size, flow);
        self.apply_selection(rect, &mut alpha);

        if self.mode == StrokeMode::Direct {
            let info = DabInfo {
                size: self.size,
                opacity: self.opacity,
                lock_transparency: self.lock_transparency,
                width: self.width,
                height: self.height,
                offset: self.offset,
                selection: self.selection.as_ref(),
            };
            if let (Some(processor), StrokeTarget::Color(pixels)) = (self.processor.as_mut(), &mut *target) {
                processor.process(&info, pixels, rect, &alpha, center);
            }
        } else {
            self.accumulate(target, rect, &alpha);
        }
        let mut document_rect = rect;
        document_rect.offset(self.offset.x, self.offset.y);
        self.dirty = if self.dirty.is_empty() { document_rect } else { RectI::union(self.dirty, document_rect) };
    }

    /// `ComputeDab`: the tip's coverage over `rect`, times `flow`.
    fn compute_dab(&self, rect: RectI, center: Point, size: f32, flow: f32) -> Vec<f32> {
        let (w, h) = (rect.width(), rect.height());
        let mut alpha = vec![0f32; (w * h) as usize];
        let radius = max_nan(0.5, size / 2.0);
        let angle = self.tip.angle * std::f32::consts::PI / 180.0;
        let (cos, sin) = (angle.cos(), angle.sin());
        let roundness = clamp(self.tip.roundness, 0.05, 1.0);
        let hardness = clamp(self.tip.hardness, 0.0, 1.0);
        let square = self.tip.shape == BrushTipShape::Square;
        let sampled = if self.tip.shape == BrushTipShape::Sampled { self.tip.sampled_tip.as_deref() } else { None };
        for y in 0..h {
            for x in 0..w {
                let px = (rect.left + x) as f32 + 0.5 - center.x;
                let py = (rect.top + y) as f32 + 0.5 - center.y;
                // Rotate into tip space and stretch by roundness. `cos` and `sin` come from the platform's maths
                // library, as in C#: on Linux glibc can round them a bit apart from the Windows CRT, which can move
                // a turned sampled tip onto the neighbouring texel at the odd pixel.
                let u = px * cos + py * sin;
                let v = (-px * sin + py * cos) / roundness;
                let value = if let Some(tip) = sampled {
                    let (tw, th) = (tip.width() as f32, tip.height() as f32);
                    let sx = (u / radius * 0.5 + 0.5) * tw;
                    let sy = (v / radius * 0.5 + 0.5) * th;
                    if sx < 0.0 || sy < 0.0 || sx >= tw || sy >= th {
                        continue;
                    }
                    // `SKBitmap.GetPixel`: the straight colour.
                    let i = ((sy as usize) * tip.width() as usize + sx as usize) * 4;
                    let c = skia_unpremultiply(color::load(&tip.data()[i..i + 4]));
                    (255.0 - (c.r as f32 + c.g as f32 + c.b as f32) / 3.0) / 255.0 * c.a as f32 / 255.0
                } else {
                    let distance = if square { max_nan(u.abs(), v.abs()) } else { (u * u + v * v).sqrt() };
                    if self.aliased {
                        let mut value = if distance <= radius { 1.0 } else { 0.0 };
                        if size <= 1.5 {
                            value = if px.abs() < 0.5 && py.abs() < 0.5 { 1.0 } else { 0.0 };
                        }
                        value
                    } else {
                        let edge = clamp(radius - distance + 0.5, 0.0, 1.0);
                        if hardness >= 0.999 {
                            edge
                        } else {
                            let d = distance / radius;
                            let value = if d >= 1.0 {
                                0.0
                            } else if d <= hardness {
                                1.0
                            } else {
                                let t = (d - hardness) / (1.0 - hardness);
                                1.0 - t * t * (3.0 - 2.0 * t)
                            };
                            // `Math.Min`: NaN wins.
                            if value.is_nan() || edge.is_nan() { f32::NAN } else { value.min(edge) }
                        }
                    }
                };
                alpha[(y * w + x) as usize] = value * flow;
            }
        }
        alpha
    }

    fn apply_selection(&self, rect: RectI, alpha: &mut [f32]) {
        let Some(selection) = &self.selection else { return };
        let w = rect.width();
        for y in 0..rect.height() {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if alpha[i] <= 0.0 {
                    continue;
                }
                alpha[i] *= selection.get(rect.left + x + self.offset.x, rect.top + y + self.offset.y) as f32 / 255.0;
            }
        }
    }

    fn accumulate(&mut self, target: &mut StrokeTarget, rect: RectI, alpha: &[f32]) {
        let tw = self.width;
        let (sr, sg, sb, sa) = (self.color.r as f32 / 255.0, self.color.g as f32 / 255.0, self.color.b as f32 / 255.0, self.color.a as f32 / 255.0);
        let coverage = self.coverage.as_mut().expect("accumulate mode");
        match target {
            StrokeTarget::Mask(mask) => {
                let target_value = if self.blend_mode == LayerBlendMode::Clear { 0.0 } else { cm::luminance(sr, sg, sb) * 255.0 };
                let base = self.base_mask.as_ref().expect("a mask stroke keeps the mask");
                let data = mask.data_mut();
                for y in rect.top..rect.bottom {
                    for x in rect.left..rect.right {
                        let a = alpha[((y - rect.top) * rect.width() + (x - rect.left)) as usize];
                        if a <= 0.0 {
                            continue;
                        }
                        let i = (y * tw + x) as usize;
                        let mut c = coverage[i] as f32 / 65535.0;
                        c += (1.0 - c) * a;
                        coverage[i] = (c * 65535.0) as u16;
                        let base_value = base[i] as f32;
                        let tv = match &self.source {
                            Some(source) => {
                                let (r, g, b, pa) = cm::unpack(source(x + self.offset.x, y + self.offset.y));
                                cm::luminance(r, g, b) * pa * 255.0
                            }
                            None => target_value,
                        };
                        data[i] = clamp(base_value + (tv - base_value) * c * self.opacity * sa, 0.0, 255.0) as u8;
                    }
                }
            }
            StrokeTarget::Color(pixmap) => {
                let base = self.base_color.as_ref().expect("a colour stroke keeps the pixels");
                let data = pixmap.data_mut();
                for y in rect.top..rect.bottom {
                    for x in rect.left..rect.right {
                        let a = alpha[((y - rect.top) * rect.width() + (x - rect.left)) as usize];
                        if a <= 0.0 {
                            continue;
                        }
                        let i = (y * tw + x) as usize;
                        let mut c = coverage[i] as f32 / 65535.0;
                        c += (1.0 - c) * a;
                        coverage[i] = (c * 65535.0) as u16;
                        let (r, g, b, pa) = match &self.source {
                            Some(source) => cm::unpack(source(x + self.offset.x, y + self.offset.y)),
                            None => (sr, sg, sb, sa),
                        };
                        let p = blend::composite_pixel(base[i], r, g, b, c * self.opacity * pa, self.blend_mode, self.lock_transparency);
                        color::store(&mut data[i * 4..i * 4 + 4], p);
                    }
                }
            }
        }
    }

    /// The stroke's coverage as a mask in target coordinates (`GetLocalCoverageMask`): above `threshold` as 255
    /// when there is a threshold, else the coverage itself.
    pub fn local_coverage_mask(&self, threshold: u8) -> Mask {
        let mut mask = Mask::new(self.width, self.height, 0);
        let Some(coverage) = &self.coverage else { return mask };
        let data = mask.make_mut().data_mut();
        for (d, &c) in data.iter_mut().zip(coverage) {
            let c = (c >> 8) as u8;
            if c > threshold {
                *d = if threshold > 0 { 255 } else { c };
            }
        }
        mask
    }

    /// The target as it was before the stroke (`CreateBaseBitmap`; colour targets in accumulate mode, else
    /// transparent).
    pub fn base_pixmap(&self) -> Pixmap {
        let mut pixmap = crate::surface::new_pixmap(self.width, self.height);
        if let Some(base) = &self.base_color {
            for (px, &p) in pixmap.data_mut().chunks_exact_mut(4).zip(base) {
                color::store(px, p);
            }
        }
        pixmap
    }

    /// Puts the pixels from before the stroke back inside an area in target coordinates (`RestoreBase`).
    pub fn restore_base(&self, target: &mut Pixmap, area: RectI) {
        let Some(base) = &self.base_color else { return };
        assert_eq!((target.width() as i32, target.height() as i32), (self.width, self.height), "the stroke's target changed size");
        let area = RectI::intersection(area, RectI::new(0, 0, self.width, self.height));
        let data = target.data_mut();
        for y in area.top..area.bottom.max(area.top) {
            for x in area.left..area.right.max(area.left) {
                let i = (y * self.width + x) as usize;
                color::store(&mut data[i * 4..i * 4 + 4], base[i]);
            }
        }
    }
}

/// A pixmap's pixel as `0xAARRGGBB`.
#[inline]
fn get(p: &Pixmap, x: i32, y: i32) -> u32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::load(&p.data()[i..i + 4])
}

#[inline]
fn put(p: &mut Pixmap, x: i32, y: i32, v: u32) {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::store(&mut p.data_mut()[i..i + 4], v);
}

/// Blur (`DabProcessors.Blur`): each pixel blended towards its 3 x 3 average.
pub struct Blur(pub f32);

impl DabProcessor for Blur {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], _center: Point) {
        let (w, h) = (s.width, s.height);
        let mut copy = vec![0u32; (rect.width() * rect.height()) as usize];
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let (mut a, mut r, mut g, mut b) = (0i64, 0i64, 0i64, 0i64);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let q = get(p, (x + dx).clamp(0, w - 1), (y + dy).clamp(0, h - 1));
                        a += (q >> 24) as i64;
                        r += ((q >> 16) & 0xFF) as i64;
                        g += ((q >> 8) & 0xFF) as i64;
                        b += (q & 0xFF) as i64;
                    }
                }
                copy[((y - rect.top) * rect.width() + x - rect.left) as usize] = ((a / 9) as u32) << 24 | ((r / 9) as u32) << 16 | ((g / 9) as u32) << 8 | (b / 9) as u32;
            }
        }
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let i = ((y - rect.top) * rect.width() + x - rect.left) as usize;
                let mut t = alpha[i] * self.0;
                if t <= 0.0 {
                    continue;
                }
                let current = get(p, x, y);
                if s.lock_transparency {
                    t *= (current >> 24) as f32 / 255.0;
                }
                put(p, x, y, cm::lerp_premul(current, copy[i], t));
            }
        }
    }
}

/// Sharpen (`DabProcessors.Sharpen`): each pixel pushed away from its 3 x 3 average, half as hard when protecting
/// detail.
pub struct Sharpen {
    pub strength: f32,
    pub protect_detail: bool,
}

impl DabProcessor for Sharpen {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], _center: Point) {
        let (w, h) = (s.width, s.height);
        let mut result = vec![0u32; (rect.width() * rect.height()) as usize];
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let i = ((y - rect.top) * rect.width() + x - rect.left) as usize;
                let t = alpha[i] * self.strength;
                let c = get(p, x, y);
                if t <= 0.0 || c >> 24 == 0 {
                    result[i] = c;
                    continue;
                }
                let (mut ar, mut ag, mut ab) = (0f32, 0f32, 0f32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nr, ng, nb, _) = cm::unpack(get(p, (x + dx).clamp(0, w - 1), (y + dy).clamp(0, h - 1)));
                        ar += nr;
                        ag += ng;
                        ab += nb;
                    }
                }
                let (mut r, mut g, mut b, a) = cm::unpack(c);
                let k = if self.protect_detail { 0.5 } else { 1.0 };
                r += (r - ar / 9.0) * t * k;
                g += (g - ag / 9.0) * t * k;
                b += (b - ab / 9.0) * t * k;
                result[i] = cm::pack_unpremul(r, g, b, a);
            }
        }
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                put(p, x, y, result[((y - rect.top) * rect.width() + x - rect.left) as usize]);
            }
        }
    }
}

/// Smudge (`DabProcessors.Smudge`): drags the colour picked up at the first dab (or the finger-painting colour)
/// along the stroke.
pub struct Smudge {
    carry: Option<Vec<u32>>,
    carry_size: i32,
    strength: f32,
    finger_color: Option<Color>,
}

impl Smudge {
    pub fn new(strength: f32, finger_painting_color: Option<Color>) -> Self {
        Self { carry: None, carry_size: 0, strength, finger_color: finger_painting_color }
    }
}

impl DabProcessor for Smudge {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], center: Point) {
        let size = s.size.ceil() as i32 + 4;
        let Some(carry) = &mut self.carry else {
            self.carry_size = size;
            let init = self.finger_color.map_or(0, cm::from_color);
            let mut carry = vec![0u32; (size * size) as usize];
            for y in 0..size {
                for x in 0..size {
                    let sx = (center.x - size as f32 / 2.0) as i32 + x;
                    let sy = (center.y - size as f32 / 2.0) as i32 + y;
                    let inside = sx >= 0 && sy >= 0 && sx < s.width && sy < s.height;
                    carry[(y * size + x) as usize] = if self.finger_color.is_some() {
                        init
                    } else if inside {
                        get(p, sx, sy)
                    } else {
                        0
                    };
                }
            }
            self.carry = Some(carry);
            return;
        };
        let cs = self.carry_size;
        let (origin_x, origin_y) = ((center.x - cs as f32 / 2.0) as i32, (center.y - cs as f32 / 2.0) as i32);
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let (cx, cy) = (x - origin_x, y - origin_y);
                if cx < 0 || cy < 0 || cx >= cs || cy >= cs {
                    continue;
                }
                let t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize] * self.strength;
                if t <= 0.0 {
                    continue;
                }
                let current = get(p, x, y);
                let carried = carry[(cy * cs + cx) as usize];
                let mut mixed = cm::lerp_premul(current, carried, t);
                if s.lock_transparency {
                    let (r, g, b, _) = cm::unpack(mixed);
                    mixed = cm::pack_unpremul(r, g, b, (current >> 24) as f32 / 255.0);
                }
                put(p, x, y, mixed);
                // The finger picks up some of the new colour.
                carry[(cy * cs + cx) as usize] = cm::lerp_premul(carried, mixed, 1.0 - self.strength);
            }
        }
    }
}

/// The tonal range Dodge and Burn work on (`ToneRange`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToneRange {
    Shadows,
    #[default]
    Midtones,
    Highlights,
}

/// Dodge (lighten) or burn (darken) in a tonal range (`DabProcessors.DodgeBurn`).
pub struct DodgeBurn {
    pub dodge: bool,
    pub range: ToneRange,
    pub exposure: f32,
    pub protect_tones: bool,
}

impl DabProcessor for DodgeBurn {
    fn process(&mut self, _s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], _center: Point) {
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize] * self.exposure;
                if t <= 0.0 {
                    continue;
                }
                let c = get(p, x, y);
                if c >> 24 == 0 {
                    continue;
                }
                let (mut r, mut g, mut b, a) = cm::unpack(c);
                let l = cm::luminance(r, g, b);
                let weight = match self.range {
                    ToneRange::Shadows => clamp(1.0 - l * 2.0, 0.0, 1.0),
                    ToneRange::Highlights => clamp(l * 2.0 - 1.0, 0.0, 1.0),
                    ToneRange::Midtones => 1.0 - (l - 0.5).abs() * 2.0,
                };
                let k = t * weight * 0.25;
                if self.dodge {
                    r += (1.0 - r) * k;
                    g += (1.0 - g) * k;
                    b += (1.0 - b) * k;
                } else {
                    r -= r * k;
                    g -= g * k;
                    b -= b * k;
                }
                if self.protect_tones {
                    // Keep the original saturation to avoid hue shifts.
                    let (nh, _, nl) = cm::rgb_to_hsl(r, g, b);
                    let (or, og, ob) = cm::unpack3(c);
                    let (_, os, _) = cm::rgb_to_hsl(or, og, ob);
                    (r, g, b) = cm::hsl_to_rgb(nh, os, nl);
                }
                put(p, x, y, cm::pack_unpremul(r, g, b, a));
            }
        }
    }
}

/// Sponge (`DabProcessors.Sponge`): saturates or desaturates, by the saturation already there with vibrance.
pub struct Sponge {
    pub saturate: bool,
    pub flow: f32,
    pub vibrance: bool,
}

impl DabProcessor for Sponge {
    fn process(&mut self, _s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], _center: Point) {
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let mut t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize] * self.flow * 0.2;
                if t <= 0.0 {
                    continue;
                }
                let c = get(p, x, y);
                if c >> 24 == 0 {
                    continue;
                }
                let (r, g, b, a) = cm::unpack(c);
                let (h, mut sat, l) = cm::rgb_to_hsl(r, g, b);
                if self.vibrance {
                    t *= if self.saturate { 1.0 - sat } else { sat };
                }
                sat = if self.saturate { sat + (1.0 - sat) * t } else { sat * (1.0 - t) };
                let (r, g, b) = cm::hsl_to_rgb(h, sat, l);
                put(p, x, y, cm::pack_unpremul(r, g, b, a));
            }
        }
    }
}

/// What Color Replacement replaces (`ReplaceMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReplaceMode {
    Hue,
    Saturation,
    #[default]
    Color,
    Luminosity,
}

/// Color Replacement (`DabProcessors.ColorReplace`): recolours the pixels close to the colour sampled under the
/// brush, once or at every dab.
pub struct ColorReplace {
    color: Color,
    mode: ReplaceMode,
    tolerance: i32,
    sample_continuous: bool,
    sample: Option<u32>,
}

impl ColorReplace {
    pub fn new(color: Color, mode: ReplaceMode, tolerance: i32, sample_continuous: bool) -> Self {
        Self { color, mode, tolerance, sample_continuous, sample: None }
    }
}

impl DabProcessor for ColorReplace {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], center: Point) {
        let cx = (center.x as i32).clamp(0, s.width - 1);
        let cy = (center.y as i32).clamp(0, s.height - 1);
        if self.sample.is_none() || self.sample_continuous {
            self.sample = Some(get(p, cx, cy));
        }
        let sample = self.sample.unwrap();
        let (th, ts, tl) = cm::rgb_to_hsl(self.color.r as f32 / 255.0, self.color.g as f32 / 255.0, self.color.b as f32 / 255.0);
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let mut t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize];
                if t <= 0.0 {
                    continue;
                }
                let c = get(p, x, y);
                let d = cm::distance(c, sample);
                if d > self.tolerance {
                    continue;
                }
                t *= clamp(1.0 - d as f32 / self.tolerance.max(1) as f32 * 0.5, 0.0, 1.0);
                let (r, g, b, a) = cm::unpack(c);
                let (mut h, mut sat, mut l) = cm::rgb_to_hsl(r, g, b);
                match self.mode {
                    ReplaceMode::Hue => h = th,
                    ReplaceMode::Saturation => sat = ts,
                    ReplaceMode::Luminosity => l = tl,
                    ReplaceMode::Color => {
                        h = th;
                        sat = ts;
                    }
                }
                let (nr, ng, nb) = cm::hsl_to_rgb(h, sat, l);
                put(p, x, y, cm::pack_unpremul(r + (nr - r) * t, g + (ng - g) * t, b + (nb - b) * t, a));
            }
        }
    }
}

/// Background Eraser (`DabProcessors.BackgroundEraser`): erases the pixels close to the colour under the brush's
/// hot spot (sampled once, at every dab, or fixed), all of them under the dab or those connected to the hot spot,
/// sparing a protected colour.
pub struct BackgroundEraser {
    tolerance: i32,
    continuous: bool,
    contiguous: bool,
    protect: Option<Color>,
    fixed_sample: Option<Color>,
    sample: Option<u32>,
}

impl BackgroundEraser {
    pub fn new(tolerance: i32, continuous: bool, contiguous: bool, protect_color: Option<Color>, fixed_sample: Option<Color>) -> Self {
        Self { tolerance, continuous, contiguous, protect: protect_color, fixed_sample, sample: None }
    }
}

impl DabProcessor for BackgroundEraser {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], center: Point) {
        let cx = (center.x as i32).clamp(0, s.width - 1);
        let cy = (center.y as i32).clamp(0, s.height - 1);
        if let Some(fixed) = self.fixed_sample {
            self.sample = Some(cm::from_color(fixed));
        } else if self.sample.is_none() || self.continuous {
            self.sample = Some(get(p, cx, cy));
        }
        let sample = self.sample.unwrap();
        if sample >> 24 == 0 {
            return;
        }
        let protect = self.protect.map(cm::from_color);
        let w = rect.width();
        let tolerance = self.tolerance;
        let similar = |p: &Pixmap, x: i32, y: i32| {
            let c = get(p, x, y);
            if c >> 24 == 0 {
                return false;
            }
            if protect.is_some_and(|pc| cm::distance(c, pc) <= 8) {
                return false;
            }
            cm::distance(c, sample) <= tolerance
        };
        let mut erase = vec![false; (w * rect.height()) as usize];
        if self.contiguous {
            let mut stack = Vec::new();
            let mut visited = vec![false; erase.len()];
            if cx >= rect.left && cy >= rect.top && cx < rect.right && cy < rect.bottom {
                stack.push((cx, cy));
            }
            while let Some((x, y)) = stack.pop() {
                if x < rect.left || y < rect.top || x >= rect.right || y >= rect.bottom {
                    continue;
                }
                let i = ((y - rect.top) * w + x - rect.left) as usize;
                if visited[i] {
                    continue;
                }
                visited[i] = true;
                if alpha[i] <= 0.0 || !similar(p, x, y) {
                    continue;
                }
                erase[i] = true;
                stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
            }
        } else {
            for y in rect.top..rect.bottom {
                for x in rect.left..rect.right {
                    erase[((y - rect.top) * w + x - rect.left) as usize] = similar(p, x, y);
                }
            }
        }
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let i = ((y - rect.top) * w + x - rect.left) as usize;
                if erase[i] {
                    let keep = ((1.0 - clamp(alpha[i], 0.0, 1.0)) * 255.0) as i32;
                    let v = cm::scale_pixel(get(p, x, y), keep);
                    put(p, x, y, v);
                }
            }
        }
    }
}

/// The Mixer brush (`DabProcessors.Mixer`): a paint reservoir mixed with the canvas colour under each dab.
pub struct Mixer {
    r: f32,
    g: f32,
    b: f32,
    wet: f32,
    load: f32,
    mix: f32,
    reservoir: f32,
    /// Kept as C# keeps it; the brush reads the target layer either way.
    pub sample_all_layers: bool,
}

impl Mixer {
    pub fn new(load: Color, wet: f32, load_amount: f32, mix: f32, sample_all: bool) -> Self {
        Self {
            r: load.r as f32 / 255.0,
            g: load.g as f32 / 255.0,
            b: load.b as f32 / 255.0,
            wet,
            load: load_amount,
            mix,
            reservoir: 1.0,
            sample_all_layers: sample_all,
        }
    }
}

impl DabProcessor for Mixer {
    fn process(&mut self, s: &DabInfo, p: &mut Pixmap, rect: RectI, alpha: &[f32], _center: Point) {
        // The average canvas colour under the dab.
        let (mut cr, mut cg, mut cb, mut weight) = (0f32, 0f32, 0f32, 0f32);
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize];
                if t <= 0.0 {
                    continue;
                }
                let (r, g, b, a) = cm::unpack(get(p, x, y));
                let wv = t * a;
                cr += r * wv;
                cg += g * wv;
                cb += b * wv;
                weight += wv;
            }
        }
        if weight > 0.0 {
            cr /= weight;
            cg /= weight;
            cb /= weight;
            let m = self.mix * self.wet;
            self.r += (cr - self.r) * m;
            self.g += (cg - self.g) * m;
            self.b += (cb - self.b) * m;
        }
        self.reservoir = max_nan(0.0, self.reservoir - (1.0 - self.load) * 0.02);
        let strength = max_nan(0.15, self.reservoir);
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let t = alpha[((y - rect.top) * rect.width() + x - rect.left) as usize] * strength;
                if t <= 0.0 {
                    continue;
                }
                let v = blend::composite_pixel(get(p, x, y), self.r, self.g, self.b, t * s.opacity, LayerBlendMode::Normal, s.lock_transparency);
                put(p, x, y, v);
            }
        }
    }
}
