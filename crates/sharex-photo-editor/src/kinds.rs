//! Fill, frame, smart object and adjustment layers (`Core/FillLayer.cs`, `FrameLayer.cs`, `SmartObjectLayer.cs`,
//! `AdjustmentLayer.cs`).

use tiny_skia::{FilterQuality, Paint, Pattern, Pixmap, PathBuilder, SpreadMode, Stroke, Transform};

use crate::adjustment::AdjustmentSettings;
use crate::color::Color;
use crate::geometry::{Matrix, Point, Rect};
use crate::resources::{FOREGROUND_TO_BACKGROUND, GradientDefinition, PatternDefinition};
use crate::shape::paint;
use crate::surface::Surface;

/// What a fill layer fills with (`FillKind`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillKind {
    #[default]
    SolidColor,
    Gradient,
    Pattern,
}

impl FillKind {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [FillKind; 3] = [FillKind::SolidColor, FillKind::Gradient, FillKind::Pattern];

    pub fn id(self) -> &'static str {
        match self {
            FillKind::SolidColor => "SolidColor",
            FillKind::Gradient => "Gradient",
            FillKind::Pattern => "Pattern",
        }
    }

    pub fn from_id(id: &str) -> Option<FillKind> {
        [FillKind::SolidColor, FillKind::Gradient, FillKind::Pattern].into_iter().find(|k| k.id() == id)
    }
}

/// A fill layer's content (`FillLayer`): a color, gradient or pattern over the whole document.
#[derive(Clone, Debug)]
pub struct FillContent {
    pub fill_kind: FillKind,
    pub color: Color,
    pub gradient: GradientDefinition,
    pub pattern: Option<PatternDefinition>,
    pub pattern_scale: f32,
}

impl Default for FillContent {
    fn default() -> Self {
        Self {
            fill_kind: FillKind::SolidColor,
            color: Color::rgb(0x80, 0x80, 0x80),
            gradient: GradientDefinition::two_color(Color::BLACK, Color::WHITE, FOREGROUND_TO_BACKGROUND),
            pattern: None,
            pattern_scale: 1.0,
        }
    }
}

impl FillContent {
    /// Fills the document rectangle, moved by `offset` (`RenderContent`). A pattern fill without a pattern draws
    /// with the paint's default color, opaque black, as C#'s does.
    pub fn render(&self, target: &mut Pixmap, document_width: i32, document_height: i32, offset: Transform) {
        let area = Rect::new(0.0, 0.0, document_width as f32, document_height as f32);
        let Some(rect) = tiny_skia::Rect::from_ltrb(area.left, area.top, area.right, area.bottom) else { return };
        match (self.fill_kind, &self.pattern) {
            (FillKind::Gradient, _) => {
                let (start, end) = self.gradient.endpoints(area);
                self.gradient.fill(target, area, start, end, offset);
            }
            (FillKind::Pattern, Some(pattern)) => {
                let _ = rect;
                pattern_fill(target, &pattern.tile, self.pattern_scale, document_width, document_height, offset);
            }
            (FillKind::Pattern, None) => {
                let mut black = paint(Color::BLACK);
                black.anti_alias = false;
                target.fill_rect(rect, &black, offset, None);
            }
            (FillKind::SolidColor, _) => {
                // Skia fills the rectangle with the color premultiplied as `SkAlphaMul(c, a + 1)`, `(c * (a + 1)) >> 8`
                // (measured: 90 at alpha 180 is 63, 200 at alpha 200 is 157); the content starts transparent, so
                // Source Over leaves exactly that.
                let _ = rect;
                let c = self.color;
                let t = |v: u8| (v as u32 * (c.a as u32 + 1)) >> 8;
                let p = ((c.a as u32) << 24) | (t(c.r) << 16) | (t(c.g) << 8) | t(c.b);
                let (w, h) = (target.width() as i32, target.height() as i32);
                let (x0, y0) = ((offset.tx as i32).max(0), (offset.ty as i32).max(0));
                let (x1, y1) = ((document_width + offset.tx as i32).min(w), (document_height + offset.ty as i32).min(h));
                let data = target.data_mut();
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = (y as usize * w as usize + x as usize) * 4;
                        crate::color::store(&mut data[i..i + 4], p);
                    }
                }
            }
        }
    }
}

/// A frame layer's content (`FrameLayer`): placed pixels cropped to a rectangle or ellipse, with an outline.
#[derive(Clone, Debug)]
pub struct FrameContent {
    pub frame: Rect,
    pub ellipse: bool,
    pub content: Option<Surface>,
    /// Where the content is placed, in document coordinates.
    pub content_rect: Rect,
    pub stroke_color: Color,
    pub stroke_width: f32,
}

impl FrameContent {
    pub fn new(frame: Rect, ellipse: bool) -> Self {
        Self { frame, ellipse, content: None, content_rect: Rect::EMPTY, stroke_color: Color::TRANSPARENT, stroke_width: 0.0 }
    }

    /// Places pixels so they cover the frame, centered (`PlaceContent`).
    pub fn place_content(&mut self, content: Surface) {
        let scale = (self.frame.width() / content.width() as f32).max(self.frame.height() / content.height() as f32);
        let (w, h) = (content.width() as f32 * scale, content.height() as f32 * scale);
        self.content_rect = Rect::from_xywh(self.frame.mid_x() - w / 2.0, self.frame.mid_y() - h / 2.0, w, h);
        self.content = Some(content);
    }

    /// The frame's outline (`GetFramePath`).
    pub fn frame_path(&self) -> Option<tiny_skia::Path> {
        let r = tiny_skia::Rect::from_ltrb(self.frame.left, self.frame.top, self.frame.right, self.frame.bottom)?;
        if self.ellipse { PathBuilder::from_oval(r) } else { Some(PathBuilder::from_rect(r)) }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.frame.offset(dx, dy);
        self.content_rect.offset(dx, dy);
    }

    /// Draws the content clipped to the frame with antialiasing, then the outline (`RenderContent`). The content is
    /// resampled with tiny-skia's bicubic filter where C# uses Skia's Mitchell cubic.
    pub fn render(&self, target: &mut Pixmap, offset: Transform) {
        let Some(path) = self.frame_path() else { return };
        if let Some(content) = &self.content {
            let mut clip = tiny_skia::Mask::new(target.width(), target.height()).expect("mask size");
            clip.fill_path(&path, tiny_skia::FillRule::Winding, true, offset);
            let (sx, sy) = (self.content_rect.width() / content.width() as f32, self.content_rect.height() / content.height() as f32);
            if sx == 1.0 && sy == 1.0 {
                // Unscaled: tiny-skia would sample with nearest neighbour, Skia keeps the cubic.
                let m = Matrix::translation(self.content_rect.left + offset.tx, self.content_rect.top + offset.ty);
                crate::sample::draw_image(target, content.pixmap(), &m, Some(&clip), false);
                return self.render_outline(target, &path, offset);
            }
            let place = Transform::from_row(sx, 0.0, 0.0, sy, self.content_rect.left, self.content_rect.top);
            let shader = Pattern::new(content.pixmap().as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, 1.0, place);
            let paint = Paint { shader, anti_alias: false, ..Paint::default() };
            if let Some(r) = tiny_skia::Rect::from_ltrb(self.content_rect.left, self.content_rect.top, self.content_rect.right, self.content_rect.bottom) {
                target.fill_rect(r, &paint, offset, Some(&clip));
            }
        }
        self.render_outline(target, &path, offset);
    }

    fn render_outline(&self, target: &mut Pixmap, path: &tiny_skia::Path, offset: Transform) {
        if self.stroke_width > 0.0 && self.stroke_color.a > 0 {
            let stroke = Stroke { width: self.stroke_width, ..Stroke::default() };
            target.stroke_path(path, &paint(self.stroke_color), &stroke, offset, None);
        }
    }
}

/// A repeating tile scaled by `scale` with Source Over, as Skia's legacy bitmap sampler picks texels for a scaled,
/// repeating, nearest-neighbour image shader (`SkBitmapProcState`'s `nofilter_scale` with `repeat`): the inverse
/// matrix in floats, divided by the tile size so a tile spans 0..1, each span's first pixel center mapped and moved
/// down by 1/65536 ("our rasterizer biases upward"), then stepped in 32.32 fixed point, the 16.16 fraction times the
/// tile size picking the texel. A zero or non-finite scale has no shader, so C# fills with the paint's opaque black.
fn pattern_fill(target: &mut Pixmap, tile: &Pixmap, scale: f32, document_width: i32, document_height: i32, offset: Transform) {
    let (w, h) = (target.width() as i32, target.height() as i32);
    let (ox, oy) = (offset.tx as i32, offset.ty as i32);
    let (x0, x1, y0, y1) = (ox.max(0), (document_width + ox).min(w), oy.max(0), (document_height + oy).min(h));
    let data = target.data_mut();
    let inv = 1.0f32 / scale;
    if !scale.is_finite() || !inv.is_finite() || scale == 0.0 {
        for y in y0..y1 {
            for x in x0..x1 {
                let d = (y as usize * w as usize + x as usize) * 4;
                data[d..d + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        return;
    }
    let (tw, th) = (tile.width() as i32, tile.height() as i32);
    if tw == 1 || th == 1 {
        return pattern_fill_float(data, w, tile, inv, (x0, x1, y0, y1), (ox, oy));
    }
    let (sx, sy) = (inv * (1.0f32 / tw as f32), inv * (1.0f32 / th as f32));
    let (tx, ty) = ((-(ox as f32) * inv) * (1.0f32 / tw as f32), (-(oy as f32) * inv) * (1.0f32 / th as f32));
    let fractional = |v: f32| (v as f64 * 4294967296.0) as i64;
    const BIAS: i64 = 1 << 16;
    // The pixels `SkBitmapProcShader` maps per buffer for a scaled, unfiltered image.
    const SPAN: i32 = 254;
    let texel = |fixed: i64, n: i32| ((((fixed as i32) & 0xFFFF) as u32 * n as u32) >> 16) as i32;
    let dx = fractional(sx);
    let src = tile.data();
    for y in y0..y1 {
        let fy = fractional((y as f32 + 0.5) * sy + ty).wrapping_sub(BIAS);
        let ly = texel(fy >> 16, th);
        let mut fx = 0i64;
        for x in x0..x1 {
            // Skia's shader context maps the first pixel of every buffer's worth of the span again.
            if (x - x0) % SPAN == 0 {
                fx = fractional((x as f32 + 0.5) * sx + tx).wrapping_sub(BIAS);
            }
            let lx = texel(fx >> 16, tw);
            fx = fx.wrapping_add(dx);
            let s = (ly as usize * tw as usize + lx as usize) * 4;
            let d = (y as usize * w as usize + x as usize) * 4;
            let (sp, dp) = (crate::color::load(&src[s..s + 4]), crate::color::load(&data[d..d + 4]));
            let sa = sp >> 24;
            let out = if sa == 255 {
                sp
            } else {
                // Source Over of premultiplied pixels, as the sprite blitter does it.
                let k = 256 - sa;
                let ch = |sh: u32| ((sp >> sh) & 0xFF) + ((((dp >> sh) & 0xFF) * k) >> 8);
                (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
            };
            crate::color::store(&mut data[d..d + 4], out);
        }
    }
}

/// A tile with a one-pixel axis goes through Skia's raster pipeline instead: each pixel center mapped in floats, wrapped
/// with `x - floor(x / n) * n`, truncated.
fn pattern_fill_float(data: &mut [u8], w: i32, tile: &Pixmap, inv: f32, (x0, x1, y0, y1): (i32, i32, i32, i32), (ox, oy): (i32, i32)) {
    let (tw, th) = (tile.width() as i32, tile.height() as i32);
    let wrap = |v: f32, n: i32| {
        let n = n as f32;
        ((v - (v * (1.0 / n)).floor() * n) as i32).clamp(0, n as i32 - 1)
    };
    let src = tile.data();
    for y in y0..y1 {
        let ly = wrap(((y - oy) as f32 + 0.5) * inv, th);
        for x in x0..x1 {
            let lx = wrap(((x - ox) as f32 + 0.5) * inv, tw);
            let s = (ly as usize * tw as usize + lx as usize) * 4;
            let d = (y as usize * w as usize + x as usize) * 4;
            let (sp, dp) = (crate::color::load(&src[s..s + 4]), crate::color::load(&data[d..d + 4]));
            let k = 256 - (sp >> 24);
            let ch = |sh: u32| ((sp >> sh) & 0xFF) + ((((dp >> sh) & 0xFF) * k) >> 8);
            crate::color::store(&mut data[d..d + 4], (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0));
        }
    }
}

/// The parameters a smart filter is rebuilt from when a project is opened (`SmartFilterRecipe`).
#[derive(Clone, Debug, PartialEq)]
pub struct SmartFilterRecipe {
    pub kind: String,
    pub id: String,
    pub values: Option<Vec<(String, f32)>>,
    pub seed: i32,
    pub foreground: Color,
    pub background: Color,
    pub adjustment: Option<AdjustmentSettings>,
    pub library: Option<Vec<(String, String)>>,
}

impl Default for SmartFilterRecipe {
    fn default() -> Self {
        Self {
            kind: String::new(),
            id: String::new(),
            values: None,
            seed: 0,
            foreground: Color::BLACK,
            background: Color::WHITE,
            adjustment: None,
            library: None,
        }
    }
}

/// A filter stored on a smart object (`SmartFilter`). [`crate::imaging::smart_filters`] makes, restores and runs
/// them from their recipes.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartFilter {
    pub name: String,
    pub key: String,
    pub enabled: bool,
    pub recipe: Option<SmartFilterRecipe>,
}

/// A smart object's content (`SmartObjectLayer`): source pixels drawn through a transform, after its filters.
#[derive(Clone, Debug)]
pub struct SmartObjectContent {
    pub source: Surface,
    pub transform: Matrix,
    pub filters: Vec<SmartFilter>,
    filtered: FilteredSource,
}

/// The source with the filters applied, kept until the source or the filters change (C# `_filtered` and
/// `_filterKey`): the filters it was made with, and a weak reference to the source, which also keeps the source's
/// address from being reused. A copy of the content starts without it.
#[derive(Default)]
struct FilteredSource(std::sync::Mutex<Option<CachedFilter>>);

struct CachedFilter {
    filters: Vec<SmartFilter>,
    source: std::sync::Weak<Pixmap>,
    result: Surface,
}

impl Clone for FilteredSource {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for FilteredSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FilteredSource")
    }
}

impl SmartObjectContent {
    pub fn new(source: Surface) -> Self {
        Self { source, transform: Matrix::IDENTITY, filters: Vec::new(), filtered: FilteredSource::default() }
    /// Takes over the filtered source of `old`, which this is a changed copy of, so moving a smart object doesn't run its
    /// filters again. It is used only while the filters and the source are the ones it was made from.
    pub(crate) fn adopt_filtered(&mut self, old: &mut Self) {
        std::mem::swap(&mut self.filtered, &mut old.filtered);
    }

    }

    /// The source with its enabled filters applied in order (`GetFilteredSource`); the source itself without
    /// filters.
    pub fn filtered_source(&self) -> Surface {
        if self.filters.is_empty() {
            return self.source.clone();
        }
        // The filters' whole state and the source's identity, where C# keys on the filter keys and the source. A
        // lookup table's data compares by pointer first, so the comparison stays cheap.
        let mut cache = self.filtered.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = cache.as_ref()
            && self.source.is(&cached.source)
            && cached.filters == self.filters
        {
            return cached.result.clone();
        }
        let result = Surface::from_pixmap(crate::imaging::smart_filters::apply_all(&self.filters, self.source.pixmap()));
        *cache = Some(CachedFilter { filters: self.filters.clone(), source: self.source.downgrade(), result: result.clone() });
        result
    }

    /// The source's corners through the transform (`GetCorners`).
    pub fn corners(&self) -> [Point; 4] {
        let (w, h) = (self.source.width() as f32, self.source.height() as f32);
        [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)].map(|p| self.transform.map_point(p))
    }

    pub fn content_bounds(&self) -> Rect {
        self.transform.map_rect(Rect::from_xywh(0.0, 0.0, self.source.width() as f32, self.source.height() as f32))
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.transform = self.transform.post_concat(&Matrix::translation(dx, dy));
    }

    /// Draws the source through the transform with antialiased edges (`RenderContent`: `DrawImage` with the render
    /// context's Mitchell cubic and an antialiased paint), through the resampler, which draws as Skia does.
    pub fn render(&self, target: &mut Pixmap, offset: Transform) {
        let source = self.filtered_source();
        let offset = Matrix::new([offset.sx, offset.kx, offset.tx, offset.ky, offset.sy, offset.ty, 0.0, 0.0, 1.0]);
        let full_matrix = Matrix::concat(&offset, &self.transform);
        crate::resample::draw_image(target, source.pixmap(), &full_matrix, crate::resample::Sampling::MITCHELL, true);
    }
}

/// An adjustment layer's content (`AdjustmentLayer`).
#[derive(Clone, Debug, PartialEq)]
pub struct AdjustmentContent {
    pub settings: AdjustmentSettings,
}
