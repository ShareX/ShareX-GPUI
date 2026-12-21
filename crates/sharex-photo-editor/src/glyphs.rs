//! Text drawn as Skia's CPU text drawing draws a `DrawText` run (`SkGlyphRunListPainterCPU::drawForBitmapDevice`,
//! Skia m119 as SkiaSharp 3.119 builds it).
//!
//! - Text whose matrix maps an axis longer than 256 px, or drawn through a perspective transform, is drawn from its
//!   outlines (`SkStrikeSpec::ShouldDrawAsPath`); fake bold then grows each glyph by a 32nd of the size, as the 64 px
//!   path strike does.
//! - Otherwise each glyph is a mask from a strike (`SkStrikeSpec::MakeMask`). Where the system scaler context draws
//!   masks (`crate::sys::strike`: DirectWrite on Windows), it gives the mask; fake bold glyphs, and glyphs it gives no
//!   mask for, are made from the outline instead (`SkScalerContext::GenerateImageFromPath`), stroked and filled into a
//!   mask. Positions are rounded to quarter pixels along the baseline and to whole pixels across it (`baselineSnap`),
//!   or to whole pixels for aliased text. Grey masks go through the mask pre-blend (`SkMaskGamma`: contrast 0.5, sRGB,
//!   by the text colour's luminance), and are blitted as the legacy ARGB32 blitters blit them.
//! - The system scaler context is DirectWrite on Windows and FreeType on Linux (`crate::sys`). FreeType's grey masks
//!   get the same pre-blend (SkiaSharp builds Skia with `SK_GAMMA_APPLY_TO_A8`), and its outlines come through the
//!   strike's whole matrix, hinted as its masks are. A bitmap-only font's colour glyphs (CBDT emoji) are ARGB images,
//!   drawn as sprites with the text colour's alpha as colour glyphs are; under perspective, from a strike scaled to
//!   the matrix's largest scale and drawn back through the matrix, bilinear (`drawBitmap`).
//! - Where there is no system scaler context (macOS for now, and faces the system font manager didn't give), the glyph
//!   outlines are filled directly.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ttf_parser::{Face, GlyphId};
use tiny_skia::{FillRule, PathBuilder, PixmapMut, Transform};

use crate::color::Color;
use crate::font::{Font, Hinting, MapSink, embolden};
use crate::geometry::{Matrix, Point};
use crate::sys::{self, ColorLayer, GlyphFace, GlyphImage, OutlineVerb, StrikeSpec, SystemMetrics, SystemStrike};

/// Draws a run of `text` with its baseline origin at `origin` (in the matrix's source space), as `canvas.DrawText`
/// draws it; with `tracking`, a character at a time as C#'s `DrawRun` draws it, each `tracking` after the last.
pub(crate) fn draw_run(target: &mut PixmapMut<'_>, font: &Font, text: &str, origin: Point, tracking: Option<f32>, color: Color, ctm: &Matrix) {
    let paths = (ctm.has_perspective() || should_draw_as_path(font, ctm)).then(|| path_strike(font));
    // A bitmap-only face's glyphs have no paths: the path drawing rejects them to the mask drawing below, or under
    // perspective to the scaled bitmaps of `draw_bitmap_run_in_perspective`.
    let bitmap_face = matches!(&paths, Some(Some(p)) if p.cached.system.bitmap_glyphs());
    if bitmap_face && ctm.has_perspective() {
        draw_bitmap_run_in_perspective(target, font, text, origin, tracking, color, ctm);
        return;
    }
    if let Some(paths) = paths
        && !bitmap_face
    {
        if let Some(paths) = paths
            && draw_run_from_paths(target, font, &paths, text, origin, tracking, color, ctm)
        {
            return;
        }
        let fill = fill_paint(font, color);
        font.for_each_glyph_path_at(text, origin, font.path_embolden_width(), tracking, |path, at| {
            crate::text::fill_through_at(target, path, at, &fill, ctm);
        });
        return;
    }
    if let Some(strike) = font.glyphs.and_then(|face| Strike::find(face, font, ctm)) {
        let table = preblend(color);
        font.with_face(|face| {
            let run = font.glyph_run(face, text, origin, tracking);
            let placed: Vec<_> = run
                .into_iter()
                .map(|(glyph, draw_origin, pos)| {
                    let (glyph_origin, sub) = strike.place(ctm, draw_origin, pos);
                    (glyph, glyph_origin, sub)
                })
                .collect();
            // A bitmap-only face's glyphs are ARGB images (`paintMasks` draws them with `drawSprite`).
            if strike.cached.system.bitmap_glyphs() {
                for (glyph, glyph_origin, sub) in placed {
                    if let Some(image) = strike.bitmap_image(glyph.0, sub) {
                        blit_sprite(target, glyph_origin.0 + image.left, glyph_origin.1 + image.top, &image, color.a);
                    }
                }
                return;
            }
            let colors_map = strike.cached.resolve_color_layers(placed.iter().map(|(g, _, _)| g.0));
            let images_map = strike.resolve_images(
                face,
                placed.iter().filter(|(g, _, _)| colors_map.get(&g.0).and_then(|v| v.as_ref()).is_none()).map(|(g, _, sub)| (*g, *sub)),
            );
            for (glyph, glyph_origin, sub) in placed {
                // A colour glyph is an ARGB image (`neverRequestPath`, so fake bold doesn't change it), drawn as a sprite.
                if let Some(Some(layers)) = colors_map.get(&glyph.0) {
                    if let Some(image) = strike.color_image(glyph.0, layers, sub, color) {
                        blit_sprite(target, glyph_origin.0 + image.left, glyph_origin.1 + image.top, &image, color.a);
                    }
                    continue;
                }
                let Some(Some(image)) = images_map.get(&(glyph.0, sub.0, sub.1)) else { continue };
                let (x, y) = (glyph_origin.0 + image.left, glyph_origin.1 + image.top);
                if image.bw {
                    blit_bw(target, x, y, image, color);
                } else {
                    blit_a8(target, x, y, image, color, table);
                }
            }
        });
        return;
    }
    let fill = fill_paint(font, color);
    font.for_each_glyph_path_at(text, origin, font.embolden_width(), tracking, |path, at| {
        crate::text::fill_through_at(target, path, at, &fill, ctm);
    });
}

/// The path drawing of `drawForBitmapDevice` (#1025): each glyph's 64 px path, the canvas concatenating
/// `scaleTranslate(size / 64, drawOrigin + pos)`, then `drawPath` with the text colour, anti-aliased unless the font
/// is aliased (`hasSomeAntiAliasing`). `false`, with nothing drawn, where Skia would clip a glyph at the perspective's
/// horizon or the target is too large for the canvas: the caller fills the outlines as before.
#[allow(clippy::too_many_arguments)]
fn draw_run_from_paths(target: &mut PixmapMut<'_>, font: &Font, paths: &PathStrike, text: &str, origin: Point, tracking: Option<f32>, color: Color, ctm: &Matrix) -> bool {
    use crate::glyph_paths::{DevicePath, MAX_DIM, PathCanvas, glyphs_dirty_bounds, m44_concat, transform};
    let (tw, th) = (target.width(), target.height());
    if tw > MAX_DIM || th > MAX_DIM {
        return false;
    }
    let frame = font.embolden.then_some(font.path_embolden_width() / paths.scale);
    let target_size = (tw, th);
    let mut glyphs = Vec::new();
    let mut whole = true;
    font.with_face(|face| {
        let run = font.glyph_run(face, text, origin, tracking);
        let colors_map = paths.cached.resolve_color_layers(run.iter().map(|(g, _, _)| g.0));
        for (glyph, draw_origin, pos) in run {
            let (x, y) = (draw_origin.x + pos.x, draw_origin.y + pos.y);
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            let m = Matrix::new([paths.scale, 0.0, x, 0.0, paths.scale, y, 0.0, 0.0, 1.0]);
            // A colour glyph has no path (`neverRequestPath`): Skia draws it as a drawable into a layer.
            if let Some(Some(layers)) = colors_map.get(&glyph.0) {
                match color_drawable(layers, paths.xform, &m, ctm, target_size, color, font.aliased) {
                    Some(Some(image)) => glyphs.push(PathGlyph::Sprite(image)),
                    Some(None) => {}
                    None => whole = false,
                }
                continue;
            }
            let Some((path, rule)) = paths.glyph_path_and_rule(glyph.0, frame) else { continue };
            match transform(&path, &m44_concat(ctm, &m)) {
                DevicePath::Path(p) => glyphs.push(PathGlyph::Fill(p, rule)),
                DevicePath::Hidden => {}
                DevicePath::Clipped => whole = false,
            }
        }
    });
    if !whole || glyphs.is_empty() {
        return whole;
    }
    let dirty = glyphs_dirty_bounds(tw, th, &glyphs);
    if dirty.is_empty() {
        return true;
    }
    let mut canvas = PathCanvas::new_dirty(target, dirty);
    // Skia fills every path glyph of the run first, then draws the drawables (colour glyphs) the path strike rejected.
    let mut sprite_bounds = crate::geometry::RectI::EMPTY;
    for glyph in &glyphs {
        match glyph {
            PathGlyph::Fill(path, rule) => canvas.fill(path, *rule, color, !font.aliased),
            PathGlyph::Sprite(image) => {
                let r = crate::geometry::RectI::from_xywh(image.left, image.top, image.width as i32, image.height as i32);
                sprite_bounds = if sprite_bounds.is_empty() { r } else { crate::geometry::RectI::union(sprite_bounds, r) };
            }
        }
    }
    if !sprite_bounds.is_empty() {
        sprite_bounds.intersect(dirty);
        if !sprite_bounds.is_empty() {
            canvas.with_pixmap_in(sprite_bounds, |target| {
                for glyph in &glyphs {
                    if let PathGlyph::Sprite(image) = glyph {
                        blit_sprite(&mut target.as_mut(), image.left - sprite_bounds.left, image.top - sprite_bounds.top, image, color.a);
                    }
                }
            });
        }
    }
    true
}

/// The last stage of `drawForBitmapDevice`, for the glyphs neither the path nor the drawable drawing took under a
/// perspective matrix: a bitmap-only face's colour glyphs (#1236). For each `DrawText` call (each character of a
/// tracked run is one), Skia finds the largest scale any edge of a glyph's rectangle (from the strike without a device
/// matrix, its offset left out as Skia leaves it) gets through the matrix, capped at 256 px over the size; makes the
/// glyphs in a strike scaled by it (`MakeMask(Scale(maxScale))`), positioned as the direct mask drawing positions
/// them through the perspective matrix; and draws each one's ARGB image with `drawBitmap` at its source position plus
/// its offset over the scale, scaled back by `1 / maxScale`, bilinear, with the text paint.
#[allow(clippy::too_many_arguments)]
fn draw_bitmap_run_in_perspective(target: &mut PixmapMut<'_>, font: &Font, text: &str, origin: Point, tracking: Option<f32>, color: Color, ctm: &Matrix) {
    let Some(face) = font.glyphs else { return };
    let Some(unscaled) = Strike::find(face, font, &Matrix::IDENTITY) else { return };
    let (tw, th) = (target.width(), target.height());
    font.with_face(|ttf| {
        let run = font.glyph_run(ttf, text, origin, tracking);
        // C# draws a tracked run a character at a time.
        let calls: Vec<&[_]> = if tracking.is_some() { run.chunks(1).collect() } else { vec![&run[..]] };
        for call in calls {
            let Some(&(_, draw_origin, _)) = call.first() else { continue };
            // `positionMatrix.preTranslate(drawOrigin)`, which concatenates under perspective.
            let position = Matrix::concat(ctm, &Matrix::translation(draw_origin.x, draw_origin.y));
            // The path and drawable drawing pass on only glyphs at finite positions, and drop empty ones (a space): a
            // bitmap glyph is empty when it has no image.
            let source: Vec<_> = call
                .iter()
                .filter(|(_, _, pos)| pos.x.is_finite() && pos.y.is_finite())
                .filter_map(|&(g, _, pos)| {
                    // `glyph->rect()`, kept without the image (one too large for the cache is made again each time).
                    let i = unscaled.bitmap_image(g.0, (0, 0))?;
                    Some((g.0, pos, crate::geometry::Rect::from_xywh(i.left as f32, i.top as f32, i.width as f32, i.height as f32)))
                })
                .collect();
            let mut max_scale = f32::MIN;
            for &(_, _, r) in &source {
                // `rect.makeOffset(srcPos)` returns a new rectangle Skia doesn't keep.
                let q = [(r.left, r.top), (r.right, r.top), (r.right, r.bottom), (r.left, r.bottom)].map(|(x, y)| position.map_point(Point::new(x, y)));
                let (w, h) = (r.width(), r.height());
                for (a, b, side) in [(0, 1, w), (1, 2, h), (2, 3, w), (3, 0, h)] {
                    max_scale = max_scale.max((q[b] - q[a]).length() / side);
                }
            }
            if max_scale <= 0.0 {
                continue;
            }
            if max_scale * font.size > 256.0 {
                max_scale = 256.0 / font.size;
            }
            let Some(strike) = Strike::find(face, font, &Matrix::scale(max_scale, max_scale)) else { continue };
            // `prepare_for_direct_mask_drawing`: the subpixel steps from the positions through the perspective matrix,
            // `postTranslate(halfAxisSampleFreq)` concatenating as well.
            let rounding = Matrix::concat(&Matrix::translation(strike.rounding.half.0, strike.rounding.half.1), &position);
            let accepted = source.iter().filter_map(|&(glyph, pos, _)| strike.bitmap_image(glyph, strike.sub_steps(rounding.map_point(pos))));
            // Skia pairs the accepted glyphs with every source position in order, so a glyph the scaled strike gives no
            // image moves the ones after it onto the positions before theirs.
            let inv = 1.0 / max_scale;
            for (image, &(_, pos, _)) in accepted.zip(&source) {
                let src_pos = pos + draw_origin;
                let real = Point::new(src_pos.x + image.left as f32 * inv, src_pos.y + image.top as f32 * inv);
                let matrix = Matrix::concat(ctm, &Matrix::new([inv, 0.0, real.x, 0.0, inv, real.y, 0.0, 0.0, 1.0]));
                crate::resample::draw_image_bilerp_8888(
                    target.data_mut(),
                    tw,
                    th,
                    image.pixels.as_flattened(),
                    image.width,
                    image.height,
                    &matrix,
                    color.a,
                    !font.aliased,
                );
            }
        }
    });
}

/// A glyph of a run drawn from paths: a path filled with the text colour, or a colour glyph's layer.
pub(crate) enum PathGlyph {
    Fill(sharex_render::sk_path::SkPath, FillRule),
    Sprite(ColorImage),
}

/// A colour glyph as the path drawing draws it (#1025): `canvas->saveLayer(m.mapRect(glyph bounds), paint)`, whose
/// layer lies in device space over those bounds mapped by `ctm`, rounded out and cut to the target; then the drawable
/// (`drawColorImage` at 64 px without subpixel offsets) under `ctm`, `m` and `fSkXform`, each concatenated as SkM44
/// does, then moved to the layer's origin (`setGlobalCTM`). The layer is drawn back with the paint's alpha.
/// `Some(None)` when nothing is drawn, `None` where a layer would need the perspective clip.
#[allow(clippy::too_many_arguments)]
fn color_drawable(layers: &[ColorLayer], xform: [f32; 4], m: &Matrix, ctm: &Matrix, target: (u32, u32), color: Color, aliased: bool) -> Option<Option<ColorImage>> {
    use crate::glyph_paths::{DevicePath, m44_concat, transform};
    let x = xform_matrix(xform);
    let paths = layer_paths(layers);
    let Some(bounds) = layer_bounds(&paths, &x) else { return Some(None) };
    // The glyph's bounds are whole pixels (`roundOut`).
    let bounds = crate::geometry::Rect::new(bounds.left.floor(), bounds.top.floor(), bounds.right.ceil(), bounds.bottom.ceil());
    let local = m.map_rect(bounds);
    let device = ctm.map_rect(local);
    let (l, t) = ((device.left.floor() as i32).max(0), (device.top.floor() as i32).max(0));
    let (r, b) = ((device.right.ceil() as i32).min(target.0 as i32), (device.bottom.ceil() as i32).min(target.1 as i32));
    if r <= l || b <= t {
        return Some(None);
    }
    let global = m44_concat(&m44_concat(ctm, m), &x);
    let to_layer = m44_concat(&Matrix::new([1.0, 0.0, -l as f32, 0.0, 1.0, -t as f32, 0.0, 0.0, 1.0]), &global);
    let (w, h) = ((r - l) as u32, (b - t) as u32);
    let mut canvas = sharex_render::sk_canvas::Canvas::new(w, h);
    for (path, rule, layer_color) in &paths {
        let c = layer_color.unwrap_or([color.r, color.g, color.b, color.a]);
        match transform(path, &to_layer) {
            DevicePath::Path(p) => canvas.fill_path(&p, *rule, c, !aliased),
            DevicePath::Hidden => {}
            DevicePath::Clipped => return None,
        }
    }
    Some(Some(ColorImage { left: l, top: t, width: w, height: h, pixels: canvas.into_pixels() }))
}

/// A colour glyph's image: premultiplied red, green, blue, alpha, at its bounds.
pub(crate) struct ColorImage {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 4]>,
}

/// `fSkXform` as a matrix (`DWRITE_MATRIX` order: scale x, skew y, skew x, scale y).
fn xform_matrix(x: [f32; 4]) -> Matrix {
    Matrix::new([x[0], x[2], 0.0, x[1], x[3], 0.0, 0.0, 0.0, 1.0])
}

/// A colour glyph's layers: each outline at the render size (y down, before `fSkXform`), its fill rule and colour.
type LayerPaths = Vec<(tiny_skia::Path, FillRule, Option<[u8; 4]>)>;

fn layer_paths(layers: &[ColorLayer]) -> LayerPaths {
    layers
        .iter()
        .filter_map(|layer| {
            let path = outline_path(&layer.outline, [1.0, 0.0, 0.0, 1.0], (0.0, 0.0))?;
            Some((path, if layer.outline.1 { FillRule::EvenOdd } else { FillRule::Winding }, layer.color))
        })
        .collect()
}

/// `generateColorMetrics`'s bounds before rounding: the layers' bounds joined (`SkRect::join`, which skips empty
/// ones), through `matrix` (`mapRect`). `None` when empty.
fn layer_bounds(paths: &LayerPaths, matrix: &Matrix) -> Option<crate::geometry::Rect> {
    let mut joined: Option<crate::geometry::Rect> = None;
    for (path, _, _) in paths {
        let b = path.bounds();
        if !(b.left() < b.right() && b.top() < b.bottom()) {
            continue;
        }
        let r = crate::geometry::Rect::new(b.left(), b.top(), b.right(), b.bottom());
        joined = Some(match joined {
            Some(j) => crate::geometry::Rect::new(j.left.min(r.left), j.top.min(r.top), j.right.max(r.right), j.bottom.max(r.bottom)),
            None => r,
        });
    }
    Some(matrix.map_rect(joined?))
}

/// `Sprite_D32_S32` (`SkDraw::drawSprite`): a premultiplied image over the target at (`x`, `y`), cut to it, through
/// `S32A_Opaque` (`s + (d * (256 - sa) >> 8)`) or, with a translucent paint, `S32A_Blend` (`SkBlendARGB32`).
fn blit_sprite(target: &mut PixmapMut<'_>, x: i32, y: i32, image: &ColorImage, alpha: u8) {
    let (tw, th) = (target.width() as i32, target.height() as i32);
    let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + image.width as i32).min(tw), (y + image.height as i32).min(th));
    if x0 >= x1 || y0 >= y1 || alpha == 0 {
        return;
    }
    let data = target.data_mut();
    let src_scale = alpha as u32 + 1;
    for py in y0..y1 {
        for px in x0..x1 {
            let s = image.pixels[((py - y) as u32 * image.width + (px - x) as u32) as usize];
            let i = (py as usize * tw as usize + px as usize) * 4;
            let d = &mut data[i..i + 4];
            if alpha == 255 {
                let scale = 256 - s[3] as u32;
                for c in 0..4 {
                    d[c] = (s[c] as u32 + ((d[c] as u32 * scale) >> 8)).min(255) as u8;
                }
            } else {
                // `SkAlphaMulInv256(sa, src_scale)`.
                let prod = 0xFFFF - s[3] as u32 * src_scale;
                let dst_scale = (prod + (prod >> 8)) >> 8;
                for c in 0..4 {
                    d[c] = (((s[c] as u32 * src_scale + d[c] as u32 * dst_scale) >> 8) & 0xFF) as u8;
                }
            }
        }
    }
}

fn fill_paint(font: &Font, color: Color) -> tiny_skia::Paint<'static> {
    let mut fill = crate::shape::paint(color);
    fill.anti_alias = !font.aliased;
    fill
}

/// `SkStrikeSpec::ShouldDrawAsPath`: whether the text matrix (size, fake italic skew, then the device matrix) maps
/// either axis longer than 256 px.
fn should_draw_as_path(font: &Font, ctm: &Matrix) -> bool {
    let m = Matrix::concat(ctm, &text_matrix(font)).values;
    let limit = 256f32 * 256.0;
    m[0] * m[0] + m[3] * m[3] > limit || m[1] * m[1] + m[4] * m[4] > limit
}

/// `SkFontPriv::MakeTextMatrix`: the size, then the fake italic skew (`postSkew`).
fn text_matrix(font: &Font) -> Matrix {
    text_matrix_of(font.size, font.skew_x)
}

/// The text matrix (`SkFontPriv::MakeTextMatrix`): the size, with the fake italic skew in front.
pub(crate) fn text_matrix_of(size: f32, skew_x: f32) -> Matrix {
    let m = Matrix::scale(size, size);
    if skew_x != 0.0 { Matrix::concat(&Matrix::new([1.0, skew_x, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]), &m) } else { m }
}

/// `sk_relax`: a matrix value with ten fractional bits, as the strike key keeps the device matrix.
fn relax(x: f32) -> f32 {
    (x * 1024.0 + 0.5).floor() / 1024.0
}

/// A glyph's mask before the pre-blend: coverage a byte a pixel, with its bounds relative to the glyph's whole-pixel
/// origin. BW masks hold 0 and 255.
struct GlyphMask {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    bw: bool,
    coverage: Vec<u8>,
}

/// How a strike rounds glyph positions (`SkGlyphPositionRoundingSpec`).
#[derive(Clone, Copy)]
struct Rounding {
    half: (f32, f32),
    sub_x: bool,
    sub_y: bool,
}

/// A strike as `SkScalerContext` sees it, and the cached system strike that draws its masks.
struct Strike {
    cached: Arc<CachedStrike>,
    /// The device matrix's linear part, relaxed (`fPost2x2`: scale x, skew x, skew y, scale y).
    post: [f32; 4],
    /// `fSkXform`: the total matrix with the size taken out (scale x, skew y, skew x, scale y).
    xform: [f32; 4],
    rounding: Rounding,
    /// The fake bold stroke width (`fFrameWidth`), when the font is emboldened.
    frame: Option<f32>,
    aliased: bool,
}

/// Inserts up to `cap` items into `cache`, clearing stale entries once if `cache.len() + count > cap`.
/// Stops inserting once `cache` reaches `cap` on a new key so large batches cannot bypass the bound.
pub(crate) fn insert_bounded<K: Eq + std::hash::Hash, V>(
    cache: &mut HashMap<K, V>,
    cap: usize,
    count: usize,
    items: impl IntoIterator<Item = (K, V)>,
) {
    if cap == 0 {
        return;
    }
    if cache.len().saturating_add(count) > cap && !cache.is_empty() {
        cache.clear();
    }
    for (key, value) in items {
        if cache.len() >= cap && !cache.contains_key(&key) {
            break;
        }
        cache.insert(key, value);
    }
}

/// A system strike and what it gave so far: glyph masks (before the pre-blend, which the blit applies for the text
/// colour), advances and the font metrics, as Skia's strike cache keeps them.
struct CachedStrike {
    system: SystemStrike,
    glyphs: Mutex<HashMap<GlyphKey, Option<Arc<GlyphMask>>>>,
    advances: Mutex<HashMap<u16, f32>>,
    metrics: OnceLock<Option<SystemMetrics>>,
    outlines: Mutex<HashMap<u16, Option<Arc<Outline>>>>,
    /// Each glyph's colour layers, `None` for a glyph without (or a font that isn't a colour font).
    colors: Mutex<HashMap<u16, Option<Arc<Vec<ColorLayer>>>>>,
    /// Colour glyph images by glyph, subpixel step and the text colour their layers take (0 when none does).
    color_images: Mutex<HashMap<ColorKey, Option<Arc<ColorImage>>>>,
}

/// A glyph outline from the system scaler context, and whether it fills even-odd.
type Outline = (Vec<OutlineVerb>, bool);

impl CachedStrike {
    fn resolve_color_layers(&self, glyphs: impl Iterator<Item = u16>) -> HashMap<u16, Option<Arc<Vec<ColorLayer>>>> {
        let mut out = HashMap::new();
        let mut misses = Vec::new();
        {
            let colors = self.colors.lock().unwrap();
            for g in glyphs {
                if out.contains_key(&g) {
                    continue;
                }
                if let Some(found) = colors.get(&g) {
                    out.insert(g, found.clone());
                } else {
                    out.insert(g, None);
                    misses.push(g);
                }
            }
        }
        if !misses.is_empty() {
            let resolved: Vec<(u16, Option<Arc<Vec<ColorLayer>>>)> = misses.into_iter().map(|g| (g, self.system.color_layers(g).map(Arc::new))).collect();
            for (g, v) in &resolved {
                out.insert(*g, v.clone());
            }
            let mut colors = self.colors.lock().unwrap();
            insert_bounded(&mut colors, MAX_GLYPHS_PER_STRIKE, resolved.len(), resolved);
        }
        out
    }

    /// The matrix a system outline still goes through: `fSkXform`, or none where the system gave it through the
    /// strike's matrix already (FreeType).
    fn outline_xform(&self, xform: [f32; 4]) -> [f32; 4] {
        if self.system.outlines_transformed() { [1.0, 0.0, 0.0, 1.0] } else { xform }
    }

    /// A glyph's outline at the render size (`generatePath` before `fSkXform`), cached.
    fn outline(&self, glyph: u16) -> Option<Arc<Outline>> {
        if let Some(found) = self.outlines.lock().unwrap().get(&glyph) {
            return found.clone();
        }
        let made = self.system.outline(glyph).map(Arc::new);
        let mut outlines = self.outlines.lock().unwrap();
        if outlines.len() >= MAX_GLYPHS_PER_STRIKE {
            outlines.clear();
        }
        outlines.insert(glyph, made.clone());
        made
    }
}

/// A system outline through `fSkXform`, moved by an offset (`path->transform(fSkXform)`, then `path.offset`).
fn outline_path(outline: &Outline, m: [f32; 4], offset: (f32, f32)) -> Option<tiny_skia::Path> {
    let identity = m == [1.0, 0.0, 0.0, 1.0];
    let p = |x: f32, y: f32| {
        let (x, y) = if identity { (x, y) } else { (x * m[0] + y * m[2], x * m[1] + y * m[3]) };
        (x + offset.0, y + offset.1)
    };
    let mut pb = PathBuilder::new();
    for verb in &outline.0 {
        match *verb {
            OutlineVerb::Move(x, y) => {
                let (x, y) = p(x, y);
                pb.move_to(x, y);
            }
            OutlineVerb::Line(x, y) => {
                let (x, y) = p(x, y);
                pb.line_to(x, y);
            }
            OutlineVerb::Quad(x1, y1, x, y) => {
                let ((x1, y1), (x, y)) = (p(x1, y1), p(x, y));
                pb.quad_to(x1, y1, x, y);
            }
            OutlineVerb::Cubic(x1, y1, x2, y2, x, y) => {
                let ((x1, y1), (x2, y2), (x, y)) = (p(x1, y1), p(x2, y2), p(x, y));
                pb.cubic_to(x1, y1, x2, y2, x, y);
            }
            OutlineVerb::Close => pb.close(),
        }
    }
    pb.finish()
}

/// A character's glyph as the system font manager maps it (`SkTypeface::unicharsToGlyphs`), cached; `None` where the
/// core reads the font's `cmap` itself.
#[cfg(test)]
pub(crate) fn glyph_index(face: GlyphFace, c: char) -> Option<u16> {
    let cache = glyph_cache();
    if let Some(&found) = cache.lock().unwrap().get(&(face, c)) {
        return found;
    }
    let found = sys::glyph_index(face, c);
    let mut cache = cache.lock().unwrap();
    if cache.len() >= MAX_GLYPHS_PER_STRIKE * 4 {
        cache.clear();
    }
    cache.insert((face, c), found);
    found
}

fn glyph_cache() -> &'static Mutex<HashMap<(GlyphFace, char), Option<u16>>> {
    type Glyphs = Mutex<HashMap<(GlyphFace, char), Option<u16>>>;
    static GLYPHS: OnceLock<Glyphs> = OnceLock::new();
    GLYPHS.get_or_init(Default::default)
}

/// Resolves all unique characters in `text` against the glyph-index cache in at most two lock acquisitions.
pub(crate) fn resolve_glyph_indices(face: GlyphFace, chars: impl Iterator<Item = char>) -> HashMap<char, Option<u16>> {
    let mut out = HashMap::new();
    let mut misses = Vec::new();
    {
        let cache = glyph_cache().lock().unwrap();
        for c in chars {
            if out.contains_key(&c) {
                continue;
            }
            if let Some(&found) = cache.get(&(face, c)) {
                out.insert(c, found);
            } else {
                out.insert(c, None);
                misses.push(c);
            }
        }
    }
    if !misses.is_empty() {
        let resolved: Vec<(char, Option<u16>)> = misses.into_iter().map(|c| (c, sys::glyph_index(face, c))).collect();
        for &(c, g) in &resolved {
            out.insert(c, g);
        }
        let mut cache = glyph_cache().lock().unwrap();
        insert_bounded(
            &mut cache,
            MAX_GLYPHS_PER_STRIKE * 4,
            resolved.len(),
            resolved.into_iter().map(|(c, g)| ((face, c), g)),
        );
    }
    out
}

/// The strike Skia builds glyph paths with (`SkFont::getPaths`, and the path drawing in `drawForBitmapDevice`): the
/// font at 64 px (`setupForAsPaths`) with its fake italic skew, whose glyph paths are scaled back to the font's size.
pub(crate) struct PathStrike {
    cached: Arc<CachedStrike>,
    xform: [f32; 4],
    /// `textSize / kCanonicalTextSizeForPaths`.
    pub(crate) scale: f32,
}

/// The path strike of a font that has a system face; `None` without one.
pub(crate) fn path_strike(font: &Font) -> Option<PathStrike> {
    let face = font.glyphs?;
    let (real_size, xform) = compute_matrices(&text_matrix_of(64.0, font.skew_x).values)?;
    // `setupForAsPaths`: no hinting, subpixel positioning.
    let rec = Rec { size: 64.0, skew_x: font.skew_x, post: IDENTITY_POST, hinting: Hinting::None, subpixel: true, aliased: font.aliased };
    Some(PathStrike { cached: cached_strike(face, real_size, xform, rec)?, xform, scale: font.size / 64.0 })
}

impl PathStrike {
    /// [`Self::glyph_path`] with the rule Skia fills it with: the outline's own (DirectWrite's fill mode), winding once
    /// fake bold has stroked it.
    pub(crate) fn glyph_path_and_rule(&self, glyph: u16, frame: Option<f32>) -> Option<(tiny_skia::Path, FillRule)> {
        let outline = self.cached.outline(glyph)?;
        let path = outline_path(&outline, self.cached.outline_xform(self.xform), (0.0, 0.0))?;
        Some(match frame {
            Some(width) => (stroke_frame(&self.cached.system, IDENTITY_POST, &path, width)?, FillRule::Winding),
            None => (path, if outline.1 { FillRule::EvenOdd } else { FillRule::Winding }),
        })
    }

    /// A glyph's path at 64 px, its origin at (0, 0): the system's outline through `fSkXform`, and with `frame` (the
    /// fake bold width at 64 px) stroked and filled as `internalGetPath` does. `None` for an empty glyph or one the
    /// system gives no outline for.
    pub(crate) fn glyph_path(&self, glyph: u16, frame: Option<f32>) -> Option<tiny_skia::Path> {
        let outline = self.cached.outline(glyph)?;
        let path = outline_path(&outline, self.cached.outline_xform(self.xform), (0.0, 0.0))?;
        Some(match frame {
            Some(width) => stroke_frame(&self.cached.system, IDENTITY_POST, &path, width)?,
            None => path,
        })
    }
}

/// `internalGetPath`'s frame: the device path taken back through `fPost2x2` as the typeface filtered it (fontconfig's
/// synthetic oblique included on Linux), stroked and filled by `width`, and put through it again.
fn stroke_frame(system: &SystemStrike, post: [f32; 4], path: &tiny_skia::Path, width: f32) -> Option<tiny_skia::Path> {
    let p = system.filtered_post(post);
    let device = Matrix::new([p[0], p[1], 0.0, p[2], p[3], 0.0, 0.0, 0.0, 1.0]);
    if device.is_identity() {
        return Some(embolden(path, width));
    }
    let local = path.clone().transform(device.try_invert()?.to_transform()?)?;
    embolden(&local, width).transform(device.to_transform()?)
}

/// What a strike's rec holds besides the matrices `computeMatrices` derives: the font size and fake italic skew, the
/// device matrix's linear part (`fPost2x2`: scale x, skew x, skew y, scale y), the hinting, subpixel positioning and
/// whether the mask is BW.
#[derive(Clone, Copy)]
struct Rec {
    size: f32,
    skew_x: f32,
    post: [f32; 4],
    hinting: Hinting,
    subpixel: bool,
    aliased: bool,
}

const IDENTITY_POST: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// The cached strike for a face and rec, made when it isn't cached.
fn cached_strike(face: GlyphFace, real_size: f32, xform: [f32; 4], rec: Rec) -> Option<Arc<CachedStrike>> {
    let rest = (rec.size.to_bits(), rec.skew_x.to_bits(), rec.post.map(f32::to_bits), rec.hinting, rec.subpixel);
    let key = (face, real_size.to_bits(), xform.map(f32::to_bits), rec.aliased, rest);
    let mut cache = strikes().lock().unwrap();
    if let Some(found) = cache.get(&key) {
        return Some(found.clone());
    }
    let spec = StrikeSpec {
        real_size,
        xform,
        aliased: rec.aliased,
        size: rec.size,
        skew_x: rec.skew_x,
        post: rec.post,
        hinting: rec.hinting,
        subpixel: rec.subpixel,
    };
    let made = Arc::new(CachedStrike {
        system: sys::strike(face, &spec)?,
        glyphs: Mutex::new(HashMap::new()),
        advances: Mutex::new(HashMap::new()),
        metrics: OnceLock::new(),
        outlines: Mutex::new(HashMap::new()),
        colors: Mutex::new(HashMap::new()),
        color_images: Mutex::new(HashMap::new()),
    });
    if cache.len() >= MAX_STRIKES {
        cache.clear();
    }
    cache.insert(key, made.clone());
    Some(made)
}

/// The strike Skia measures a font with (`SkStrikeSpec::MakeCanonicalized`, which `MeasureText`, the metrics and
/// `getPos` use, so text blobs too): the font with no device matrix, at 64 px when its text matrix is longer than
/// 256 px (`setupForAsPaths`), with the scale back to the font's size.
pub(crate) struct MeasureStrike {
    cached: Arc<CachedStrike>,
    /// `strikeToSourceScale`.
    pub(crate) scale: f32,
}

/// The measuring strike of a font that has a system face; `None` without one.
pub(crate) fn measure_strike(font: &Font) -> Option<MeasureStrike> {
    let face = font.glyphs?;
    let as_paths = should_draw_as_path(font, &Matrix::IDENTITY);
    let (size, scale) = if as_paths { (64.0, font.size / 64.0) } else { (font.size, 1.0) };
    let (real_size, xform) = compute_matrices(&text_matrix_of(size, font.skew_x).values)?;
    // `setupForAsPaths` above 256 px: no hinting, subpixel positioning.
    let (hinting, subpixel) = if as_paths { (Hinting::None, true) } else { (font.hinting, font.subpixel) };
    let rec = Rec { size, skew_x: font.skew_x, post: IDENTITY_POST, hinting, subpixel, aliased: font.aliased };
    Some(MeasureStrike { cached: cached_strike(face, real_size, xform, rec)?, scale })
}

impl MeasureStrike {
    /// The font metrics, scaled to the font's size (`ScaleFontMetrics`).
    pub(crate) fn metrics(&self) -> Option<SystemMetrics> {
        let m = (*self.cached.metrics.get_or_init(|| self.cached.system.metrics()))?;
        Some(if self.scale != 1.0 { SystemMetrics { ascent: m.ascent * self.scale, descent: m.descent * self.scale, leading: m.leading * self.scale } } else { m })
    }

    /// A glyph's advance in the strike, unscaled; 0 for a glyph the font doesn't have.
    #[cfg(test)]
    pub(crate) fn advance(&self, glyph: u16) -> f32 {
        if let Some(&found) = self.cached.advances.lock().unwrap().get(&glyph) {
            return found;
        }
        let advance = self.cached.system.advance(glyph).unwrap_or(0.0);
        let mut advances = self.cached.advances.lock().unwrap();
        if advances.len() >= MAX_GLYPHS_PER_STRIKE {
            advances.clear();
        }
        advances.insert(glyph, advance);
        advance
    }

    /// Resolves unscaled advances for a batch of glyph ids in at most two lock acquisitions.
    pub(crate) fn resolve_advances(&self, glyphs: impl Iterator<Item = u16>) -> HashMap<u16, f32> {
        let mut out = HashMap::new();
        let mut misses = Vec::new();
        {
            let advances = self.cached.advances.lock().unwrap();
            for g in glyphs {
                if out.contains_key(&g) {
                    continue;
                }
                if let Some(&found) = advances.get(&g) {
                    out.insert(g, found);
                } else {
                    out.insert(g, 0.0);
                    misses.push(g);
                }
            }
        }
        if !misses.is_empty() {
            let resolved: Vec<(u16, f32)> = misses.into_iter().map(|g| (g, self.cached.system.advance(g).unwrap_or(0.0))).collect();
            for &(g, a) in &resolved {
                out.insert(g, a);
            }
            let mut advances = self.cached.advances.lock().unwrap();
            insert_bounded(&mut advances, MAX_GLYPHS_PER_STRIKE, resolved.len(), resolved);
        }
        out
    }
}

/// A glyph, its subpixel steps, and with fake bold the frame width and the device matrix it is stroked under.
type GlyphKey = (u16, u8, u8, Option<(u32, [u32; 4])>);

/// A colour glyph image: the glyph, its subpixel steps and the text colour its layers take (0 when none does).
type ColorKey = (u16, u8, u8, u32);

/// Strikes by face, size, matrix, whether they are aliased, and the rest of the rec (font size, skew, device matrix,
/// hinting and subpixel positioning).
type StrikeKey = (GlyphFace, u32, [u32; 4], bool, (u32, u32, [u32; 4], Hinting, bool));

fn strikes() -> &'static Mutex<HashMap<StrikeKey, Arc<CachedStrike>>> {
    static STRIKES: OnceLock<Mutex<HashMap<StrikeKey, Arc<CachedStrike>>>> = OnceLock::new();
    STRIKES.get_or_init(Default::default)
}

/// Bounds on the caches, which are cleared when they fill up.
const MAX_STRIKES: usize = 64;
const MAX_GLYPHS_PER_STRIKE: usize = 4096;
/// The largest bitmap glyph image kept in a strike's cache (a megabyte).
const MAX_CACHED_BITMAP_PIXELS: usize = 1 << 18;

impl Strike {
    /// The strike `SkStrikeSpec::MakeMask` makes for the font and device matrix, with `computeMatrices(kVertical)`;
    /// `None` without a system scaler context, or when the matrix is degenerate (nothing is drawn then either way).
    fn find(face: GlyphFace, font: &Font, ctm: &Matrix) -> Option<Strike> {
        let v = &ctm.values;
        let post = [relax(v[0]), relax(v[1]), relax(v[3]), relax(v[4])];
        let device = Matrix::new([post[0], post[1], 0.0, post[2], post[3], 0.0, 0.0, 0.0, 1.0]);
        let a = Matrix::concat(&device, &text_matrix(font)).values;
        let (real_size, xform) = compute_matrices(&a)?;
        let rec = Rec { size: font.size, skew_x: font.skew_x, post, hinting: font.hinting, subpixel: font.subpixel, aliased: font.aliased };
        let cached = cached_strike(face, real_size, xform, rec)?;
        // `computeAxisAlignmentForHText`, with `baselineSnap` on (SkFont's default): a baseline the device keeps
        // horizontal positions in subpixels along x, one it turns vertical along y, any other along both. It reads
        // `fPost2x2` as the typeface filtered it (with fontconfig's synthetic oblique on Linux).
        let axes = cached.system.filtered_post(post);
        const ROUND: f32 = 1.0 / 8.0;
        // Without subpixel positioning, glyphs are rounded to whole pixels on both axes (`SkGlyphPositionRoundingSpec`).
        let rounding = if font.aliased || !font.subpixel {
            Rounding { half: (0.5, 0.5), sub_x: false, sub_y: false }
        } else if axes[2] == 0.0 {
            Rounding { half: (ROUND, 0.5), sub_x: true, sub_y: false }
        } else if axes[0] == 0.0 {
            Rounding { half: (0.5, ROUND), sub_x: false, sub_y: true }
        } else {
            Rounding { half: (ROUND, ROUND), sub_x: true, sub_y: true }
        };
        Some(Strike { cached, post, xform, rounding, frame: font.embolden.then(|| font.embolden_width()), aliased: font.aliased })
    }

    /// Where a glyph at `pos` in a run drawn at `draw_origin` lands (`prepare_for_direct_mask_drawing`): the device
    /// position with half the sample step added, floored to a whole pixel, and the quarter-pixel step below it on each
    /// axis the strike positions in subpixels.
    fn place(&self, ctm: &Matrix, draw_origin: Point, pos: Point) -> ((i32, i32), (u8, u8)) {
        let v = &ctm.values;
        let mut m = [v[0], v[1], v[2], v[3], v[4], v[5]];
        let translate_only = m[0] == 1.0 && m[1] == 0.0 && m[3] == 0.0 && m[4] == 1.0;
        // `preTranslate(drawOrigin)`, then `postTranslate(halfAxisSampleFreq)`.
        if translate_only {
            m[2] += draw_origin.x;
            m[5] += draw_origin.y;
        } else {
            m[2] += m[0] * draw_origin.x + m[1] * draw_origin.y;
            m[5] += m[3] * draw_origin.x + m[4] * draw_origin.y;
        }
        m[2] += self.rounding.half.0;
        m[5] += self.rounding.half.1;
        let (x, y) = if translate_only {
            (pos.x + m[2], pos.y + m[5])
        } else if m[1] == 0.0 && m[3] == 0.0 {
            (pos.x * m[0] + m[2], pos.y * m[4] + m[5])
        } else {
            (pos.x * m[0] + pos.y * m[1] + m[2], pos.x * m[3] + pos.y * m[4] + m[5])
        };
        ((x.floor() as i32, y.floor() as i32), self.sub_steps(Point::new(x, y)))
    }

    /// The quarter-pixel steps of a device position (half the sample step added) on each axis the strike positions in
    /// subpixels (`SkPackedGlyphID::PackIDSkPoint`).
    fn sub_steps(&self, p: Point) -> (u8, u8) {
        let field = |v: f32| ((((v - v.floor()) + 1.0) * 4.0) as i32 & 3) as u8;
        (if self.rounding.sub_x { field(p.x) } else { 0 }, if self.rounding.sub_y { field(p.y) } else { 0 })
    }

    /// A colour glyph's image at a subpixel step (`generateColorMetrics` and `generateColorImage`), cached by glyph,
    /// step and, where a layer takes the text colour, that colour: the layers' bounds through `fSkXform` and the step,
    /// rounded out; each layer filled on a transparent N32 canvas translated to those bounds, moved by the step and
    /// concatenated with `fSkXform` (as SkM44 does), anti-aliased unless the strike is aliased. `None` when empty.
    fn color_image(&self, glyph: u16, layers: &[ColorLayer], sub: (u8, u8), color: Color) -> Option<Arc<ColorImage>> {
        use crate::glyph_paths::{DevicePath, m44_concat, transform};
        let foreground = if layers.iter().any(|l| l.color.is_none()) { u32::from_be_bytes([color.a, color.r, color.g, color.b]) } else { 0 };
        let key = (glyph, sub.0, sub.1, foreground);
        if let Some(found) = self.cached.color_images.lock().unwrap().get(&key) {
            return found.clone();
        }
        let (sx, sy) = (sub.0 as f32 / 4.0, sub.1 as f32 / 4.0);
        let x = xform_matrix(self.xform);
        let paths = layer_paths(layers);
        // `matrix.postTranslate(subX, subY)` when positioned in subpixels.
        let mut moved = x;
        moved.values[2] += sx;
        moved.values[5] += sy;
        let made = layer_bounds(&paths, &moved).and_then(|b| {
            let (l, t, r, bt) = (b.left.floor() as i32, b.top.floor() as i32, b.right.ceil() as i32, b.bottom.ceil() as i32);
            if r <= l || bt <= t {
                return None;
            }
            let (w, h) = ((r - l) as u32, (bt - t) as u32);
            // `canvas.translate(-left, -top)`, `canvas.translate(subX, subY)` (`SkM44::preTranslate`), then
            // `canvas.concat(fSkXform)`.
            let z = 0.0f32 * 0.0;
            let tx = 1.0 * sx + (0.0 * sy + (z + -l as f32));
            let ty = 0.0 * sx + (1.0 * sy + (z + -t as f32));
            let m = m44_concat(&Matrix::new([1.0, 0.0, tx, 0.0, 1.0, ty, 0.0, 0.0, 1.0]), &x);
            let mut canvas = sharex_render::sk_canvas::Canvas::new(w, h);
            for (path, rule, layer_color) in &paths {
                if let DevicePath::Path(p) = transform(path, &m) {
                    canvas.fill_path(&p, *rule, layer_color.unwrap_or([color.r, color.g, color.b, color.a]), !self.aliased);
                }
            }
            Some(Arc::new(ColorImage { left: l, top: t, width: w, height: h, pixels: canvas.into_pixels() }))
        });
        let mut images = self.cached.color_images.lock().unwrap();
        if images.len() >= MAX_GLYPHS_PER_STRIKE {
            images.clear();
        }
        images.insert(key, made.clone());
        made
    }

    /// A bitmap-only face's glyph image at a subpixel step, cached by glyph and step (an image over a megabyte is made
    /// again each time instead, as the cache counts entries, not bytes); `None` when it has none.
    fn bitmap_image(&self, glyph: u16, sub: (u8, u8)) -> Option<Arc<ColorImage>> {
        let key = (glyph, sub.0, sub.1, 0);
        if let Some(found) = self.cached.color_images.lock().unwrap().get(&key) {
            return found.clone();
        }
        let made = match self.cached.system.image(glyph, sub.0 as f32 / 4.0, sub.1 as f32 / 4.0) {
            GlyphImage::Bitmap { left, top, width, height, pixels } => Some(Arc::new(ColorImage { left, top, width, height, pixels })),
            _ => None,
        };
        if made.as_ref().is_some_and(|image| image.pixels.len() > MAX_CACHED_BITMAP_PIXELS) {
            return made;
        }
        let mut images = self.cached.color_images.lock().unwrap();
        if images.len() >= MAX_GLYPHS_PER_STRIKE {
            images.clear();
        }
        images.insert(key, made.clone());
        made
    }

    fn resolve_images(&self, face: &Face, keys: impl Iterator<Item = (GlyphId, (u8, u8))>) -> HashMap<(u16, u8, u8), Option<Arc<GlyphMask>>> {
        let mut out = HashMap::new();
        let mut misses = Vec::new();
        let extra = self.frame.map(|w| (w.to_bits(), self.post.map(f32::to_bits)));
        {
            let glyphs = self.cached.glyphs.lock().unwrap();
            for (glyph, sub) in keys {
                let short = (glyph.0, sub.0, sub.1);
                if out.contains_key(&short) {
                    continue;
                }
                let full_key = (glyph.0, sub.0, sub.1, extra);
                if let Some(found) = glyphs.get(&full_key) {
                    out.insert(short, found.clone());
                } else {
                    out.insert(short, None);
                    misses.push((glyph, sub, full_key));
                }
            }
        }
        if !misses.is_empty() {
            let resolved: Vec<_> = misses
                .into_iter()
                .map(|(glyph, sub, full_key)| {
                    let (sx, sy) = (sub.0 as f32 / 4.0, sub.1 as f32 / 4.0);
                    let made = if self.frame.is_some() {
                        self.outline_mask(face, glyph, (sx, sy))
                    } else {
                        match self.cached.system.image(glyph.0, sx, sy) {
                            GlyphImage::Mask { left, top, width, height, bw, coverage } => Some(GlyphMask { left, top, width, height, bw, coverage }),
                            GlyphImage::Outline | GlyphImage::Color => self.outline_mask(face, glyph, (sx, sy)),
                            GlyphImage::Bitmap { .. } | GlyphImage::Empty => None,
                        }
                    };
                    ((glyph.0, sub.0, sub.1), full_key, made.map(Arc::new))
                })
                .collect();
            for (short, _, made) in &resolved {
                out.insert(*short, made.clone());
            }
            let mut glyphs = self.cached.glyphs.lock().unwrap();
            insert_bounded(
                &mut glyphs,
                MAX_GLYPHS_PER_STRIKE,
                resolved.len(),
                resolved.into_iter().map(|(_, full_key, made)| (full_key, made)),
            );
        }
        out
    }

    /// `internalGetPath` and `GenerateImageFromPath`: the outline at the render size (the system scaler context's,
    /// or the font's own where it gives none) through `fSkXform`, moved by the subpixel step; with fake bold, stroked
    /// and filled by the frame width in the space before the device matrix; then filled into a mask over its
    /// rounded-out bounds, anti-aliased unless the text is aliased.
    fn outline_mask(&self, face: &Face, glyph: GlyphId, sub: (f32, f32)) -> Option<GlyphMask> {
        let mut rule = FillRule::Winding;
        let mut path = match self.cached.outline(glyph.0) {
            Some(outline) => {
                if outline.1 {
                    rule = FillRule::EvenOdd;
                }
                outline_path(&outline, self.cached.outline_xform(self.xform), sub)?
            }
            None => {
                let mut pb = PathBuilder::new();
                let size = self.cached.system.render_size();
                let (scale, m) = (size / face.units_per_em() as f32, self.xform);
                // Font units (y up) to device pixels: scaled to the render size with y down, through `fSkXform`,
                // then moved by the subpixel step, as DirectWrite's `GetGlyphRunOutline`,
                // `path->transform(fSkXform)` and `path.offset` build it.
                let p = |x: f32, y: f32| {
                    let (px, py) = (x * scale, -y * scale);
                    (m[0] * px + m[2] * py + sub.0, m[1] * px + m[3] * py + sub.1)
                };
                let mut sink = MapSink { pb: &mut pb, p };
                face.outline_glyph(glyph, &mut sink);
                pb.finish()?
            }
        };
        if let Some(width) = self.frame {
            // The stroke-and-fill outline winds as one shape (`SkStroke` makes a winding path).
            rule = FillRule::Winding;
            path = stroke_frame(&self.cached.system, self.post, &path, width)?;
        }
        let b = path.bounds();
        let (left, top, right, bottom) = (b.left().floor() as i32, b.top().floor() as i32, b.right().ceil() as i32, b.bottom().ceil() as i32);
        if right <= left || bottom <= top {
            return None;
        }
        if !glyph_image_fits(left, top, right, bottom) {
            return None;
        }
        let (width, height) = ((right - left) as u32, (bottom - top) as u32);
        // Drawn into the mask with Skia's own scan converters (`sharex_render::scan`), as `SkDraw::drawPath` does.
        let moved = path.transform(Transform::from_translate(-left as f32, -top as f32))?;
        let mut coverage = sharex_render::scan::fill_path_mask(Some(&moved), rule, false, !self.aliased, width, height);
        if self.aliased {
            // `packA8ToA1` keeps each value's top bit.
            coverage.iter_mut().for_each(|a| *a = if *a >> 7 != 0 { 255 } else { 0 });
        }
        Some(GlyphMask { left, top, width, height, bw: self.aliased, coverage })
    }
}

/// `SkScalerContextRec::computeMatrices` with `kVertical`: the vertical scale (the size on the device) and the matrix
/// with it taken out (`sA`, as `DWRITE_MATRIX` holds it: scale x, skew y, skew x, scale y). `None` when the matrix is
/// degenerate.
fn compute_matrices(a: &[f32; 9]) -> Option<(f32, [f32; 4])> {
    let (sx, kx, ky, sy) = (a[0], a[1], a[3], a[4]);
    let skewed_or_flipped = kx != 0.0 || ky != 0.0 || sx < 0.0 || sy < 0.0;
    let (ga_sx, ga_sy) = if skewed_or_flipped { givens_scales(a) } else { (sx, sy) };
    const NEARLY_ZERO: f32 = 1.0 / 4096.0;
    if ga_sx.abs() <= NEARLY_ZERO || ga_sy.abs() <= NEARLY_ZERO || !a.iter().all(|v| v.is_finite()) {
        return None;
    }
    let scale = ga_sy.abs();
    let xform = if !skewed_or_flipped && sx == sy {
        [1.0, 0.0, 0.0, 1.0]
    } else if !skewed_or_flipped {
        [sx / scale, 0.0, 0.0, 1.0]
    } else {
        let inv = 1.0 / scale;
        [sx * inv, ky * inv, kx * inv, sy * inv]
    };
    Some((scale, xform))
}

/// GA's scales: `a` with the rotation that takes its baseline back to the x axis removed (`SkComputeGivensRotation`).
pub(crate) fn givens_scales(a: &[f32; 9]) -> (f32, f32) {
    let (ha, hb) = (a[0], a[3]);
    let (s, c);
    if hb == 0.0 {
        c = 1f32.copysign(ha);
        s = 0.0;
    } else if ha == 0.0 {
        c = 0.0;
        s = -(1f32.copysign(hb));
    } else if hb.abs() > ha.abs() {
        let t = ha / hb;
        let u = (1.0 + t * t).sqrt().copysign(hb);
        s = -1.0 / u;
        c = -s * t;
    } else {
        let t = hb / ha;
        let u = (1.0 + t * t).sqrt().copysign(ha);
        c = 1.0 / u;
        s = -c * t;
    }
    let g = Matrix::new([c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0]);
    let ga = Matrix::concat(&g, &Matrix::new(*a)).values;
    (ga[0], ga[4])
}

/// Whether a glyph's rounded-out device bounds get an image: `internalMakeGlyph` empties bounds that don't fit 16
/// bits, and `imageSize` gives no image to a glyph 8192 or more wide (`kMaxGlyphWidth`).
pub(crate) fn glyph_image_fits(left: i32, top: i32, right: i32, bottom: i32) -> bool {
    let fits = |v: i32| i16::try_from(v).is_ok();
    fits(left) && fits(top) && fits(right) && fits(bottom) && right - left < 1 << 13
}

/// The mask pre-blend table for a text colour (`SkScalerContext::GetMaskPreBlend` with Skia's defaults: contrast
/// 0.5, paint and device gamma sRGB (0), 3 luminance bits). A grey mask takes the green table of the colour's luminance,
/// which is computed from the colour cut to 3 bits a channel (`CanonicalColor`) and cut to 3 bits again.
pub(crate) fn preblend(color: Color) -> &'static [u8; 256] {
    static TABLES: OnceLock<[[u8; 256]; 8]> = OnceLock::new();
    // The rec keeps the contrast in 8 bits (`setContrast`): 0.5 is held as 128 and read back as 128/255.
    let contrast = (0.5f32 * 255.0 + 0.5).floor() / 255.0;
    let tables = TABLES.get_or_init(|| std::array::from_fn(|i| correcting_lut(scale255_3(i as u32), contrast)));
    let canonical = |c: u8| scale255_3(c as u32 >> 5);
    let lum = (canonical(color.r) * 54 + canonical(color.g) * 183 + canonical(color.b) * 19) >> 8;
    &tables[(lum >> 5) as usize]
}

/// `sk_t_scale255<3>`: a 3-bit value spread over 8 bits.
fn scale255_3(base: u32) -> u32 {
    let base = base << 5;
    base | (base >> 3) | (base >> 6)
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// `SkTMaskGamma_build_correcting_lut` with sRGB paint and device gamma.
fn correcting_lut(src_i: u32, contrast: f32) -> [u8; 256] {
    let mut table = [0u8; 256];
    let src = src_i as f32 / 255.0;
    let lin_src = srgb_to_linear(src);
    let dst = 1.0 - src;
    let lin_dst = srgb_to_linear(dst);
    let adjusted = contrast * lin_dst;
    let apply_contrast = |a: f32| a + ((1.0 - a) * adjusted * a);
    let round = |v: f32| (v + 0.5).floor() as i32 as u8;
    let mut ii = 0f32;
    for entry in table.iter_mut() {
        let srca = apply_contrast(ii / 255.0);
        *entry = if (src - dst).abs() < 1.0 / 256.0 {
            round(255.0 * srca)
        } else {
            let lin_out = lin_src * srca + (1.0 - srca) * lin_dst;
            round(255.0 * ((linear_to_srgb(lin_out) - dst) / (src - dst)))
        };
        ii += 1.0;
    }
    table
}

/// `approx_scale`: x * y / 255 as `(x*y + x) >> 8`.
fn approx(x: u32, y: u32) -> u32 {
    (x * y + x) >> 8
}

/// `SkMulDiv255Round`.
fn mul_div255_round(a: u32, b: u32) -> u32 {
    let prod = a * b + 128;
    (prod + (prod >> 8)) >> 8
}

/// The part of a mask inside the target: (first column, first row, end column, end row) in mask coordinates.
fn clip(target: &PixmapMut<'_>, x: i32, y: i32, mask: &GlyphMask) -> Option<(u32, u32, u32, u32)> {
    let left = (-(x as i64)).max(0);
    let top = (-(y as i64)).max(0);
    let right = (target.width() as i64 - x as i64).min(mask.width as i64);
    let bottom = (target.height() as i64 - y as i64).min(mask.height as i64);
    (right > left && bottom > top).then_some((left as u32, top as u32, right as u32, bottom as u32))
}

/// An A8 mask through the pre-blend, blitted in the paint colour (`blit_mask_d32_a8`): `l = s*m` and
/// `l + d*(255 - l.alpha)`, each product `(x*y + x) >> 8`, with the colour premultiplied by `SkPreMultiplyColor`.
fn blit_a8(target: &mut PixmapMut<'_>, x: i32, y: i32, mask: &GlyphMask, color: Color, table: &[u8; 256]) {
    let Some((c0, r0, c1, r1)) = clip(target, x, y, mask) else { return };
    let a = color.a as u32;
    let pm = [mul_div255_round(color.r as u32, a), mul_div255_round(color.g as u32, a), mul_div255_round(color.b as u32, a), a];
    let width = target.width() as usize;
    let data = target.data_mut();
    for row in r0..r1 {
        let line = (y as i64 + row as i64) as usize * width;
        for col in c0..c1 {
            let m = table[mask.coverage[(row * mask.width + col) as usize] as usize] as u32;
            if m == 0 {
                continue;
            }
            let i = (line + (x as i64 + col as i64) as usize) * 4;
            let left = pm.map(|s| approx(s, m));
            let inv = 255 - left[3];
            for c in 0..4 {
                data[i + c] = (left[c] + approx(data[i + c] as u32, inv)) as u8;
            }
        }
    }
}

/// A BW mask blitted in the paint colour: the colour stored where the mask is set (`SkARGB32_BlitBW`), or blended
/// over as `sc + d*(256 - a) >> 8` when it is translucent (`SkARGB32_BlendBW`), the colour premultiplied by
/// `SkAlphaMul`.
fn blit_bw(target: &mut PixmapMut<'_>, x: i32, y: i32, mask: &GlyphMask, color: Color) {
    let Some((c0, r0, c1, r1)) = clip(target, x, y, mask) else { return };
    let a = color.a as u32;
    if a == 0 {
        return;
    }
    let scale = a + 1;
    let sc = [(color.r as u32 * scale) >> 8, (color.g as u32 * scale) >> 8, (color.b as u32 * scale) >> 8, a];
    let dst_scale = 256 - a;
    let width = target.width() as usize;
    let data = target.data_mut();
    for row in r0..r1 {
        let line = (y as i64 + row as i64) as usize * width;
        for col in c0..c1 {
            if mask.coverage[(row * mask.width + col) as usize] < 128 {
                continue;
            }
            let i = (line + (x as i64 + col as i64) as usize) * 4;
            for c in 0..4 {
                data[i + c] = if a == 255 { sc[c] as u8 } else { (sc[c] + ((data[i + c] as u32 * dst_scale) >> 8)) as u8 };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preblend_tables_follow_skia() {
        // Every table keeps 0 and 255. Black text guesses a white background, so the sRGB correction thins its
        // partial coverage; white text guesses black and thickens it. Measured against C#: DirectWrite's 17 grey
        // levels give these values for black text.
        let black = preblend(Color::BLACK);
        let white = preblend(Color::WHITE);
        assert_eq!((black[0], black[255], white[0], white[255]), (0, 255, 0, 255));
        let levels = [16, 32, 48, 64, 80, 96, 112, 128, 143, 159, 175, 191, 207, 223, 239];
        assert_eq!(levels.map(|l| black[l]), [11, 21, 32, 44, 55, 67, 78, 91, 103, 116, 130, 145, 161, 180, 204]);
        assert!(white[128] > 128, "white raises mid coverage: {}", white[128]);
        // The table is picked from the colour cut to 3 bits a channel.
        assert_eq!(preblend(Color::rgb(0, 0, 0)), preblend(Color::rgb(31, 31, 31)));
    }

    #[test]
    fn computes_matrices_as_skia() {
        assert_eq!(compute_matrices(&Matrix::scale(20.0, 20.0).values), Some((20.0, [1.0, 0.0, 0.0, 1.0])));
        let skewed = Matrix::new([20.0, -5.0, 0.0, 0.0, 20.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(compute_matrices(&skewed.values), Some((20.0, [1.0, 0.0, -0.25, 1.0])));
        assert_eq!(compute_matrices(&Matrix::scale(0.0, 0.0).values), None);
    }

    #[test]
    fn insert_bounded_caps_large_batches_and_clears_when_full() {
        let mut cache = HashMap::new();
        insert_bounded(&mut cache, 4, 3, [(1, "a"), (2, "b"), (3, "c")]);
        assert_eq!(cache.len(), 3);

        insert_bounded(&mut cache, 4, 2, [(4, "d"), (5, "e")]);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&4), Some(&"d"));
        assert_eq!(cache.get(&5), Some(&"e"));

        insert_bounded(&mut cache, 4, 10, (100..110).map(|k| (k, "overflow")));
        assert!(cache.len() <= 4);
        assert_eq!(cache.len(), 4);

        let mut empty = HashMap::new();
        insert_bounded(&mut empty, 0, 2, [(1, "x"), (2, "y")]);
        assert!(empty.is_empty());
    }
}
