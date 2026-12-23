//! CPU rendering of annotations with tiny-skia.
//!
//! The same code renders the live editor view (a viewport of the image at the current zoom) and exports
//! (the whole image at 1:1), so what the user sees is what gets saved. On screen, large image fills run on the render
//! thread pool, which can put a scaled image a level apart in a few pixels; exports are drawn in one piece.

pub mod emoji;
pub mod background;
pub mod effects;
pub mod scan;
pub mod shapes;
pub mod sk_canvas;
pub mod sk_path;
pub mod sk_shader;
pub mod sk_stroke;
mod sys;
pub mod text;

use effects::{blur_reach, crop, gaussian_blur, highlight, pixelate, pixelate_bounds, pixmap_from_rgba, radius_to_sigma};
use image::RgbaImage;
use sharex_annotate::{Annotation, Document, IntRect, Kind, Point, Rect, Rgba8, TextMeasure};
use shapes::{outline, region_path, step_path, Figure};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::{
    Color, FillRule, FilterQuality, Mask, Paint, Path, Pattern, Pixmap, SpreadMode, Transform,
};
use uuid::Uuid;

/// A tiny-skia color of a straight color.
pub(crate) fn color(c: Rgba8) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

/// Antialiased paint of one straight color.
pub(crate) fn solid(c: Rgba8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c));
    p.anti_alias = true;
    p
}

/// Text measurement backed by the shared text engine, for the editor's step radius.
pub struct EngineMeasure;

impl TextMeasure for EngineMeasure {
    fn measure(&self, text: &str, font_size: f32, bold: bool) -> (f32, f32) {
        let mut engine = text::engine().lock().unwrap_or_else(|e| e.into_inner());
        engine.measure(&text::TextSpec { text, family: text::DEFAULT_FAMILY, size: font_size, bold, italic: false })
    }

    fn measure_styled(&self, text: &str, style: &sharex_annotate::TextStyle) -> (f32, f32) {
        text::engine().lock().unwrap_or_else(|e| e.into_inner()).measure(&text_spec(text, style))
    }
}

/// Caches derived from the source image, reused across frames.
#[derive(Default)]
pub struct Renderer {
    source: Option<(ImageKey, Arc<Pixmap>)>,
    blurred: HashMap<u32, Arc<Pixmap>>,
    regions: HashMap<(Uuid, u64), Arc<(Pixmap, IntRect)>>,
    /// Pixmaps of image annotations, by image identity.
    images: HashMap<ImageKey, Arc<Pixmap>>,
    /// Emoji stickers, by code points and drawn size in device pixels.
    emoji: HashMap<EmojiKey, Arc<Pixmap>>,
    /// The annotation being drawn, moved or resized: its effect is drawn from a whole-image copy.
    interacting: Option<Uuid>,
    /// Whole-image effect copies for dragging (`CreateInteractionCacheBitmap`), newest last.
    interaction: Vec<(EffectKey, Arc<Pixmap>)>,
    /// Drawing for an export (`flatten`): every fill in one piece. On screen, large image fills run in bands on the
    /// render thread pool, which can put a scaled image a level apart in a few pixels.
    exact: bool,
    /// Text laid out as glyph outlines, newest last, so text that is only moved, recolored or scrolled is not laid out
    /// again.
    outlines: Vec<(OutlineKey, Arc<text::TextOutline>)>,
    /// Strokes made into paths to fill, newest last, by the path, the stroke and the transform's scale and rotation, so
    /// a shape or text drawn again while the view scrolls isn't stroked again.
    strokes: Vec<(StrokeKey, Arc<StrokeOutline>)>,
}

/// What a [`StrokeOutline`] depends on: the path, the stroke and the transform's `[sx, kx, ky, sy]`.
struct StrokeKey {
    path: Path,
    stroke: tiny_skia::Stroke,
    linear: [u32; 4],
}

/// How many stroke outlines are kept.
const STROKES: usize = 32;

/// What a text outline depends on.
#[derive(Clone, PartialEq)]
struct OutlineKey {
    text: String,
    family: String,
    /// Font size and wrap width bits.
    size: u32,
    max_width: Option<u32>,
    bold: bool,
    italic: bool,
    align: text::LineAlign,
}

/// How many text outlines are kept.
const OUTLINES: usize = 64;

/// The settings that make an effect's whole-image copy (`GetInteractionCacheKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectKey {
    Blur(u32),
    Pixelate(u32),
    Highlight(Rgba8),
    /// Everything outside the spotlights: the image blurred by `blur` (x100) and darkened by `darken`.
    SpotlightOutside { blur: u32, darken: u8 },
}

impl EffectKey {
    /// The key of an effect annotation that can be drawn from a whole-image copy.
    pub fn of(a: &Annotation) -> Option<Self> {
        match a.kind {
            Kind::Blur { amount, .. } => Some(Self::Blur((amount.max(0.0) * 100.0) as u32)),
            Kind::Pixelate { amount, .. } => Some(Self::Pixelate((amount.max(1.0) * 100.0) as u32)),
            Kind::Highlight => Some(Self::Highlight(a.fill_color)),
            _ => None,
        }
    }
}

/// How many whole-image effect copies are kept: each is as large as the image.
const INTERACTION_COPIES: usize = 3;

/// The whole image with the effect `key` applied, as drawn while the effect is dragged (`CreateInteractionCacheBitmap`).
/// A spotlight's surroundings start from `blurred`, the image already blurred by its blur, when given. It holds no
/// renderer, so it can be made on another thread.
pub fn effect_copy(source: &Pixmap, key: EffectKey, blurred: Option<&Pixmap>) -> Pixmap {
    match key {
        EffectKey::Blur(sigma) => gaussian_blur(source, sigma as f32 / 100.0),
        EffectKey::Pixelate(amount) => pixelate(source, amount as f32 / 100.0),
        EffectKey::Highlight(color) => highlight(source, color),
        EffectKey::SpotlightOutside { blur, darken } => {
            let mut p = match blurred {
                Some(b) => b.clone(),
                None if blur > 0 => gaussian_blur(source, blur as f32 / 100.0),
                None => source.clone(),
            };
            p.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, p.width() as f32, p.height() as f32).unwrap(), &solid(Rgba8::BLACK.with_alpha(darken)), Transform::identity(), None);
            p
        }
    }
}

/// The key of a whole-image blur by `sigma`: the spotlight's `blur` (x100) it came from. Rounded, as `blur / 100`
/// times 100 can land just under it, and truncating gave two strengths one key.
fn blur_key(sigma: f32) -> u32 {
    (sigma * 100.0).round() as u32
}

/// Where and how to draw.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Image pixels to device pixels.
    pub transform: Transform,
    /// Uniform scale of `transform` (zoom times display scale), for text and pens.
    pub scale: f32,
}

impl View {
    pub fn identity() -> Self {
        Self { transform: Transform::identity(), scale: 1.0 }
    }

    /// Image point (`origin`) at device (0, 0), then scaled.
    pub fn new(scale: f32, origin_x: f32, origin_y: f32) -> Self {
        Self { transform: Transform::from_row(scale, 0.0, 0.0, scale, -origin_x * scale, -origin_y * scale), scale }
    }
}

/// Which `Arc<RgbaImage>` a cache was made from, compared by address. It holds a `Weak`, which keeps the allocation,
/// so another image can't be given the same address while the key lives: a key made from a bare address could match an
/// image allocated where a freed one was, and the cache would hand out the freed image's pixels.
#[derive(Clone, Debug, Default)]
pub struct ImageKey(std::sync::Weak<RgbaImage>);

impl ImageKey {
    pub fn of(image: &Arc<RgbaImage>) -> Self {
        Self(Arc::downgrade(image))
    }
}

impl PartialEq for ImageKey {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0.as_ptr(), other.0.as_ptr())
    }
}

impl Eq for ImageKey {}

impl std::hash::Hash for ImageKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0.as_ptr(), state);
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The source image as a premultiplied pixmap, cached while the image is unchanged.
    pub fn source(&mut self, image: &Arc<RgbaImage>) -> Arc<Pixmap> {
        let key = ImageKey::of(image);
        if let Some((k, p)) = &self.source {
            if *k == key {
                return p.clone();
            }
        }
        let pixmap = Arc::new(
            pixmap_from_rgba(image.width().max(1), image.height().max(1), image.as_raw())
                .unwrap_or_else(|| Pixmap::new(1, 1).unwrap()),
        );
        self.source = Some((key, pixmap.clone()));
        self.blurred.clear();
        self.regions.clear();
        self.interaction.clear();
        pixmap
    }

    /// The emoji drawn as a `size` square. While it is being resized (`interactive`) a cached drawing of a near size
    /// is scaled instead, and a new one is drawn with room to grow, so a drag draws the emoji a few times instead of
    /// on every frame (`RenderInteractiveStickerBitmap`). The exact size is drawn once the drag ends.
    fn emoji_pixmap(&mut self, unicode: &str, size: u32, scale: f32, interactive: bool) -> Option<Arc<Pixmap>> {
        if let Some(p) = self.emoji.get(&(unicode.to_string(), size, scale.to_bits())) {
            return Some(p.clone());
        }
        if interactive && let Some(p) = nearest_emoji(&self.emoji, unicode, size, scale) {
            return Some(p);
        }
        let drawn = if interactive { interactive_emoji_size(size) } else { size };
        let p = Arc::new(emoji::render(unicode, drawn, emoji::STICKER_PADDING * scale)?);
        // Every step of a pinch zoom asks for another size, so the memory is what is bounded.
        let kept: usize = self.emoji.values().map(|p| p.data().len()).sum();
        if kept + p.data().len() > EMOJI_KEPT_BYTES {
            self.emoji.clear();
        }
        self.emoji.insert((unicode.to_string(), drawn, scale.to_bits()), p.clone());
        Some(p)
    }

    /// `text` in `style` laid out as glyph outlines, wrapped at `max_width`: cached, as laying out a line of text takes
    /// about as long as filling it (0.45 ms for 43 characters at 48 px, measured).
    fn outline(&mut self, text: &str, style: &sharex_annotate::TextStyle, max_width: Option<f32>, align: text::LineAlign) -> Arc<text::TextOutline> {
        let key = OutlineKey {
            text: text.to_string(),
            family: style.font_family.clone(),
            size: style.font_size.to_bits(),
            max_width: max_width.map(f32::to_bits),
            bold: style.bold,
            italic: style.italic,
            align,
        };
        if let Some(i) = self.outlines.iter().position(|(k, _)| *k == key) {
            let entry = self.outlines.remove(i);
            let outline = entry.1.clone();
            self.outlines.push(entry);
            return outline;
        }
        let outline = Arc::new(text::engine().lock().unwrap_or_else(|e| e.into_inner()).outline(&text_spec(text, style), max_width, align));
        if self.outlines.len() >= OUTLINES {
            self.outlines.remove(0);
        }
        self.outlines.push((key, outline.clone()));
        outline
    }

    /// The stroke of `path` drawn through `transform`, from the cache when it was made before.
    fn stroke_outline(&mut self, path: &Path, stroke: &tiny_skia::Stroke, transform: Transform) -> Arc<StrokeOutline> {
        let linear = [transform.sx, transform.kx, transform.ky, transform.sy].map(f32::to_bits);
        if let Some(i) = self.strokes.iter().position(|(k, _)| k.linear == linear && k.stroke == *stroke && k.path == *path) {
            let entry = self.strokes.remove(i);
            let outline = entry.1.clone();
            self.strokes.push(entry);
            return outline;
        }
        let outline = Arc::new(StrokeOutline::new(path, stroke, transform));
        if self.strokes.len() >= STROKES {
            self.strokes.remove(0);
        }
        self.strokes.push((StrokeKey { path: path.clone(), stroke: stroke.clone(), linear }, outline.clone()));
        outline
    }

    /// Draws the effect of annotation `id` from a whole-image copy while it is dragged, as ShareX does: the copy is made
    /// once per effect setting, so moving and resizing only fill the shape from it. `None` draws effects exactly.
    pub fn set_interacting(&mut self, id: Option<Uuid>) {
        self.interacting = id;
    }

    /// Whether the whole-image copy for `key` is cached, so dragging that effect draws from it without making it.
    pub fn has_effect_copy(&self, key: EffectKey) -> bool {
        self.interaction.iter().any(|(k, _)| *k == key)
    }

    /// The whole image blurred for a spotlight's `blur` (x100), if it was drawn at rest already.
    pub fn cached_spotlight_blur(&self, blur: u32) -> Option<Arc<Pixmap>> {
        self.blurred.get(&blur_key(blur as f32 / 100.0)).cloned()
    }

    /// Hands over a whole-image copy made elsewhere (on a background thread) from `source`. It is dropped when the
    /// image changed since.
    pub fn add_effect_copy(&mut self, source: &Arc<Pixmap>, key: EffectKey, copy: Arc<Pixmap>) {
        if !self.source.as_ref().is_some_and(|(_, p)| Arc::ptr_eq(p, source)) || self.has_effect_copy(key) {
            return;
        }
        if self.interaction.len() >= INTERACTION_COPIES {
            self.interaction.remove(0);
        }
        self.interaction.push((key, copy));
    }

    fn effect_copy_of(&mut self, source: &Arc<Pixmap>, key: EffectKey) -> Arc<Pixmap> {
        let source = source.clone();
        if let Some(i) = self.interaction.iter().position(|(k, _)| *k == key) {
            let entry = self.interaction.remove(i);
            let copy = entry.1.clone();
            self.interaction.push(entry);
            return copy;
        }
        let blurred = match key {
            EffectKey::SpotlightOutside { blur, .. } if blur > 0 => Some(self.blurred(&source, blur as f32 / 100.0)),
            _ => None,
        };
        let copy = Arc::new(effect_copy(&source, key, blurred.as_deref()));
        if self.interaction.len() >= INTERACTION_COPIES {
            self.interaction.remove(0);
        }
        self.interaction.push((key, copy.clone()));
        copy
    }

    /// The whole image blurred (the spotlight's surroundings). Only the latest strength is kept: each copy is as large as
    /// the image.
    fn blurred(&mut self, source: &Arc<Pixmap>, sigma: f32) -> Arc<Pixmap> {
        let key = blur_key(sigma);
        if !self.blurred.contains_key(&key) {
            self.blurred.clear();
        }
        self.blurred.entry(key).or_insert_with(|| Arc::new(gaussian_blur(source, sigma))).clone()
    }

    /// A processed copy of the pixels under an effect annotation, cached by its geometry and settings.
    fn region(&mut self, a: &Annotation, source: &Arc<Pixmap>, bounds: IntRect, make: impl FnOnce(&Pixmap) -> Pixmap) -> Option<Arc<(Pixmap, IntRect)>> {
        use std::hash::{Hash, Hasher};
        // The settings' text goes straight into the hasher: this runs for every effect annotation on every draw.
        struct HashWrite<'a, H: Hasher>(&'a mut H);
        impl<H: Hasher> std::fmt::Write for HashWrite<'_, H> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0.write(s.as_bytes());
                Ok(())
            }
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bounds.hash(&mut h);
        let _ = std::fmt::Write::write_fmt(&mut HashWrite(&mut h), format_args!("{:?}{:?}", a.kind, a.fill_color));
        let key = (a.id, h.finish());
        if let Some(r) = self.regions.get(&key) {
            return Some(r.clone());
        }
        let (cropped, rect) = crop(source, bounds)?;
        let processed = Arc::new((make(&cropped), rect));
        self.regions.retain(|(id, _), _| *id != a.id);
        self.regions.insert(key, processed.clone());
        Some(processed)
    }

    /// Draws `annotations` onto `target` through `view`. `source` is the document image the effects read.
    pub fn draw<'a>(
        &mut self,
        target: &mut Pixmap,
        document: &Document,
        annotations: impl IntoIterator<Item = &'a Annotation>,
        view: View,
        step_radius: &dyn Fn(&Annotation) -> f32,
    ) {
        let source = self.source(&document.image);
        let all: Vec<&Annotation> = annotations.into_iter().collect();

        // Spotlights darken everything outside all spotlight areas at once, below the other annotations
        // (`SpotlightOverlayControl`).
        let spotlights: Vec<&&Annotation> = all.iter().filter(|a| matches!(a.kind, Kind::Spotlight { .. })).collect();
        if !spotlights.is_empty() {
            self.draw_spotlights(target, document, &source, &spotlights, view);
        }

        for a in all {
            if matches!(a.kind, Kind::Spotlight { .. }) {
                continue;
            }
            self.draw_annotation(target, &source, a, view, step_radius);
        }
    }

    /// The spotlights cover the whole image, so their fills run in bands of rows on the render thread pool, each band
    /// moved up by its first row as tiny-skia moves paths and shaders onto the tiles of a large pixmap. The mask is
    /// filled once over the whole target, as a curve cut at a band's edge would be divided differently and lit a
    /// little differently. At 100% (exports, and Region Capture without display scaling) every pixel is the one the
    /// whole target would draw. Zoomed, each band's pattern transform rounds its own way, so the blurred image is
    /// sampled up to a level apart in some pixels of the view; that costs nothing visible and drawing it in one piece
    /// took four times as long (a 3840 x 2160 image at 75%: 39 ms a frame against 9.4 ms, measured).
    fn draw_spotlights(&mut self, target: &mut Pixmap, document: &Document, source: &Arc<Pixmap>, spots: &[&&Annotation], view: View) {
        let image = document.image_rect();
        let Some(outside) = tiny_skia::Rect::from_ltrb(image.left, image.top, image.right, image.bottom)
            .map(tiny_skia::PathBuilder::from_rect)
            .and_then(|p| p.transform(view.transform))
        else {
            return;
        };
        // The lit areas are the union of all spotlights, so overlapping ones stay lit together: they are filled into a
        // mask that is then inverted to cover everything outside them.
        let (w, h) = (target.width(), target.height());
        let Some(mut mask) = Mask::new(w, h) else { return };
        let mut darken = 0u8;
        let mut blur = 0.0f32;
        for a in spots {
            if let Kind::Spotlight { darken_opacity, blur: b, ellipse } = a.kind {
                darken = darken.max(darken_opacity);
                blur = blur.max(b);
                if let Some(p) = region_path(a.rect(), ellipse) {
                    mask.fill_path(&p, FillRule::Winding, true, view.transform);
                }
            }
        }
        mask.invert();
        let blurred = (blur > 0.0).then(|| self.blurred(source, blur));
        fn pattern(blurred: &Pixmap, transform: Transform) -> Paint<'_> {
            Paint { shader: Pattern::new(blurred.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, transform), anti_alias: true, ..Default::default() }
        }
        let darken = solid(Rgba8::BLACK.with_alpha(darken));
        effects::par_bands(target.data_mut(), w as usize * 4, h as usize, (w * h) as usize, |first, rows| {
            let rows_in_band = (rows.len() / (w as usize * 4)) as u32;
            let lit = &mask.data()[first * w as usize..][..(rows_in_band * w) as usize];
            let (Some(mut band), Some(mask)) = (
                tiny_skia::PixmapMut::from_bytes(rows, w, rows_in_band),
                tiny_skia::IntSize::from_wh(w, rows_in_band).and_then(|size| Mask::from_vec(lit.to_vec(), size)),
            ) else {
                return;
            };
            let shift = Transform::from_translate(0.0, -(first as f32));
            if let Some(blurred) = &blurred {
                band.fill_path(&outside, &pattern(blurred, view.transform), FillRule::Winding, shift, Some(&mask));
            }
            band.fill_path(&outside, &darken, FillRule::Winding, shift, Some(&mask));
        });
    }

    fn draw_annotation(&mut self, target: &mut Pixmap, source: &Arc<Pixmap>, a: &Annotation, view: View, step_radius: &dyn Fn(&Annotation) -> f32) {
        let rect = a.rect();
        let rotation = if a.rotation != 0.0 {
            let c = rect.center();
            Transform::from_rotate_at(a.rotation, c.x, c.y)
        } else {
            Transform::identity()
        };
        let transform = view.transform.pre_concat(rotation);

        // While dragged, an effect fills its shape from a whole-image copy (`UpdateEffectFromInteractionCache`).
        if self.interacting == Some(a.id) {
            if let Some(key) = EffectKey::of(a) {
                let ellipse = matches!(a.kind, Kind::Blur { ellipse: true, .. } | Kind::Pixelate { ellipse: true, .. });
                let copy = self.effect_copy_of(source, key);
                if let Some(path) = region_path(rect, ellipse) {
                    fill_image(target, &path, transform, &copy, FilterQuality::Nearest, view.transform, self.exact);
                }
                return;
            }
        }

        match &a.kind {
            Kind::Blur { amount, ellipse } => {
                // Only the area under the annotation is blurred, with the pixels the blur reaches into around it, so the
                // result inside matches blurring the whole image (edges clamped, as `SKShaderTileMode.Clamp`).
                let sigma = amount.max(0.0);
                let reach = blur_reach(sigma) as f32;
                let area = rotated_bounds(rect, a.rotation).inflate(reach, reach).round_out();
                if let Some(region) = self.region(a, source, area, |p| gaussian_blur(p, sigma)) {
                    if let Some(path) = region_path(rect, *ellipse) {
                        let offset = view.transform.pre_translate(region.1.x as f32, region.1.y as f32);
                        fill_image(target, &path, transform, &region.0, FilterQuality::Nearest, offset, self.exact);
                    }
                }
            }
            Kind::Pixelate { amount, ellipse } => {
                let amount = *amount;
                // The cells sit on the image's grid, not the shape's, so they are the ones the whole-image copy shows
                // while the shape is dragged, and stay put when it is moved.
                let area = pixelate_bounds(rotated_bounds(rect, a.rotation).round_out(), amount);
                if let Some(region) = self.region(a, source, area, |p| pixelate(p, amount)) {
                    if let Some(path) = region_path(rect, *ellipse) {
                        let offset = view.transform.pre_translate(region.1.x as f32, region.1.y as f32);
                        fill_image(target, &path, transform, &region.0, FilterQuality::Nearest, offset, self.exact);
                    }
                }
            }
            Kind::Highlight => {
                let fill = a.fill_color;
                if let Some(region) = self.region(a, source, rotated_bounds(rect, a.rotation).round_out(), |p| highlight(p, fill)) {
                    if let Some(path) = region_path(rect, false) {
                        let offset = view.transform.pre_translate(region.1.x as f32, region.1.y as f32);
                        fill_image(target, &path, transform, &region.0, FilterQuality::Nearest, offset, self.exact);
                    }
                }
            }
            Kind::Magnify { zoom, ellipse, border_style } => {
                let zoom = zoom.max(1.0);
                // Shows the area around the center scaled by `zoom` (`MagnifyAnnotation.UpdateEffectCore`).
                let c = rect.center();
                let pattern_transform = view.transform.pre_concat(Transform::from_row(zoom, 0.0, 0.0, zoom, c.x - c.x * zoom, c.y - c.y * zoom));
                if let Some(path) = region_path(rect, *ellipse) {
                    // While dragged bilinear, as bicubic costs about three times as much per pixel.
                    let quality = if self.interacting == Some(a.id) { FilterQuality::Bilinear } else { FilterQuality::Bicubic };
                    fill_image(target, &path, transform, source, quality, pattern_transform, self.exact);
                }
                if a.stroke_color.a > 0 && a.stroke_width > 0.0 {
                    let w = a.stroke_width;
                    let inner = rect.inflate(-w / 2.0, -w / 2.0);
                    let path = if *ellipse { shapes::ellipse(inner) } else { shapes::rounded_rect(inner, 0.0) };
                    if let Some(path) = path {
                        let pen = shapes::Pen::new(w, if border_style.round_cap() { tiny_skia::LineCap::Round } else { tiny_skia::LineCap::Butt }, tiny_skia::LineJoin::Miter, *border_style);
                        target.stroke_path(&path, &solid(a.stroke_color), &pen.to_stroke(), transform, None);
                    }
                }
            }
            Kind::SmartEraser { fill } => {
                let Some(path) = region_path(rect, false) else { return };
                // `ApplyFill`: the edge pixels stretched over the rectangle without interpolation, or the solid color.
                let edge = match fill {
                    sharex_annotate::EraserFill::StretchHorizontally(colors) if !colors.is_empty() => Some((1, colors.len() as u32, colors)),
                    sharex_annotate::EraserFill::StretchVertically(colors) if !colors.is_empty() => Some((colors.len() as u32, 1, colors)),
                    _ => None,
                };
                match edge.and_then(|(w, h, colors)| {
                    let raw: Vec<u8> = colors.iter().flat_map(|c| c.to_array()).collect();
                    effects::pixmap_from_rgba(w, h, &raw).map(|pm| (pm, w, h))
                }) {
                    Some((pm, w, h)) => {
                        let device = transform.pre_concat(Transform::from_row(rect.width() / w as f32, 0.0, 0.0, rect.height() / h as f32, rect.left, rect.top));
                        let paint = Paint {
                            shader: Pattern::new(pm.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, local_shader(transform, device)),
                            anti_alias: true,
                            ..Default::default()
                        };
                        target.fill_path(&path, &paint, FillRule::Winding, transform, None);
                    }
                    None => target.fill_path(&path, &solid(a.fill_color), FillRule::Winding, transform, None),
                }
            }
            Kind::Step { number, step_type, text, tail, tail_enabled } => {
                let radius = step_radius(a);
                let tail = if *tail_enabled { *tail } else { None };
                let Some(path) = step_path(a.start, radius, tail) else { return };
                let draw_body = |t: &mut Pixmap, offset: Transform| {
                    t.fill_path(&path, &solid(a.fill_color), FillRule::Winding, offset, None);
                    if a.stroke_width > 0.0 {
                        let stroke = tiny_skia::Stroke { width: a.stroke_width, ..Default::default() };
                        t.stroke_path(&path, &solid(a.stroke_color), &stroke, offset, None);
                    }
                };
                if let Some(shadow) = a.shadow {
                    let stroke = tiny_skia::Stroke { width: a.stroke_width, ..Default::default() };
                    let bounds = outset(path.bounds(), stroke_reach(&stroke));
                    draw_shadow(target, view, &shadow, bounds, Transform::identity(), draw_body);
                }
                draw_body(target, view.transform);
                let label = step_type.format(*number);
                let spec = text::TextSpec { text: &label, family: text::DEFAULT_FAMILY, size: text.font_size * 0.6, bold: text.bold, italic: false };
                let mut engine = text::engine().lock().unwrap_or_else(|e| e.into_inner());
                let (w, h) = engine.measure(&spec);
                let top_left = Point::new(a.start.x - w / 2.0, a.start.y - h / 2.0);
                let p = view.transform.apply(top_left);
                engine.draw(target, &spec, text.color, p.0, p.1, view.scale);
            }
            Kind::SpeechBalloon { text, style, corner_radius, tail_enabled, .. } => {
                use sharex_annotate::balloon::tail_from_center;
                // Drawn at least 20 x 20; the tail is the annotation's (`SpeechBalloonControl.Render`).
                let body = balloon_body(a);
                let tail = if *tail_enabled { a.balloon_tail().and_then(|tip| tail_from_center(rect, tip)) } else { None };
                let Some(path) = shapes::balloon_path(body, *corner_radius, tail) else { return };
                // Avalonia's default pen: miter joins up to 10, flat caps.
                let stroke = tiny_skia::Stroke { width: a.stroke_width, miter_limit: 10.0, ..Default::default() };
                let outline = (a.stroke_width > 0.0).then(|| self.stroke_outline(&path, &stroke, transform));
                let draw_body = |t: &mut Pixmap, offset: Transform| {
                    t.fill_path(&path, &solid(a.fill_color), FillRule::Winding, offset, None);
                    if let Some(outline) = &outline {
                        outline.draw(t, &path, &stroke, &solid(a.stroke_color), offset, None);
                    }
                };
                if let Some(shadow) = a.shadow {
                    let bounds = outset(path.bounds(), stroke_reach(&stroke));
                    draw_shadow(target, view, &shadow, bounds, rotation, |t, offset| draw_body(t, offset.pre_concat(rotation)));
                }
                draw_body(target, transform);
                if text.is_empty() {
                    return;
                }
                // Wrapped inside the padding, centered vertically but kept inside the padding (not clipped).
                let outline = self.outline(text, style, balloon_wrap_width(body), line_align(style.alignment));
                let Some(glyphs) = outline.path.clone() else { return };
                let origin = balloon_text_origin(body, outline.height);
                if let Some(glyphs) = glyphs.transform(Transform::from_translate(origin.x, origin.y)) {
                    target.fill_path(&glyphs, &solid(style.color), FillRule::Winding, transform, None);
                }
            }
            Kind::Text { text, style } => {
                if text.is_empty() {
                    return;
                }
                let Some((path, clip)) = self.text_layout(a, text, style) else { return };
                let stroke = tiny_skia::Stroke { width: a.stroke_width, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
                let outline = (a.stroke_width > 0.0).then(|| self.stroke_outline(&path, &stroke, transform));
                let draw_text = |t: &mut Pixmap, offset: Transform| {
                    let mask = clip_mask(t, &clip, offset);
                    if let Some(outline) = outline.as_ref().filter(|_| a.stroke_color.a > 0) {
                        outline.draw(t, &path, &stroke, &solid(a.stroke_color), offset, mask.as_ref());
                    }
                    if style.color.a > 0 {
                        t.fill_path(&path, &solid(style.color), FillRule::Winding, offset, mask.as_ref());
                    }
                };
                if let Some(shadow) = a.shadow {
                    let bounds = outset(path.bounds(), stroke_reach(&stroke));
                    draw_shadow(target, view, &shadow, bounds, rotation, |t, offset| draw_text(t, offset.pre_concat(rotation)));
                }
                draw_text(target, transform);
            }
            Kind::Image { image, .. } => {
                let key = ImageKey::of(&image.0);
                let pixmap = self
                    .images
                    .entry(key)
                    .or_insert_with(|| {
                        Arc::new(pixmap_from_rgba(image.width().max(1), image.height().max(1), image.0.as_raw()).unwrap_or_else(|| Pixmap::new(1, 1).unwrap()))
                    })
                    .clone();
                draw_stretched(target, &pixmap, rect, transform, self.exact);
            }
            // Drawn at the size it is shown into a square centered in the rectangle, so it is never stretched.
            Kind::Emoji { unicode, .. } => {
                let side = rect.width().min(rect.height());
                let c = rect.center();
                let square = Rect::new(c.x - side / 2.0, c.y - side / 2.0, c.x + side / 2.0, c.y + side / 2.0);
                let size = (side * view.scale).ceil().max(1.0) as u32;
                let Some(pixmap) = self.emoji_pixmap(unicode, size, view.scale, self.interacting == Some(a.id)) else { return };
                draw_stretched(target, &pixmap, square, transform, self.exact);
            }
            Kind::Spotlight { .. } => {}
            _ => {
                let Some((figures, pen)) = outline(a) else { return };
                let stroke = pen.to_stroke();
                // Stroked once for the shadow and the shape, and kept for the next frames.
                let outlines: Vec<Option<Arc<StrokeOutline>>> =
                    if pen.width > 0.0 { figures.iter().map(|f| Some(self.stroke_outline(&f.path, &stroke, transform))).collect() } else { Vec::new() };
                if let (Some(shadow), Some(bounds)) = (a.shadow, figures_bounds(&figures)) {
                    let bounds = outset(bounds, stroke_reach(&stroke));
                    draw_shadow(target, view, &shadow, bounds, rotation, |t, offset| {
                        let offset = offset.pre_concat(rotation);
                        paint_figures(t, &figures, &outlines, &stroke, a.stroke_color, filled_color(a), offset)
                    });
                }
                paint_figures(target, &figures, &outlines, &stroke, a.stroke_color, filled_color(a), transform);
            }
        }
    }

    /// Renders the document (image and annotations) at 1:1, for saving, copying and uploading.
    pub fn flatten(&mut self, document: &Document, step_radius: &dyn Fn(&Annotation) -> f32) -> RgbaImage {
        let source = self.source(&document.image);
        let mut target = (*source).clone();
        let exact = std::mem::replace(&mut self.exact, true);
        self.draw(&mut target, document, &document.annotations, View::identity(), step_radius);
        self.exact = exact;
        RgbaImage::from_raw(target.width(), target.height(), effects::rgba_from_pixmap(&target)).unwrap()
    }

    /// Drops cached effect regions of annotations that no longer exist.
    pub fn retain(&mut self, document: &Document) {
        let ids: std::collections::HashSet<Uuid> = document.annotations.iter().map(|a| a.id).collect();
        self.regions.retain(|(id, _), _| ids.contains(id));
        let images: std::collections::HashSet<ImageKey> = document
            .annotations
            .iter()
            .filter_map(|a| match &a.kind {
                Kind::Image { image, .. } => Some(ImageKey::of(&image.0)),
                _ => None,
            })
            .collect();
        self.images.retain(|k, _| images.contains(k));
    }
}


/// How many bytes of drawn emoji are kept.
const EMOJI_KEPT_BYTES: usize = 64 << 20;
/// How much larger an emoji is drawn while it is resized, so growing it reuses the drawing for a while.
const EMOJI_GROW_ROOM: f32 = 1.25;
/// The most a cached emoji is enlarged (soft) or shrunk (fine) while it is resized, before it is drawn again.
const EMOJI_MAX_UPSCALE: f32 = 1.15;
const EMOJI_MAX_DOWNSCALE: f32 = 2.0;

/// An emoji drawing: the emoji, the square's side in pixels and the view scale's bits. The padding is
/// `STICKER_PADDING` times the scale, so the same side drawn at another scale (the canvas on a 200% display and the
/// saved image) has another padding.
type EmojiKey = (String, u32, u32);

fn interactive_emoji_size(size: u32) -> u32 {
    (size as f32 * EMOJI_GROW_ROOM).ceil() as u32
}

/// The cached drawing of `unicode` closest to `size` that scales to it without looking soft: the smallest one at least
/// as large, else the largest one a little smaller.
fn nearest_emoji(cache: &HashMap<EmojiKey, Arc<Pixmap>>, unicode: &str, size: u32, scale: f32) -> Option<Arc<Pixmap>> {
    let size = size as f32;
    let fits = |s: u32| (size / EMOJI_MAX_UPSCALE..=size * EMOJI_MAX_DOWNSCALE).contains(&(s as f32));
    let sizes = cache.keys().filter(|(u, s, k)| u == unicode && *k == scale.to_bits() && fits(*s)).map(|(_, s, _)| *s);
    let best = sizes.min_by_key(|&s| if s as f32 >= size { (0, s) } else { (1, u32::MAX - s) })?;
    cache.get(&(unicode.to_string(), best, scale.to_bits())).cloned()
}

/// Draws `pixmap` stretched over `rect` (`Image` with `Stretch.Fill`).
fn draw_stretched(target: &mut Pixmap, pixmap: &Pixmap, rect: Rect, transform: Transform, exact: bool) {
    let (sx, sy) = (rect.width() / pixmap.width() as f32, rect.height() / pixmap.height() as f32);
    if let Some(path) = region_path(rect, false) {
        let pattern = transform.pre_concat(Transform::from_row(sx, 0.0, 0.0, sy, rect.left, rect.top));
        fill_image(target, &path, transform, pixmap, image_filter(&pattern), pattern, exact);
    }
}
trait ApplyPoint {
    fn apply(&self, p: Point) -> (f32, f32);
}

impl ApplyPoint for Transform {
    fn apply(&self, p: Point) -> (f32, f32) {
        let mut pts = [tiny_skia::Point::from_xy(p.x, p.y)];
        self.map_points(&mut pts);
        (pts[0].x, pts[0].y)
    }
}

/// The fill color of figures marked filled: arrows and freehand heads take the stroke color.
fn filled_color(a: &Annotation) -> Option<Rgba8> {
    match a.kind {
        Kind::Arrow { .. } | Kind::Freehand { .. } => Some(a.stroke_color),
        _ => (a.fill_color.a > 0).then_some(a.fill_color),
    }
}

/// Fills the filled figures with `fill` and strokes all of them with `color`, from `outlines` (one per figure) when
/// they were made, else each stroke on its own.
fn paint_figures(target: &mut Pixmap, figures: &[Figure], outlines: &[Option<Arc<StrokeOutline>>], stroke: &tiny_skia::Stroke, color: Rgba8, fill: Option<Rgba8>, transform: Transform) {
    if let Some(fill) = fill {
        let paint = solid(fill);
        for f in figures.iter().filter(|f| f.filled) {
            target.fill_path(&f.path, &paint, FillRule::Winding, transform, None);
        }
    }
    if color.a > 0 && stroke.width > 0.0 {
        let paint = solid(color);
        for (i, f) in figures.iter().enumerate() {
            match outlines.get(i).and_then(Option::as_ref) {
                Some(outline) => outline.draw(target, &f.path, stroke, &paint, transform, None),
                None => target.stroke_path(&f.path, &paint, stroke, transform, None),
            }
        }
    }
}

/// A stroke turned into the path tiny-skia's `stroke_path` fills (dashed, then stroked at the resolution of the
/// transform's scale), so a shape and its shadow, whose transforms differ only by an offset, stroke it once, and a
/// frame that draws it again takes it from the cache. Filling it draws exactly what `stroke_path` draws; stroking takes
/// most of the time of drawing outlined text (43 characters at 48 px, 8 px outline: 0.75 of 1 ms, measured). A stroke
/// under a pixel wide is drawn as a hairline, which isn't a fill, so it stays a stroke.
enum StrokeOutline {
    Fill(Path),
    Stroke,
}

impl StrokeOutline {
    fn new(path: &Path, stroke: &tiny_skia::Stroke, transform: Transform) -> Self {
        // tiny-skia's `treat_as_hairline`: both unit vectors of the stroke's width under the transform at most a pixel
        // long, measured with its `fast_len`.
        let fast_len = |x: f32, y: f32| {
            let (x, y) = (x.abs(), y.abs());
            x.max(y) + x.min(y) * 0.5
        };
        let w = stroke.width;
        let t = transform;
        let hairline = w == 0.0 || (fast_len(w * t.sx, w * t.ky) <= 1.0 && fast_len(w * t.kx, w * t.sy) <= 1.0);
        if hairline {
            return Self::Stroke;
        }
        let res_scale = tiny_skia::PathStroker::compute_resolution_scale(&transform);
        let dashed;
        let path = match &stroke.dash {
            Some(dash) => match path.dash(dash, res_scale) {
                Some(p) => {
                    dashed = p;
                    &dashed
                }
                None => return Self::Stroke,
            },
            None => path,
        };
        path.stroke(stroke, res_scale).map_or(Self::Stroke, Self::Fill)
    }

    /// Draws the stroke of `path`; `transform` must have the same scale and rotation as the one it was made for.
    fn draw(&self, target: &mut Pixmap, path: &Path, stroke: &tiny_skia::Stroke, paint: &Paint, transform: Transform, mask: Option<&Mask>) {
        match self {
            Self::Fill(outline) => target.fill_path(outline, paint, FillRule::Winding, transform, mask),
            Self::Stroke => target.stroke_path(path, paint, stroke, transform, mask),
        }
    }
}

/// Fills `path`, drawn through `path_transform`, with `image` placed by the target pixel transform `device`. On screen
/// (not `exact`) a fill of at least [`effects::POOLED_PIXELS`] runs in bands on the render thread pool
/// ([`fill_pattern_in_bands`]); exports and smaller fills are one fill.
fn fill_image(target: &mut Pixmap, path: &Path, path_transform: Transform, image: &Pixmap, quality: FilterQuality, device: Transform, exact: bool) {
    let visible = |b: tiny_skia::Rect| {
        let (w, h) = (b.right().min(target.width() as f32) - b.left().max(0.0), b.bottom().min(target.height() as f32) - b.top().max(0.0));
        if w > 0.0 && h > 0.0 { (w * h) as usize } else { 0 }
    };
    if !exact
        && path.bounds().transform(path_transform).is_some_and(|b| visible(b) >= effects::POOLED_PIXELS)
        && let Some(device_path) = path.clone().transform(path_transform)
    {
        fill_pattern_in_bands(target, &device_path, image, quality, device);
        return;
    }
    let paint = Paint {
        shader: Pattern::new(image.as_ref(), SpreadMode::Pad, quality, 1.0, local_shader(path_transform, device)),
        anti_alias: true,
        ..Default::default()
    };
    target.fill_path(path, &paint, FillRule::Winding, path_transform, None);
}

/// Draws a blurred, tinted, offset copy of what `paint` draws, like Avalonia's `DropShadowEffect`. `bounds` holds what
/// `paint` draws (its stroke included) before `local` (the rotation) and the view. Only that area, moved by the shadow
/// offset and grown by the blur's reach, is drawn and blurred, and only its coverage: past the reach the layer is
/// empty, so the result is the same as blurring the whole target, and at the target's edges the blur clamps as before.
fn draw_shadow(target: &mut Pixmap, view: View, shadow: &sharex_annotate::Shadow, bounds: tiny_skia::Rect, local: Transform, paint: impl FnOnce(&mut Pixmap, Transform)) {
    let offset = Transform::from_translate(shadow.offset_x * view.scale, shadow.offset_y * view.scale).pre_concat(view.transform);
    let sigma = radius_to_sigma(shadow.blur_radius * view.scale);
    let Some(area) = bounds.transform(offset.pre_concat(local)) else { return };
    // Antialiasing reaches a pixel further.
    let grow = blur_reach(sigma) as f32 + 2.0;
    let x0 = (area.left() - grow).floor().max(0.0);
    let y0 = (area.top() - grow).floor().max(0.0);
    let x1 = (area.right() + grow).ceil().min(target.width() as f32);
    let y1 = (area.bottom() + grow).ceil().min(target.height() as f32);
    if !(x1 > x0 && y1 > y0) {
        return;
    }
    let (lw, lh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    // The memory is kept between frames and cleared rather than allocated, so a shape dragged with its shadow doesn't
    // fault in fresh pages every frame. It is taken out while in use, so a shadow drawn inside `paint` would only
    // allocate its own.
    let mut scratch = SHADOW_SCRATCH.take();
    let mut data = std::mem::take(&mut scratch.layer);
    data.clear();
    data.resize(lw * lh * 4, 0);
    let Some(mut layer) = tiny_skia::IntSize::from_wh(lw as u32, lh as u32).and_then(|size| Pixmap::from_vec(data, size)) else { return };
    paint(&mut layer, offset.post_translate(-x0, -y0));
    effects::alpha_into(&layer, &mut scratch.alpha);
    scratch.layer = layer.take();
    // The blur depends only on the coverage painted, its size and the sigma, so a shape drawn again with the same
    // coverage (moved by whole pixels, recolored, or a frame where something else changed) takes the blur it had.
    let hit = scratch.cache.iter().position(|e| (e.width, e.height, e.sigma) == (lw, lh, sigma.to_bits()) && e.source == scratch.alpha);
    let entry = match hit {
        Some(i) => {
            #[cfg(test)]
            SHADOW_HITS.set(SHADOW_HITS.get() + 1);
            scratch.cache.remove(i)
        }
        None => {
            // The oldest entries make room, and the last one out lends its memory, so a shadow resized every frame
            // doesn't fault in fresh pages either.
            let mut kept: usize = scratch.cache.iter().map(|e| e.width * e.height).sum();
            let mut spare = None;
            while scratch.cache.len() >= ShadowScratch::CACHED || (!scratch.cache.is_empty() && kept + lw * lh > ShadowScratch::MAX_KEPT) {
                let Some(e) = scratch.cache.pop() else { break };
                kept -= e.width * e.height;
                spare = Some(e);
            }
            let mut e: CachedShadow = spare.unwrap_or_default();
            (e.width, e.height, e.sigma) = (lw, lh, sigma.to_bits());
            e.source.clear();
            e.source.extend_from_slice(&scratch.alpha);
            std::mem::swap(&mut e.coverage, &mut scratch.alpha);
            effects::blur_alpha_in_place(&mut e.coverage, lw, lh, sigma, &mut scratch.tmp);
            e
        }
    };
    // Tint: keep the coverage, take the shadow color, one premultiplied color per coverage value.
    let c = shadow.color;
    let opacity = (shadow.opacity.clamp(0.0, 1.0) * c.a as f32 / 255.0).clamp(0.0, 1.0);
    let tint: [[u16; 4]; 256] = std::array::from_fn(|a| {
        let p = tiny_skia::ColorU8::from_rgba(c.r, c.g, c.b, (a as f32 * opacity).round() as u8).premultiply();
        [p.red(), p.green(), p.blue(), p.alpha()].map(u16::from)
    });
    // Source over, as tiny-skia blends (`s + div255(d * (255 - sa))`), only where the shadow covers something. Both
    // colors are premultiplied, so no channel of the result passes its alpha or 255.
    let tw = target.width() as usize;
    let coverage = &entry.coverage[..lw * lh];
    let rows = &mut target.data_mut()[y0 as usize * tw * 4..(y0 as usize + lh) * tw * 4];
    effects::par_bands(rows, tw * 4, lh, lw * lh, |first, rows| {
        for (row, cover) in rows.chunks_exact_mut(tw * 4).zip(coverage[first * lw..].chunks_exact(lw)) {
            for (d, &a) in row[x0 as usize * 4..][..lw * 4].as_chunks_mut::<4>().0.iter_mut().zip(cover) {
                let s = tint[a as usize];
                if s[3] == 0 {
                    continue;
                }
                let inv = 255 - s[3];
                for (d, s) in d.iter_mut().zip(s) {
                    *d = (s + ((*d as u16 * inv + 255) >> 8)) as u8;
                }
            }
        }
    });
    if lw * lh <= ShadowScratch::MAX_KEPT {
        scratch.cache.insert(0, entry);
    } else {
        scratch.layer = Vec::new();
        scratch.alpha = Vec::new();
        scratch.tmp = Vec::new();
    }
    SHADOW_SCRATCH.set(scratch);
}

/// Memory [`draw_shadow`] keeps between calls on a thread: the layer's pixels, the blur's buffers, and the shadows
/// blurred last, most recent first.
#[derive(Default)]
struct ShadowScratch {
    layer: Vec<u8>,
    alpha: Vec<u8>,
    tmp: Vec<u8>,
    cache: Vec<CachedShadow>,
}

impl ShadowScratch {
    /// The most pixels whose memory is kept, in the buffers and in all the cached shadows together: a 2560 x 1440
    /// shadow, 22 MB of buffers and 7 MB of cache. A larger shadow gives its buffers back after drawing and isn't
    /// cached, rather than hold that memory while the app sits in the tray.
    const MAX_KEPT: usize = 2560 * 1440;
    /// The shadows kept: the one being dragged in each of the sub-pixel positions a zoom puts it in, and a few others.
    const CACHED: usize = 4;
}

/// A shadow's coverage before and after its blur.
#[derive(Default)]
struct CachedShadow {
    width: usize,
    height: usize,
    /// The sigma's bits.
    sigma: u32,
    source: Vec<u8>,
    coverage: Vec<u8>,
}

thread_local! {
    static SHADOW_SCRATCH: std::cell::Cell<ShadowScratch> = std::cell::Cell::new(ShadowScratch::default());
}

#[cfg(test)]
thread_local! {
    /// Shadows drawn from the cache on this thread.
    static SHADOW_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How far a stroke reaches outside its path: half its width, more at miter joins and square caps.
fn stroke_reach(stroke: &tiny_skia::Stroke) -> f32 {
    let joins = match stroke.line_join {
        tiny_skia::LineJoin::Miter | tiny_skia::LineJoin::MiterClip => stroke.miter_limit.max(1.0),
        tiny_skia::LineJoin::Round | tiny_skia::LineJoin::Bevel => 1.0,
    };
    stroke.width.max(0.0) / 2.0 * joins.max(std::f32::consts::SQRT_2)
}

fn outset(r: tiny_skia::Rect, d: f32) -> tiny_skia::Rect {
    tiny_skia::Rect::from_ltrb(r.left() - d, r.top() - d, r.right() + d, r.bottom() + d).unwrap_or(r)
}

fn figures_bounds(figures: &[Figure]) -> Option<tiny_skia::Rect> {
    figures.iter().map(|f| f.path.bounds()).reduce(|a, b| {
        tiny_skia::Rect::from_ltrb(a.left().min(b.left()), a.top().min(b.top()), a.right().max(b.right()), a.bottom().max(b.bottom())).unwrap_or(a)
    })
}

/// `OutlinedTextControl.TextPadding`.
pub const TEXT_PADDING: f32 = 8.0;

/// The bounds of a text annotation (`TextAnnotation.GetBounds`: at least 10x10).
pub fn text_bounds(a: &Annotation) -> Rect {
    let r = a.rect();
    Rect::new(r.left, r.top, r.right.max(r.left + 10.0), r.bottom.max(r.top + 10.0))
}

fn line_align(alignment: sharex_annotate::TextAlignment) -> text::LineAlign {
    match alignment {
        sharex_annotate::TextAlignment::Left => text::LineAlign::Left,
        sharex_annotate::TextAlignment::Center => text::LineAlign::Center,
        sharex_annotate::TextAlignment::Right => text::LineAlign::Right,
    }
}

fn text_spec<'a>(text: &'a str, style: &'a sharex_annotate::TextStyle) -> text::TextSpec<'a> {
    text::TextSpec { text, family: &style.font_family, size: style.font_size, bold: style.bold, italic: style.italic }
}

impl Renderer {
    /// The text outline placed in its annotation as `OutlinedTextControl.Render` places it, and the clip rectangle.
    fn text_layout(&mut self, a: &Annotation, text: &str, style: &sharex_annotate::TextStyle) -> Option<(Path, Rect)> {
        text_layout_with(a, |max_width| self.outline(text, style, max_width, line_align(style.alignment)))
    }
}

fn text_layout_with(a: &Annotation, outline: impl FnOnce(Option<f32>) -> Arc<text::TextOutline>) -> Option<(Path, Rect)> {
    let outline = outline(text_wrap_width(a));
    let path = outline.path.clone()?;
    let origin = text_origin(a, outline.height);
    let path = path.transform(Transform::from_translate(origin.x, origin.y))?;
    Some((path, text_bounds(a)))
}

/// The width a text annotation's text wraps at, inside its padding.
fn text_wrap_width(a: &Annotation) -> Option<f32> {
    let max_width = (text_bounds(a).width() - 2.0 * (TEXT_PADDING + a.stroke_width)).max(0.0);
    (max_width > 0.0).then_some(max_width)
}

/// Where a text annotation's laid-out text `height` tall goes: centered vertically, kept inside the padding.
fn text_origin(a: &Annotation, height: f32) -> Point {
    let bounds = text_bounds(a);
    let pad = TEXT_PADDING + a.stroke_width;
    let mut y = pad.max((bounds.height() - height) / 2.0);
    y = y.min(pad.max(bounds.height() - height - pad));
    Point::new(bounds.left + pad, bounds.top + y)
}

/// A speech balloon's body: drawn at least 20 x 20.
fn balloon_body(a: &Annotation) -> Rect {
    let rect = a.rect();
    let min = sharex_annotate::balloon::MIN_BODY_SIZE;
    Rect::from_xywh(rect.left, rect.top, rect.width().max(min), rect.height().max(min))
}

/// The width a speech balloon's text wraps at, inside its padding.
fn balloon_wrap_width(body: Rect) -> Option<f32> {
    let max_width = (body.width() - 2.0 * sharex_annotate::balloon::TEXT_PADDING).max(0.0);
    (max_width > 0.0).then_some(max_width)
}

/// Where a speech balloon's laid-out text `height` tall goes: centered vertically but kept inside the padding (not
/// clipped).
fn balloon_text_origin(body: Rect, height: f32) -> Point {
    let pad = sharex_annotate::balloon::TEXT_PADDING;
    let mut y = pad.max((body.height() - height) / 2.0);
    y = y.min(body.height() - height - pad);
    Point::new(body.left + pad, body.top + y)
}

/// The text of a text annotation or speech balloon laid out for a caret, placed where it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct TextCaret {
    pub layout: text::CaretLayout,
    /// The layout box's top-left in image pixels, before the annotation's rotation.
    pub origin: Point,
    /// The annotation's rotation in degrees about `center`.
    pub rotation: f32,
    pub center: Point,
    /// The box the text is placed in, before the rotation: a text's bounds, a speech balloon's body.
    pub frame: Rect,
    /// The width the text wraps at.
    pub wrap_width: Option<f32>,
}

impl TextCaret {
    fn rotation(&self) -> Transform {
        if self.rotation != 0.0 {
            Transform::from_rotate_at(self.rotation, self.center.x, self.center.y)
        } else {
            Transform::identity()
        }
    }

    /// The image point of layout box point (`x`, `y`).
    pub fn to_image(&self, x: f32, y: f32) -> Point {
        let mut p = [tiny_skia::Point::from_xy(self.origin.x + x, self.origin.y + y)];
        self.rotation().map_points(&mut p);
        Point::new(p[0].x, p[0].y)
    }

    /// The layout box point of image point `p`.
    pub fn to_layout(&self, p: Point) -> (f32, f32) {
        let mut q = [tiny_skia::Point::from_xy(p.x, p.y)];
        if let Some(inverse) = self.rotation().invert() {
            inverse.map_points(&mut q);
        }
        (q[0].x - self.origin.x, q[0].y - self.origin.y)
    }
}

/// The caret layout of a text annotation's or speech balloon's text, laid out and placed as it is drawn, so a caret and
/// a selection can be shown over the drawn text while it is typed.
pub fn text_caret(a: &Annotation) -> Option<TextCaret> {
    let (text, style, max_width, body) = match &a.kind {
        Kind::Text { text, style } => (text, style, text_wrap_width(a), None),
        Kind::SpeechBalloon { text, style, .. } => {
            let body = balloon_body(a);
            (text, style, balloon_wrap_width(body), Some(body))
        }
        _ => return None,
    };
    let layout = text::engine().lock().unwrap_or_else(|e| e.into_inner()).caret_layout(&text_spec(text, style), max_width, line_align(style.alignment));
    let (origin, frame) = match body {
        Some(body) => (balloon_text_origin(body, layout.height), body),
        None => (text_origin(a, layout.height), text_bounds(a)),
    };
    Some(TextCaret { layout, origin, rotation: a.rotation, center: a.rect().center(), frame, wrap_width: max_width })
}

/// The natural size of a text annotation's text box (`OutlinedTextControl.MeasureNaturalSize`).
pub fn text_natural_size(text: &str, style: &sharex_annotate::TextStyle, stroke_width: f32) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    let (w, h) = text::engine().lock().unwrap_or_else(|e| e.into_inner()).measure_wrapped(&text_spec(text, style), None);
    let pad = TEXT_PADDING * 2.0 + stroke_width * 2.0;
    (w + pad, h + pad)
}

fn clip_mask(target: &Pixmap, clip: &Rect, transform: Transform) -> Option<Mask> {
    let mut mask = Mask::new(target.width(), target.height())?;
    let r = tiny_skia::Rect::from_ltrb(clip.left, clip.top, clip.right, clip.bottom)?;
    mask.fill_path(&tiny_skia::PathBuilder::from_rect(r), FillRule::Winding, true, transform);
    Some(mask)
}

/// Nearest sampling when an image lands 1:1 on whole device pixels, so it stays sharp; bilinear otherwise (scaled,
/// rotated or between pixels). tiny-skia's bilinear sampling shifts a 1:1 image by half a pixel and blurs it.
fn image_filter(t: &Transform) -> FilterQuality {
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    if (t.sx - 1.0).abs() < 1e-4 && (t.sy - 1.0).abs() < 1e-4 && t.kx.abs() < 1e-6 && t.ky.abs() < 1e-6 && whole(t.tx) && whole(t.ty) {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    }
}

/// Fills `path` (target pixels) with `image` through the target pixel transform `shader`, in bands of rows on the render
/// thread pool, each band moved up by its first row. A curve cut at a band's edge would be divided differently and
/// antialiased tens of levels apart there, so the path's coverage is filled once as a mask over the target, and each
/// band fills its rows of it. Rounding the pattern's transform per band can still put a zoomed pattern a level apart in
/// a few pixels (`banded_pattern_fills_are_at_most_a_level_apart`): for the screen, not for exports.
fn fill_pattern_in_bands(target: &mut Pixmap, path: &Path, image: &Pixmap, quality: FilterQuality, shader: Transform) {
    let b = path.bounds();
    let (w, h) = (target.width(), target.height());
    let y0 = (b.top().floor().max(0.0) as u32).min(h);
    let y1 = (b.bottom().ceil().max(0.0) as u32).min(h);
    let pixels = (b.width() * b.height()) as usize;
    let paint = || Paint { shader: Pattern::new(image.as_ref(), SpreadMode::Pad, quality, 1.0, shader), anti_alias: true, ..Default::default() };
    if pixels < effects::POOLED_PIXELS {
        // Too small for the pool: one fill, without a mask.
        target.fill_path(path, &paint(), FillRule::Winding, Transform::identity(), None);
        return;
    }
    let Some(mut mask) = Mask::new(w, h) else { return };
    if y1 <= y0 {
        return;
    }
    mask.fill_path(path, FillRule::Winding, true, Transform::identity());
    let Some(area) = tiny_skia::Rect::from_ltrb(0.0, y0 as f32, w as f32, y1 as f32).map(tiny_skia::PathBuilder::from_rect) else { return };
    let rows = &mut target.data_mut()[(y0 * w * 4) as usize..(y1 * w * 4) as usize];
    effects::par_bands(rows, w as usize * 4, (y1 - y0) as usize, pixels, |first, rows| {
        let n = (rows.len() / (w as usize * 4)) as u32;
        let top = y0 as usize + first;
        let covered = &mask.data()[top * w as usize..][..(n * w) as usize];
        let (Some(mut band), Some(mask)) = (
            tiny_skia::PixmapMut::from_bytes(rows, w, n),
            tiny_skia::IntSize::from_wh(w, n).and_then(|size| Mask::from_vec(covered.to_vec(), size)),
        ) else {
            return;
        };
        band.fill_path(&area, &paint(), FillRule::Winding, Transform::from_translate(0.0, -(top as f32)), Some(&mask));
    });
}

/// tiny-skia applies a fill's transform to its shader too, so a pattern that should land at `device` (its transform
/// to device pixels) is given relative to the path: `path_transform⁻¹ · device`. Without this the view's offset and
/// zoom were applied twice, which moved images and effect regions whenever the view was not the identity.
fn local_shader(path_transform: Transform, device: Transform) -> Transform {
    path_transform.invert().map_or(device, |inverse| inverse.pre_concat(device))
}

/// The axis-aligned bounds of `rect` turned `degrees` around its center.
fn rotated_bounds(rect: sharex_annotate::Rect, degrees: f32) -> sharex_annotate::Rect {
    if degrees == 0.0 {
        return rect;
    }
    let c = rect.center();
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (hw, hh) = (rect.width() / 2.0, rect.height() / 2.0);
    let ex = (hw * cos).abs() + (hh * sin).abs();
    let ey = (hw * sin).abs() + (hh * cos).abs();
    sharex_annotate::Rect::new(c.x - ex, c.y - ey, c.x + ex, c.y + ey)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_annotate::{ArrowStyle, Editor, EditorOptions, EditorTool, Modifiers};
    use tiny_skia::PixmapPaint;

    #[test]
    fn each_spotlight_blur_has_its_own_key() {
        for blur in 1..=10_000u32 {
            assert_eq!(blur_key(blur as f32 / 100.0), blur);
        }
    }

    #[test]
    fn an_image_key_never_matches_an_image_made_after_its_own_was_freed() {
        let first = Arc::new(RgbaImage::new(2, 2));
        let key = ImageKey::of(&first);
        assert_eq!(key, ImageKey::of(&first));
        drop(first);
        // The allocator hands freed blocks of the same size out again; the key holds its block.
        for _ in 0..64 {
            let other = Arc::new(RgbaImage::new(2, 2));
            assert_ne!(key, ImageKey::of(&other));
        }
    }

    #[test]
    fn the_source_pixmap_follows_a_replaced_image() {
        let mut renderer = Renderer::new();
        let red = Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])));
        assert_eq!(renderer.source(&red).pixel(0, 0).unwrap().red(), 255);
        drop(red);
        let blue = Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 255, 255])));
        assert_eq!(renderer.source(&blue).pixel(0, 0).unwrap().blue(), 255);
    }

    #[test]
    fn flatten_draws_rectangle_border() {
        let mut image = RgbaImage::new(100, 100);
        image.pixels_mut().for_each(|p| *p = image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(image, EditorOptions::default());
        e.set_tool(EditorTool::Rectangle);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.drag(Point::new(90.0, 90.0), Modifiers::default());
        e.release(Point::new(90.0, 90.0), Modifiers::default());
        let mut r = Renderer::new();
        let out = r.flatten(&e.document, &|a| e.step_radius(a));
        // The 4px border is drawn inside the bounds: x 10..14.
        assert_eq!(out.get_pixel(11, 50).0, [0xF2, 0x3C, 0x3C, 255]);
        assert_eq!(out.get_pixel(50, 50).0, [255, 255, 255, 255]);
        assert_eq!(out.get_pixel(8, 50).0, [255, 255, 255, 255]);
    }

    /// The shadow as it was drawn before it was limited to the shape's area: the black body drawn over the whole
    /// target, all four channels blurred, tinted and composited, then the annotation on top.
    fn whole_target_shadow(r: &mut Renderer, target: &mut Pixmap, e: &Editor, a: &Annotation, view: View) {
        let shadow = a.shadow.unwrap();
        let mut body = a.clone();
        body.shadow = None;
        let mut layer = Pixmap::new(target.width(), target.height()).unwrap();
        let offset = View { transform: Transform::from_translate(shadow.offset_x * view.scale, shadow.offset_y * view.scale).pre_concat(view.transform), scale: view.scale };
        r.draw(&mut layer, &e.document, [&body], offset, &|a| e.step_radius(a));
        let mut layer = gaussian_blur(&layer, radius_to_sigma(shadow.blur_radius * view.scale));
        let c = shadow.color;
        let opacity = (shadow.opacity.clamp(0.0, 1.0) * c.a as f32 / 255.0).clamp(0.0, 1.0);
        for p in layer.pixels_mut() {
            *p = tiny_skia::ColorU8::from_rgba(c.r, c.g, c.b, (p.alpha() as f32 * opacity).round() as u8).premultiply();
        }
        target.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        let mut plain = a.clone();
        plain.shadow = None;
        r.draw(target, &e.document, [&plain], view, &|a| e.step_radius(a));
    }

    #[test]
    fn shadows_match_blurring_the_whole_target() {
        let mut e = Editor::new(RgbaImage::new(300, 200), EditorOptions::default());
        e.options.shadow = true;
        let draw = |e: &mut Editor, tool, a: Point, b: Point| {
            e.set_tool(tool);
            e.press(a, Modifiers::default());
            e.drag(b, Modifiers::default());
            e.release(b, Modifiers::default());
        };
        draw(&mut e, EditorTool::Rectangle, Point::new(20.0, 20.0), Point::new(120.0, 90.0));
        draw(&mut e, EditorTool::Ellipse, Point::new(150.0, 30.0), Point::new(260.0, 120.0));
        draw(&mut e, EditorTool::Arrow, Point::new(30.0, 180.0), Point::new(200.0, 130.0));
        // Past the right and bottom edges of the target.
        draw(&mut e, EditorTool::Rectangle, Point::new(240.0, 150.0), Point::new(330.0, 230.0));
        e.document.annotations[1].rotation = 30.0;
        e.document.annotations[0].fill_color = Rgba8::rgb(0x2080FF);
        if let Some(s) = e.document.annotations[2].shadow.as_mut() {
            s.blur_radius = 15.0;
            s.offset_x = -6.0;
        }
        let views = [View::identity(), View { transform: Transform::from_row(1.5, 0.0, 0.0, 1.5, -7.3, -4.6), scale: 1.5 }];
        for view in views {
            for a in e.document.annotations.clone() {
                assert!(a.shadow.is_some(), "{:?} has no shadow", a.tool);
                let mut r = Renderer::new();
                let mut expected = Pixmap::new(300, 200).unwrap();
                expected.fill(Color::WHITE);
                let mut actual = expected.clone();
                whole_target_shadow(&mut r, &mut expected, &e, &a, view);
                r.draw(&mut actual, &e.document, [&a], view, &|a| e.step_radius(a));
                let differ = expected.pixels().iter().zip(actual.pixels()).filter(|(x, y)| x != y).count();
                assert_eq!(differ, 0, "{:?} at scale {}: {differ} pixels differ", a.tool, view.scale);
            }
        }
    }

    /// The spotlights drawn as they were before they were drawn in bands: the mask and both fills over the whole
    /// target at once.
    fn whole_target_spotlights(r: &mut Renderer, target: &mut Pixmap, document: &Document, spots: &[&Annotation], view: View) {
        let source = r.source(&document.image);
        let image = document.image_rect();
        let outside = tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_ltrb(image.left, image.top, image.right, image.bottom).unwrap());
        let mut mask = Mask::new(target.width(), target.height()).unwrap();
        let (mut darken, mut blur) = (0u8, 0.0f32);
        for a in spots {
            if let Kind::Spotlight { darken_opacity, blur: b, ellipse } = a.kind {
                darken = darken.max(darken_opacity);
                blur = blur.max(b);
                if let Some(p) = region_path(a.rect(), ellipse) {
                    mask.fill_path(&p, FillRule::Winding, true, view.transform);
                }
            }
        }
        mask.invert();
        if blur > 0.0 {
            let blurred = r.blurred(&source, blur);
            let paint = Paint { shader: Pattern::new(blurred.as_ref().as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::identity()), anti_alias: true, ..Default::default() };
            target.fill_path(&outside, &paint, FillRule::Winding, view.transform, Some(&mask));
        }
        target.fill_path(&outside, &solid(Rgba8::BLACK.with_alpha(darken)), FillRule::Winding, view.transform, Some(&mask));
    }

    #[test]
    fn banded_pattern_fills_are_at_most_a_level_apart() {
        // A magnifier's fill, large enough for the thread pool: a rectangle and an ellipse, zoomed about a center off the
        // pixel grid through views at 100% and zoomed with fractional offsets, drawn in bands and in one fill over the
        // whole target.
        let image = RgbaImage::from_fn(900, 700, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8, 255]));
        let source = effects::pixmap_from_rgba(900, 700, image.as_raw()).unwrap();
        let rect = Rect::new(60.5, 40.25, 840.0, 660.75);
        let c = rect.center();
        let views = [Transform::identity(), Transform::from_row(1.5, 0.0, 0.0, 1.5, -7.3, -4.6), Transform::from_row(0.75, 0.0, 0.0, 0.75, 12.25, 30.5), Transform::from_row(1.25, 0.0, 0.0, 1.25, -3.0, 2.0)];
        for zoom in [2.0f32, 3.5] {
            for view in views {
                let shader = view.pre_concat(Transform::from_row(zoom, 0.0, 0.0, zoom, c.x - c.x * zoom, c.y - c.y * zoom));
                for ellipse in [false, true] {
                    for quality in [FilterQuality::Bilinear, FilterQuality::Bicubic] {
                        let path = region_path(rect, ellipse).unwrap().transform(view).unwrap();
                        let mut whole = Pixmap::new(1100, 900).unwrap();
                        whole.fill(Color::WHITE);
                        let mut banded = whole.clone();
                        let paint = Paint { shader: Pattern::new(source.as_ref(), SpreadMode::Pad, quality, 1.0, shader), anti_alias: true, ..Default::default() };
                        whole.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                        fill_pattern_in_bands(&mut banded, &path, &source, quality, shader);
                        let channels = |p: &tiny_skia::PremultipliedColorU8| [p.red(), p.green(), p.blue(), p.alpha()];
                        let diffs: Vec<u8> = whole.pixels().iter().zip(banded.pixels()).map(|(x, y)| channels(x).iter().zip(channels(y)).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)).collect();
                        let (apart, differ) = (diffs.iter().max().copied().unwrap_or(0), diffs.iter().filter(|&&d| d > 0).count());
                        // Which pixels come out a level apart depends on where the bands start, and so on the machine:
                        // `par_bands` makes up to two bands for each of the pool's min(cores, 6) threads, fewer for a
                        // small fill. Measured on x86 with 1 to 6 threads: at most 1,070 of the target's 990K pixels,
                        // never more than one level apart, and none at 100% with a 2x zoom, where the pattern's
                        // transform is exact; arm64 with 3 threads gave the same 1,070. A band's pattern 1/256 pixel off
                        // still stays within a level but makes 229K pixels differ, so the count is what catches it.
                        let limit = if view == Transform::identity() && zoom == 2.0 { 0 } else { 5_000 };
                        assert!(apart <= 1 && differ <= limit, "zoom {zoom}, view {view:?}, ellipse {ellipse}, {quality:?}: {differ} pixels up to {apart} levels apart");
                    }
                }
            }
        }
    }

    #[test]
    fn stroke_outlines_draw_what_stroke_path_draws() {
        let rect = Rect::new(20.5, 30.25, 260.0, 190.75);
        let glyphs = text::engine()
            .lock()
            .unwrap()
            .outline(&text::TextSpec { text: "Stroke 8", family: "Segoe UI", size: 48.0, bold: true, italic: false }, None, text::LineAlign::Left)
            .path
            .unwrap()
            .transform(Transform::from_translate(30.0, 40.0))
            .unwrap();
        let paths = [shapes::rounded_rect(rect, 6.0).unwrap(), shapes::ellipse(rect).unwrap(), glyphs];
        let dashed = tiny_skia::Stroke { width: 4.0, dash: tiny_skia::StrokeDash::new(vec![8.0, 4.0], 0.0), ..Default::default() };
        let strokes = [
            tiny_skia::Stroke { width: 4.0, miter_limit: 10.0, ..Default::default() },
            tiny_skia::Stroke { width: 8.0, line_join: tiny_skia::LineJoin::Round, ..Default::default() },
            dashed,
            // Hairlines at 100%, not at 150%.
            tiny_skia::Stroke { width: 0.8, ..Default::default() },
        ];
        let transforms = [
            Transform::identity(),
            Transform::from_row(1.5, 0.0, 0.0, 1.5, -7.3, 4.6),
            Transform::from_row(0.75, 0.0, 0.0, 0.75, 12.25, 30.5).pre_concat(Transform::from_rotate_at(30.0, 140.0, 110.0)),
        ];
        let paint = solid(Rgba8::argb(0xc0ff2040));
        for path in &paths {
            for stroke in &strokes {
                for t in transforms {
                    let mut expected = Pixmap::new(420, 320).unwrap();
                    expected.stroke_path(path, &paint, stroke, t, None);
                    let mut drawn = Pixmap::new(420, 320).unwrap();
                    // Made for the transform without its offset, as for a shadow.
                    StrokeOutline::new(path, stroke, t.post_translate(3.0, -5.0)).draw(&mut drawn, path, stroke, &paint, t, None);
                    assert!(expected.data() == drawn.data(), "{stroke:?} through {t:?}");
                }
            }
        }
    }

    #[test]
    fn text_is_drawn_as_without_the_caches() {
        // Text laid out and stroked once, from the caches, against laying out and stroking every time: in a box larger
        // than the text and in one that cuts it, turned or not, at 100% and zoomed, with and without an outline.
        let document = Document::new(RgbaImage::new(500, 400));
        let style = sharex_annotate::TextStyle {
            color: Rgba8::argb(0xffffffff),
            font_family: "Segoe UI".into(),
            font_size: 40.0,
            bold: true,
            italic: false,
            alignment: sharex_annotate::TextAlignment::Center,
        };
        let text = "Cached text";
        let views = [View::identity(), View::new(1.5, 10.3, 7.6)];
        let mut r = Renderer::new();
        for (w, h) in [(320.0, 120.0), (150.0, 40.0)] {
            for rotation in [0.0, 25.0] {
                for stroke_width in [0.0, 6.0] {
                    for view in views {
                        let mut a = Annotation::new(EditorTool::Text, Kind::Text { text: text.into(), style: style.clone() }, Point::new(60.0, 80.0));
                        a.end = Point::new(60.0 + w, 80.0 + h);
                        a.rotation = rotation;
                        a.stroke_width = stroke_width;
                        a.stroke_color = Rgba8::argb(0xff2050e0);
                        let mut drawn = Pixmap::new(800, 640).unwrap();
                        // Twice, the second from the caches.
                        r.draw(&mut drawn, &document, [&a], view, &|_| 0.0);
                        drawn.fill(Color::TRANSPARENT);
                        r.draw(&mut drawn, &document, [&a], view, &|_| 0.0);

                        let mut expected = Pixmap::new(800, 640).unwrap();
                        let c = a.rect().center();
                        let transform = view.transform.pre_concat(if rotation != 0.0 { Transform::from_rotate_at(rotation, c.x, c.y) } else { Transform::identity() });
                        let (path, clip) = text_layout_with(&a, |max_width| Arc::new(text::engine().lock().unwrap_or_else(|e| e.into_inner()).outline(&text_spec(text, &style), max_width, line_align(style.alignment)))).unwrap();
                        let mask = clip_mask(&expected, &clip, transform);
                        if stroke_width > 0.0 {
                            let stroke = tiny_skia::Stroke { width: stroke_width, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
                            expected.stroke_path(&path, &solid(a.stroke_color), &stroke, transform, mask.as_ref());
                        }
                        expected.fill_path(&path, &solid(style.color), FillRule::Winding, transform, mask.as_ref());
                        assert!(expected.data() == drawn.data(), "{w} x {h}, rotated {rotation}, outline {stroke_width}, {view:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn banded_image_fills_on_screen_stay_close_to_one_fill() {
        // An effect's processed region (sharp 8 px cells, as a pixelate makes) and an image, filled through views at
        // 100%, zoomed with fractional offsets and out, as on screen (in bands) and as exported (one fill).
        let cells = RgbaImage::from_fn(900, 700, |x, y| {
            let (cx, cy) = (x / 8, y / 8);
            image::Rgba([(cx * 53 % 256) as u8, (cy * 97 % 256) as u8, ((cx ^ cy) * 31 % 256) as u8, 255])
        });
        let source = effects::pixmap_from_rgba(900, 700, cells.as_raw()).unwrap();
        let rect = Rect::new(60.5, 40.25, 840.0, 660.75);
        let views = [
            Transform::identity(),
            Transform::from_translate(-7.0, 3.0),
            Transform::from_row(1.5, 0.0, 0.0, 1.5, -7.3, -4.6),
            Transform::from_row(2.0, 0.0, 0.0, 2.0, -100.5, -60.25),
            Transform::from_row(0.75, 0.0, 0.0, 0.75, 12.25, 30.5),
            Transform::from_row(1.25, 0.0, 0.0, 1.25, -3.0, 2.0),
        ];
        for view in views {
            for ellipse in [false, true] {
                for (quality, offset) in [(FilterQuality::Nearest, (40.0, 30.0)), (FilterQuality::Bilinear, (0.0, 0.0))] {
                    let path = region_path(rect, ellipse).unwrap();
                    let device = view.pre_translate(offset.0, offset.1);
                    let mut exact = Pixmap::new(1100, 900).unwrap();
                    exact.fill(Color::WHITE);
                    let mut banded = exact.clone();
                    fill_image(&mut exact, &path, view, &source, quality, device, true);
                    fill_image(&mut banded, &path, view, &source, quality, device, false);
                    let channels = |p: &tiny_skia::PremultipliedColorU8| [p.red(), p.green(), p.blue(), p.alpha()];
                    let diffs: Vec<u8> = exact.pixels().iter().zip(banded.pixels()).map(|(x, y)| channels(x).iter().zip(channels(y)).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)).collect();
                    let (apart, differ) = (diffs.iter().max().copied().unwrap_or(0), diffs.iter().filter(|&&d| d > 0).count());
                    // Measured: effects (nearest) the same in every pixel; scaled images (bilinear) up to 12K of 990K
                    // pixels a level apart, none at 100% or 200%.
                    let limit = if quality == FilterQuality::Nearest { 0 } else { 1 };
                    assert!(apart <= limit, "view {view:?}, ellipse {ellipse}, {quality:?}: {differ} pixels up to {apart} levels apart");
                }
            }
        }
    }

    #[test]
    fn banded_spotlights_match_the_whole_target() {
        // Large enough to draw in bands on the thread pool: two overlapping spotlights, one an ellipse, at 100% with and
        // without a whole-pixel offset, zoomed in and out with fractional offsets, with and without blur.
        let image = RgbaImage::from_fn(900, 700, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8, 255]));
        let document = Document::new(image);
        let views = [
            View::identity(),
            View { transform: Transform::from_translate(-7.0, 12.0), scale: 1.0 },
            View { transform: Transform::from_row(1.5, 0.0, 0.0, 1.5, -7.3, -4.6), scale: 1.5 },
            View { transform: Transform::from_row(0.75, 0.0, 0.0, 0.75, 12.25, 30.5), scale: 0.75 },
        ];
        for blur in [0.0, 6.0] {
            let mut spots = Vec::new();
            for (start, end, ellipse) in [(Point::new(120.5, 80.0), Point::new(520.0, 390.25), false), (Point::new(400.0, 300.0), Point::new(780.0, 640.0), true)] {
                let mut a = Annotation::new(EditorTool::Spotlight, Kind::Spotlight { darken_opacity: 180, blur, ellipse }, start);
                a.end = end;
                spots.push(a);
            }
            for view in views {
                let mut r = Renderer::new();
                let mut expected = Pixmap::new(1000, 800).unwrap();
                expected.fill(Color::from_rgba8(30, 160, 90, 255));
                let mut actual = expected.clone();
                whole_target_spotlights(&mut r, &mut expected, &document, &spots.iter().collect::<Vec<_>>(), view);
                r.draw(&mut actual, &document, &spots, view, &|_| 0.0);
                let channels = |p: &tiny_skia::PremultipliedColorU8| [p.red(), p.green(), p.blue(), p.alpha()];
                let apart = expected.pixels().iter().zip(actual.pixels()).map(|(x, y)| channels(x).iter().zip(channels(y)).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)).max().unwrap_or(0);
                // At 100% every pixel; zoomed, the blurred image may be sampled a level apart.
                let allowed = if view.scale == 1.0 || blur == 0.0 { 0 } else { 1 };
                assert!(apart <= allowed, "blur {blur} at scale {}: pixels {apart} levels apart", view.scale);
            }
        }
    }

    #[test]
    fn cached_shadows_match_fresh_ones() {
        // Frames of a drag at 100% and 150% (whole and sub-pixel moves), a recolor, a resize and a different shape of
        // the same size, each drawn with whatever the cache holds from the frames before and again with it emptied.
        let mut e = Editor::new(RgbaImage::new(400, 300), EditorOptions::default());
        e.options.shadow = true;
        for (tool, a, b) in [(EditorTool::Rectangle, Point::new(60.0, 50.0), Point::new(260.0, 180.0)), (EditorTool::Ellipse, Point::new(280.0, 40.0), Point::new(380.0, 170.0))] {
            e.set_tool(tool);
            e.press(a, Modifiers::default());
            e.drag(b, Modifiers::default());
            e.release(b, Modifiers::default());
        }
        let rect = e.document.annotations[0].clone();
        let mut frames = Vec::new();
        for scale in [1.0f32, 1.5] {
            for dx in 0..4 {
                frames.push((rect.clone(), View { transform: Transform::from_row(scale, 0.0, 0.0, scale, dx as f32 * scale, 0.0), scale }));
            }
        }
        let mut recolored = rect.clone();
        recolored.stroke_color = Rgba8::rgb(0x20C040);
        frames.push((recolored, View::identity()));
        let mut resized = rect.clone();
        resized.shadow.as_mut().unwrap().blur_radius = 9.0;
        frames.push((resized, View::identity()));
        frames.push((e.document.annotations[1].clone(), View::identity()));
        frames.push((rect, View::identity()));
        // Rectangles and ellipses have no step radius, so the drawing needs only the document, which another thread
        // can share.
        let document = &e.document;
        // The target holds the shadow at 150% whole, as the editor's target holds the annotation's area; a shadow cut
        // by the target's edge changes size as it moves, and isn't the same coverage.
        let draw = |a: &Annotation, view: View| {
            let mut target = Pixmap::new(640, 480).unwrap();
            target.fill(Color::WHITE);
            Renderer::new().draw(&mut target, document, [a], view, &|_| 0.0);
            target
        };
        let hits_before = SHADOW_HITS.get();
        for (i, (a, view)) in frames.iter().enumerate() {
            let cached = draw(a, *view);
            // A new thread starts with an empty cache.
            let fresh = std::thread::scope(|s| s.spawn(|| draw(a, *view)).join().unwrap());
            assert!(cached == fresh, "frame {i} differs from a fresh blur");
        }
        // 1x moves 1 to 3, 1.5x moves 2 and 3, the recolor and the last frame.
        assert!(SHADOW_HITS.get() - hits_before >= 7, "{} cache hits", SHADOW_HITS.get() - hits_before);
    }

    /// An arrow whose style changes between frames, drawn by a renderer that holds the strokes and shadows of the
    /// styles before, has the shadow of its new style: the arrow's own body blurred, at 100% and at 200% (#1590).
    #[test]
    fn an_arrow_switched_to_another_style_has_the_shadow_of_that_style() {
        let mut e = Editor::new(RgbaImage::new(400, 300), EditorOptions::default());
        e.options.shadow = true;
        e.set_tool(EditorTool::Arrow);
        e.press(Point::new(60.0, 150.0), Modifiers::default());
        e.drag(Point::new(190.0, 150.0), Modifiers::default());
        e.release(Point::new(190.0, 150.0), Modifiers::default());
        let mut a = e.document.annotations[0].clone();
        assert!(a.shadow.is_some());
        for view in [View::identity(), View { transform: Transform::from_scale(2.0, 2.0), scale: 2.0 }] {
            let mut r = Renderer::new();
            for style in [ArrowStyle::Classic, ArrowStyle::Line, ArrowStyle::Modern, ArrowStyle::Line, ArrowStyle::Double, ArrowStyle::Basic, ArrowStyle::Line] {
                if let Kind::Arrow { style: s, .. } = &mut a.kind {
                    *s = style;
                }
                // The whole image at the view's scale, so the arrow and its shadow are never cut.
                let mut expected = Pixmap::new((400.0 * view.scale) as u32, (300.0 * view.scale) as u32).unwrap();
                expected.fill(Color::WHITE);
                let mut actual = expected.clone();
                whole_target_shadow(&mut Renderer::new(), &mut expected, &e, &a, view);
                r.draw(&mut actual, &e.document, [&a], view, &|_| 0.0);
                let differ = expected.pixels().iter().zip(actual.pixels()).filter(|(x, y)| x != y).count();
                assert_eq!(differ, 0, "{style:?} at scale {}: {differ} pixels differ", view.scale);
            }
        }
    }

    #[test]
    fn large_shadows_match_blurring_the_whole_target() {
        // Shadows big enough to blur and composite on the thread pool, drawn one after another on this thread so each
        // reuses the memory the one before kept, smaller after larger and larger after smaller.
        let mut e = Editor::new(RgbaImage::new(900, 700), EditorOptions::default());
        e.options.shadow = true;
        // Each press is outside the shapes drawn before it, so it draws rather than selects.
        for (a, b) in [(Point::new(300.0, 200.0), Point::new(420.0, 300.0)), (Point::new(40.0, 30.0), Point::new(860.0, 650.0)), (Point::new(20.0, 60.0), Point::new(880.0, 690.0))] {
            e.set_tool(EditorTool::Rectangle);
            e.press(a, Modifiers::default());
            e.drag(b, Modifiers::default());
            e.release(b, Modifiers::default());
        }
        assert_eq!(e.document.annotations.len(), 3);
        e.document.annotations[1].fill_color = Rgba8::rgb(0x2080FF);
        if let Some(s) = e.document.annotations[2].shadow.as_mut() {
            s.blur_radius = 30.0;
            s.color = Rgba8::argb(0xC0103050);
        }
        for i in [1, 0, 2] {
            let a = e.document.annotations[i].clone();
            let mut r = Renderer::new();
            let mut expected = Pixmap::new(900, 700).unwrap();
            expected.fill(Color::WHITE);
            let mut actual = expected.clone();
            whole_target_shadow(&mut r, &mut expected, &e, &a, View::identity());
            r.draw(&mut actual, &e.document, [&a], View::identity(), &|a| e.step_radius(a));
            let differ = expected.pixels().iter().zip(actual.pixels()).filter(|(x, y)| x != y).count();
            assert_eq!(differ, 0, "{differ} pixels differ");
        }
    }

    #[test]
    fn speech_balloon_is_one_outlined_figure() {
        let mut image = RgbaImage::new(160, 160);
        image.pixels_mut().for_each(|p| *p = image::Rgba([255, 255, 255, 255]));
        let mut e = Editor::new(image, EditorOptions::default());
        e.options.speech_balloon_border_color = Rgba8::BLACK;
        e.options.speech_balloon_fill_color = Rgba8::rgb(0x00FF00);
        e.options.corner_radius = 0;
        e.options.shadow = false;
        e.set_tool(EditorTool::SpeechBalloon);
        e.press(Point::new(20.0, 20.0), Modifiers::default());
        e.release(Point::new(20.0, 20.0), Modifiers::default());
        e.finish_text_edit("", |_| (0.0, 0.0));
        // Resized to 100 x 60, as with its handles; the tail stays under the body.
        let id = e.selected().unwrap().id;
        let a = e.document.find_mut(id).unwrap();
        let previous = a.rect();
        a.end = Point::new(120.0, 80.0);
        a.resize_balloon_tail(previous);
        let mut r = Renderer::new();
        let out = r.flatten(&e.document, &|a| e.step_radius(a));
        let green = [0, 255, 0, 255];
        // Body and tail are filled (the tail is narrow: its 4px border fills it 10px above the tip).
        assert_eq!(out.get_pixel(70, 50).0, green);
        assert_eq!(out.get_pixel(70, 88).0, green);
        assert_eq!(out.get_pixel(70, 105).0, [0, 0, 0, 255]);
        // No stroke where the tail joins the body, a stroke on the body edge beside it.
        assert_eq!(out.get_pixel(70, 80).0, green);
        assert_eq!(out.get_pixel(30, 80).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(30, 95).0, [255, 255, 255, 255]);
    }
}

#[cfg(test)]
mod pattern_tests {
    use super::*;

    #[test]
    fn images_land_on_their_rectangle_under_an_offset_view() {
        let mut e = sharex_annotate::Editor::new(image::RgbaImage::new(100, 100), sharex_annotate::EditorOptions::default());
        // A transparent image with one opaque pixel: edge padding cannot hide an offset.
        let mut img = image::RgbaImage::new(8, 8);
        img.put_pixel(3, 5, image::Rgba([255, 0, 0, 255]));
        e.insert_image(img, sharex_annotate::Point::new(30.0, 40.0), sharex_annotate::EditorTool::Image, None);
        let mut r = Renderer::new();
        let mut pm = Pixmap::new(20, 20).unwrap();
        r.draw(&mut pm, &e.document, &e.document.annotations, View::new(1.0, 26.0, 33.0), &|_| 0.0);
        let opaque: Vec<(u32, u32)> = (0..400).filter(|i| pm.pixels()[*i as usize].alpha() > 200).map(|i| (i % 20, i / 20)).collect();
        assert_eq!(opaque, vec![(30 + 3 - 26, 40 + 5 - 33)]);
    }
}

#[cfg(test)]
mod spotlight_tests {
    use super::*;
    use sharex_annotate::{Annotation, EditorTool, Point};

    #[test]
    fn overlapping_spotlights_stay_lit_together() {
        let mut e = sharex_annotate::Editor::new(image::RgbaImage::new(100, 60), sharex_annotate::EditorOptions::default());
        for (x0, x1) in [(10.0, 50.0), (30.0, 70.0)] {
            let mut a = Annotation::new(EditorTool::Spotlight, Kind::Spotlight { darken_opacity: 200, blur: 0.0, ellipse: false }, Point::new(x0, 10.0));
            a.end = Point::new(x1, 50.0);
            e.document.annotations.push(a);
        }
        let mut r = Renderer::new();
        let mut pm = Pixmap::new(100, 60).unwrap();
        r.draw(&mut pm, &e.document, &e.document.annotations, View::identity(), &|_| 0.0);
        let alpha = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha();
        // Outside both: dark. Inside one, and where they overlap: lit.
        assert_eq!(alpha(5, 30), 200);
        assert_eq!(alpha(20, 30), 0);
        assert_eq!(alpha(40, 30), 0);
        assert_eq!(alpha(60, 30), 0);
    }
}

#[cfg(test)]
mod emoji_cache_tests {
    use super::*;

    fn cache(sizes: &[u32]) -> HashMap<EmojiKey, Arc<Pixmap>> {
        sizes.iter().map(|&s| (("1f600".to_string(), s, 1f32.to_bits()), Arc::new(Pixmap::new(s, s).unwrap()))).collect()
    }

    #[test]
    fn resizing_reuses_a_near_drawing() {
        let c = cache(&[100, 160, 400]);
        // The smallest one at least as large wins.
        assert_eq!(nearest_emoji(&c, "1f600", 150, 1.0).unwrap().width(), 160);
        assert_eq!(nearest_emoji(&c, "1f600", 90, 1.0).unwrap().width(), 100);
        // A little smaller is enlarged when nothing larger fits.
        assert_eq!(nearest_emoji(&c, "1f600", 450, 1.0).unwrap().width(), 400);
        // Too far either way, another emoji, or another scale (another padding): drawn again.
        assert!(nearest_emoji(&c, "1f600", 40, 1.0).is_none());
        assert!(nearest_emoji(&c, "1f600", 600, 1.0).is_none());
        assert!(nearest_emoji(&c, "1f44d", 160, 1.0).is_none());
        assert!(nearest_emoji(&c, "1f600", 160, 2.0).is_none());
    }

    /// A drag that grows an emoji from 100 to 300 pixels draws it a few times, not once per size.
    #[test]
    fn a_resize_drag_draws_the_emoji_a_few_times() {
        let mut r = Renderer::default();
        for size in 100..=300 {
            r.emoji_pixmap("1f600", size, 1.0, true);
        }
        let drawn = r.emoji.len();
        assert!((1..=6).contains(&drawn), "{drawn}");
        // The exact size once the drag ends.
        let p = r.emoji_pixmap("1f600", 300, 1.0, false);
        assert!(p.is_none() || p.unwrap().width() == 300);
    }

    /// The same side drawn at another scale has another padding, so it is drawn again rather than taken from the cache.
    #[test]
    fn a_drawing_at_another_scale_is_not_reused() {
        let mut r = Renderer::default();
        let Some(canvas) = r.emoji_pixmap("1f600", 160, 2.0, false) else { return };
        let saved = r.emoji_pixmap("1f600", 160, 1.0, false).unwrap();
        assert!(!Arc::ptr_eq(&canvas, &saved));
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;
    use sharex_annotate::{EditorTool, TextAlignment, TextStyle};

    fn text(s: &str, alignment: TextAlignment) -> Annotation {
        let style = TextStyle { color: Rgba8::WHITE, font_family: "Segoe UI".into(), font_size: 30.0, bold: false, italic: false, alignment };
        let (w, h) = text_natural_size(s, &style, 4.0);
        let mut a = Annotation::new(EditorTool::Text, Kind::Text { text: s.into(), style }, Point::new(40.0, 50.0));
        a.end = Point::new(40.0 + w.max(10.0), 50.0 + h.max(10.0));
        a.stroke_width = 4.0;
        a
    }

    #[test]
    fn the_caret_is_placed_on_the_drawn_text() {
        let a = text("Hello\nworld", TextAlignment::Left);
        let caret = text_caret(&a).unwrap();
        let lines = &caret.layout.lines;
        assert_eq!(lines.iter().map(|l| (l.start, l.end)).collect::<Vec<_>>(), vec![(0, 5), (6, 11)]);
        assert_eq!(caret.layout.caret(0).0, 0.0);
        assert!(caret.layout.caret(5).0 > caret.layout.caret(1).0);
        assert_eq!(caret.layout.caret(6).1, lines[1].top);
        // The drawn glyphs are in the caret layout's box.
        let Kind::Text { text: s, style } = &a.kind else { unreachable!() };
        let (path, _) = text_layout_with(&a, |w| Arc::new(text::engine().lock().unwrap_or_else(|e| e.into_inner()).outline(&text_spec(s, style), w, line_align(style.alignment)))).unwrap();
        let b = path.bounds();
        assert!(b.left() >= caret.origin.x - 1.0 && b.left() < caret.origin.x + 10.0, "{b:?} {:?}", caret.origin);
        assert!(b.top() >= caret.origin.y && b.bottom() <= caret.origin.y + caret.layout.height, "{b:?} {:?}", caret.origin);
        // Every caret stop is found again where it is shown.
        for l in lines {
            for &(offset, x) in &l.stops {
                assert_eq!(caret.layout.hit(x + 0.1, l.top + l.height / 2.0), offset);
            }
        }
    }

    #[test]
    fn a_new_line_and_no_text_have_a_line_for_the_caret() {
        let a = text("ab\n", TextAlignment::Left);
        let caret = text_caret(&a).unwrap();
        let line = 30.0 * text::LINE_HEIGHT;
        assert_eq!(caret.layout.lines.len(), 2);
        assert_eq!(caret.layout.height, 2.0 * line);
        assert_eq!(caret.layout.caret(3), (0.0, line, line));
        // A started line makes the text's box a line taller, before anything is typed on it.
        let Kind::Text { style, .. } = &a.kind else { unreachable!() };
        assert_eq!(text_natural_size("ab\n", style, 4.0).1 - text_natural_size("ab", style, 4.0).1, line);
        // The text stays at the top of its box, where it was.
        assert_eq!(caret.origin.y, text_caret(&text("ab", TextAlignment::Left)).unwrap().origin.y);
        let caret = text_caret(&text("", TextAlignment::Center)).unwrap();
        assert_eq!(caret.layout.lines.len(), 1);
        assert_eq!(caret.layout.caret(0).1, 0.0);
    }

    #[test]
    fn a_selection_covers_its_lines_and_selected_empty_lines() {
        let caret = text_caret(&text("ab\n\ncd", TextAlignment::Left)).unwrap();
        let rects = caret.layout.selection(0..6);
        assert_eq!(rects.len(), 3);
        assert!(rects.iter().all(|r| r.2 > r.0));
        assert!(caret.layout.selection(1..1).is_empty());
        // Only "b": one rectangle, from the caret after "a" to the caret after "b".
        assert_eq!(caret.layout.selection(1..2), vec![(caret.layout.caret(1).0, 0.0, caret.layout.caret(2).0, 30.0 * text::LINE_HEIGHT)]);
    }

    #[test]
    fn a_click_past_a_wrapped_line_stays_on_it() {
        let mut a = Annotation::new(EditorTool::SpeechBalloon, Kind::SpeechBalloon {
            text: "aaaaaaaaaaaaaaaa".into(),
            style: TextStyle { color: Rgba8::WHITE, font_family: "Segoe UI".into(), font_size: 30.0, bold: false, italic: false, alignment: TextAlignment::Left },
            corner_radius: 0.0, tail: None, tail_placed: false, tail_enabled: false,
        }, Point::new(0.0, 0.0));
        a.end = Point::new(120.0, 300.0);
        let caret = text_caret(&a).unwrap();
        let lines = &caret.layout.lines;
        assert!(lines.len() > 1 && lines[1].start == lines[0].end, "{lines:?}");
        let hit = caret.layout.hit(1000.0, lines[0].top + 1.0);
        assert!(hit < lines[0].end);
        assert_eq!(caret.layout.line_of(hit), 0);
    }

    #[test]
    fn centered_lines_and_turned_text_map_both_ways() {
        let mut a = text("a\nlonger line", TextAlignment::Center);
        assert!(text_caret(&a).unwrap().layout.caret(0).0 > 0.0);
        a.rotation = 30.0;
        let caret = text_caret(&a).unwrap();
        let (x, y) = caret.to_layout(caret.to_image(12.0, 7.0));
        assert!((x - 12.0).abs() < 1e-3 && (y - 7.0).abs() < 1e-3);
    }

    #[test]
    fn text_balloon_and_step_render_proportionally_when_family_is_missing() {
        let has_proportional = text::font_database()
            .faces()
            .any(|f| !f.monospaced && !f.post_script_name.contains("Emoji") && f.families.first().is_some_and(|(n, _)| !n.starts_with('.')));
        if !has_proportional {
            return;
        }
        for family in ["Segoe UI", "Missing Test Font Family"] {
            let style = TextStyle {
                color: Rgba8::BLACK,
                font_family: family.into(),
                font_size: 36.0,
                bold: true,
                italic: false,
                alignment: TextAlignment::Center,
            };
            // Text natural size, speech balloon styled measurement and step measurement all use proportional widths.
            let (narrow_text, _) = text_natural_size("iiii", &style, 0.0);
            let (wide_text, _) = text_natural_size("WWWW", &style, 0.0);
            assert!(wide_text > narrow_text * 1.5, "{family}: text wide={wide_text}, narrow={narrow_text}");

            let (narrow_balloon, _) = EngineMeasure.measure_styled("iiii", &style);
            let (wide_balloon, _) = EngineMeasure.measure_styled("WWWW", &style);
            assert!(wide_balloon > narrow_balloon * 1.5, "{family}: balloon wide={wide_balloon}, narrow={narrow_balloon}");

            let (narrow_step, _) = EngineMeasure.measure("iiii", 30.0, true);
            let (wide_step, _) = EngineMeasure.measure("WWWW", 30.0, true);
            assert!(wide_step > narrow_step * 1.5, "step wide={wide_step}, narrow={narrow_step}");

            // Flatten draws text, speech balloon and step annotations cleanly with the fallback font.
            let mut image = RgbaImage::new(400, 300);
            image.pixels_mut().for_each(|p| *p = image::Rgba([255, 255, 255, 255]));
            let mut doc = Document::new(image);

            let mut text_ann = Annotation::new(EditorTool::Text, Kind::Text { text: "Hello".into(), style: style.clone() }, Point::new(20.0, 20.0));
            let (tw, th) = text_natural_size("Hello", &style, 0.0);
            text_ann.end = Point::new(20.0 + tw, 20.0 + th);
            text_ann.stroke_width = 0.0;
            doc.annotations.push(text_ann);

            let mut balloon = Annotation::new(
                EditorTool::SpeechBalloon,
                Kind::SpeechBalloon {
                    text: "Balloon".into(),
                    style: style.clone(),
                    corner_radius: 8.0,
                    tail: None,
                    tail_placed: false,
                    tail_enabled: false,
                },
                Point::new(20.0, 110.0),
            );
            balloon.end = Point::new(240.0, 200.0);
            balloon.fill_color = Rgba8::WHITE;
            balloon.stroke_width = 0.0;
            doc.annotations.push(balloon);

            let mut step = Annotation::new(
                EditorTool::Step,
                Kind::Step {
                    number: 12,
                    step_type: sharex_annotate::StepType::Numeric,
                    text: style,
                    tail: None,
                    tail_enabled: false,
                },
                Point::new(320.0, 150.0),
            );
            step.fill_color = Rgba8::WHITE;
            step.stroke_width = 0.0;
            doc.annotations.push(step);

            let mut renderer = Renderer::new();
            let out = renderer.flatten(&doc, &|_| 28.0);
            let has_ink = |x0: u32, y0: u32, x1: u32, y1: u32| {
                (y0..y1).any(|y| (x0..x1).any(|x| out.get_pixel(x, y).0 != [255, 255, 255, 255]))
            };
            assert!(has_ink(20, 20, 220, 100), "{family}: text drew no ink");
            assert!(has_ink(20, 110, 240, 200), "{family}: balloon text drew no ink");
            assert!(has_ink(290, 120, 350, 180), "{family}: step number drew no ink");
        }
    }
}

#[cfg(test)]
mod pixelate_tests {
    use super::*;
    use sharex_annotate::EditorTool;

    /// A pixelate shows the same cells at rest as while it is dragged over the whole-image copy, wherever it is: its
    /// cells sit on the image's grid, so moving it doesn't change the blocks under it.
    #[test]
    fn a_pixelate_at_rest_matches_the_dragged_one() {
        let noise = RgbaImage::from_fn(230, 170, |x, y| {
            let v = x.wrapping_mul(2654435761).wrapping_add(y.wrapping_mul(40503)).wrapping_mul(97);
            image::Rgba([(v >> 3) as u8, (v >> 11) as u8, (v >> 19) as u8, 255])
        });
        let document = Document::new(noise);
        let rects = [(10.0, 12.0, 90.0, 70.0), (13.5, 7.25, 101.0, 66.75), (150.0, 100.0, 230.0, 170.0), (-20.0, -5.0, 47.0, 33.0), (3.0, 4.0, 5.0, 6.0)];
        for amount in [1.0, 4.0, 7.0, 10.0, 15.5] {
            for (l, t, r, b) in rects {
                for (ellipse, rotation) in [(false, 0.0), (true, 0.0), (false, 30.0)] {
                    let mut a = Annotation::new(EditorTool::Pixelate, Kind::Pixelate { amount, ellipse }, Point::new(l, t));
                    a.end = Point::new(r, b);
                    a.rotation = rotation;
                    let mut rest = Pixmap::new(230, 170).unwrap();
                    let mut dragged = rest.clone();
                    let mut renderer = Renderer::new();
                    renderer.draw(&mut rest, &document, [&a], View::identity(), &|_| 0.0);
                    renderer.set_interacting(Some(a.id));
                    renderer.draw(&mut dragged, &document, [&a], View::identity(), &|_| 0.0);
                    let differ = rest.pixels().iter().zip(dragged.pixels()).filter(|(x, y)| x != y).count();
                    assert_eq!(differ, 0, "amount {amount}, {:?}, ellipse {ellipse}, rotated {rotation}", (l, t, r, b));
                }
            }
        }
    }

    #[test]
    fn a_rotated_highlight_at_rest_matches_the_dragged_one() {
        let document = Document::new(RgbaImage::from_fn(200, 200, |x, y| image::Rgba([(x * 7) as u8, (y * 11) as u8, (x * y) as u8, 255])));
        for rotation in [0.0, 30.0, 90.0] {
            let mut a = Annotation::new(EditorTool::Highlight, Kind::Highlight, Point::new(20.0, 80.0));
            a.end = Point::new(180.0, 120.0);
            a.fill_color = Rgba8::rgb(0xFFFF00);
            a.rotation = rotation;
            let mut rest = Pixmap::new(200, 200).unwrap();
            let mut dragged = rest.clone();
            let mut renderer = Renderer::new();
            renderer.draw(&mut rest, &document, [&a], View::identity(), &|_| 0.0);
            renderer.set_interacting(Some(a.id));
            renderer.draw(&mut dragged, &document, [&a], View::identity(), &|_| 0.0);
            assert!(rest == dragged, "rotated {rotation}");
        }
    }

    #[test]
    fn a_transparent_border_casts_no_shadow() {
        let document = Document::new(RgbaImage::new(200, 200));
        let shadow = |width: f32, border: Rgba8| {
            let kind = Kind::SpeechBalloon { text: String::new(), style: sharex_annotate::EditorOptions::default().text_style_for(EditorTool::SpeechBalloon), corner_radius: 4.0, tail: None, tail_placed: false, tail_enabled: false };
            let mut a = Annotation::new(EditorTool::SpeechBalloon, kind, Point::new(60.0, 60.0));
            a.end = Point::new(140.0, 120.0);
            a.fill_color = Rgba8::WHITE;
            a.stroke_color = border;
            a.stroke_width = width;
            a.shadow = Some(Default::default());
            let mut target = Pixmap::new(200, 200).unwrap();
            Renderer::new().draw(&mut target, &document, [&a], View::identity(), &|_| 0.0);
            target
        };
        assert!(shadow(4.0, Rgba8::TRANSPARENT) == shadow(0.0, Rgba8::TRANSPARENT));
        assert!(shadow(4.0, Rgba8::BLACK) != shadow(0.0, Rgba8::BLACK));
    }

    #[test]
    fn pixelate_bounds_grow_out_to_whole_cells() {
        let r = |x, y, width, height| IntRect { x, y, width, height };
        assert_eq!(pixelate_bounds(r(13, 7, 88, 60), 10.0), r(10, 0, 100, 70));
        assert_eq!(pixelate_bounds(r(-3, -12, 5, 4), 10.0), r(-10, -20, 20, 20));
        assert_eq!(pixelate_bounds(r(20, 30, 40, 10), 10.0), r(20, 30, 40, 10));
        assert_eq!(pixelate_bounds(r(5, 6, 7, 8), 1.0), r(5, 6, 7, 8));
    }
}
