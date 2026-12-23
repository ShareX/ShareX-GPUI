//! Pixel operations on raster layers shared by tools and menu commands (`Core/LayerOps.cs`).

use sharex_l10n::photo_editor as s;

use tiny_skia::{Path, Pixmap};

use crate::blend::{LayerBlendMode, composite_pixel};
use crate::color::{self, Color, scale_pixel};
use crate::document::PhotoDocument;
use crate::geometry::{Point, PointI, RectI};
use crate::imaging::image_ops;
use crate::layer::{Layer, LayerId};
use crate::resources::{GradientDefinition, GradientType};
use crate::surface::{self, Mask};
use crate::vector::FillType;

#[derive(Clone, Copy)]
struct Coverage<'a> {
    left: i32,
    top: i32,
    width: i32,
    data: &'a [u8],
}

impl Coverage<'_> {
    #[inline]
    fn row(&self, y: i32, x_start: i32, len: usize) -> &[u8] {
        let start = (y - self.top) as usize * self.width as usize + (x_start - self.left) as usize;
        &self.data[start..start + len]
    }
}

fn mask_coverage(mask: &Mask) -> Coverage<'_> {
    Coverage { left: 0, top: 0, width: mask.width(), data: mask.data() }
}

fn mask_rect(cov: &Coverage<'_>, height: i32) -> RectI {
    RectI::from_xywh(cov.left, cov.top, cov.width, height)
}

fn clip_area(
    bounds: RectI,
    coverage: Option<(&Coverage<'_>, i32)>,
    selection: Option<&Mask>,
    limit: Option<RectI>,
    cov_bounds: Option<RectI>,
) -> RectI {
    let mut area = limit.or(cov_bounds).unwrap_or(bounds);
    if let Some((cov, cov_h)) = coverage {
        area.intersect(mask_rect(cov, cov_h));
    }
    if let Some(sel) = selection {
        area.intersect(sel.bounds());
    }
    area.intersect(bounds);
    area
}

/// Composites a per-pixel source onto a raster layer, weighted by an optional coverage mask and the selection; masks
/// are in document coordinates. Returns the changed document rectangle (`LayerOps.CompositeMasked`). The source
/// gives a premultiplied `0xAARRGGBB` pixel for a document position.
pub fn composite_masked(
    doc: &mut PhotoDocument,
    layer: LayerId,
    source: impl Fn(i32, i32) -> u32,
    coverage: Option<&Mask>,
    opacity: f32,
    mode: LayerBlendMode,
    limit: Option<RectI>,
) -> RectI {
    let bounds = doc.bounds();
    let selection = doc.selection().cloned();
    let Some(lock_alpha) = doc.find_layer(layer).filter(|l| l.is_raster()).map(|l| l.lock_transparency) else {
        return RectI::EMPTY;
    };
    let cov_bounds = limit.is_none().then(|| coverage.map(|c| c.bounds())).flatten();
    let cov = coverage.map(|c| (mask_coverage(c), c.height()));
    let area = clip_area(bounds, cov.as_ref().map(|(c, h)| (c, *h)), selection.as_ref(), limit, cov_bounds);
    let raster = doc.raster_mut(layer).expect("raster layer");
    raster.ensure_covers(bounds);
    if area.is_empty() || opacity <= 0.0 {
        return area;
    }
    let offset = raster.offset;
    let pixmap = raster.surface.make_mut();
    let stride = pixmap.width() as usize;
    let pixels = pixmap.data_mut();
    let row_w = area.width() as usize;
    let x_off = (area.left - offset.x) as usize;
    let sel_cov = selection.as_ref().map(mask_coverage);
    for y in area.top..area.bottom {
        let row_start = ((y - offset.y) as usize * stride + x_off) * 4;
        let pix_row = &mut pixels[row_start..row_start + row_w * 4];
        let cov_row = cov.as_ref().map(|(c, _)| c.row(y, area.left, row_w));
        let sel_row = sel_cov.as_ref().map(|s| s.row(y, area.left, row_w));
        for col in 0..row_w {
            let c_val = cov_row.map_or(255, |r| r[col]);
            if c_val == 0 {
                continue;
            }
            let s_val = sel_row.map_or(255, |r| r[col]);
            if s_val == 0 {
                continue;
            }
            let mut weight = opacity;
            if cov_row.is_some() {
                weight *= c_val as f32 / 255.0;
            }
            if sel_row.is_some() {
                weight *= s_val as f32 / 255.0;
            }
            if weight <= 0.0 {
                continue;
            }
            let (r, g, b, a) = color::unpack(source(area.left + col as i32, y));
            let px = &mut pix_row[col * 4..col * 4 + 4];
            let p = color::load(px);
            color::store(px, composite_pixel(p, r, g, b, a * weight, mode, lock_alpha));
        }
    }
    area
}

/// [`composite_masked`] specialized for a solid premultiplied `0xAARRGGBB` fill color.
pub fn composite_solid_masked(
    doc: &mut PhotoDocument,
    layer: LayerId,
    fill: u32,
    coverage: Option<&Mask>,
    opacity: f32,
    mode: LayerBlendMode,
    limit: Option<RectI>,
) -> RectI {
    let Some(lock_alpha) = doc.find_layer(layer).filter(|l| l.is_raster()).map(|l| l.lock_transparency) else {
        return RectI::EMPTY;
    };
    let cov_bounds = limit.is_none().then(|| coverage.map(|c| c.bounds())).flatten();
    let bounds = doc.bounds();
    let selection = doc.selection().cloned();
    let area = {
        let cov = coverage.map(|c| (mask_coverage(c), c.height()));
        clip_area(bounds, cov.as_ref().map(|(c, h)| (c, *h)), selection.as_ref(), limit, cov_bounds)
    };
    let cov = coverage.map(mask_coverage);
    composite_solid_in_area(doc, layer, lock_alpha, fill, cov, selection.as_ref(), opacity, mode, area, bounds)
}

/// Composites a solid premultiplied `0xAARRGGBB` fill of `path` onto a raster layer without allocating a
/// full-document [`Mask`] for non-inverse fills up to 8191 px (`SKCanvas.DrawPath` tight coverage fast path).
#[allow(clippy::too_many_arguments)]
pub fn composite_path_solid(
    doc: &mut PhotoDocument,
    layer: LayerId,
    path: Option<&Path>,
    fill_type: FillType,
    anti_alias: bool,
    fill: u32,
    opacity: f32,
    mode: LayerBlendMode,
) -> RectI {
    let Some(lock_alpha) = doc.find_layer(layer).filter(|l| l.is_raster()).map(|l| l.lock_transparency) else {
        return RectI::EMPTY;
    };
    let bounds = doc.bounds();
    let (w, h) = (bounds.width(), bounds.height());
    if !fill_type.is_inverse() && w >= 1 && h >= 1 && w <= 8191 && h <= 8191 {
        let Some(path) = path else {
            return RectI::EMPTY;
        };
        if opacity <= 0.0 || (fill >> 24) == 0 {
            return RectI::EMPTY;
        }
        let Some(cov) = sharex_render::scan::fill_path_coverage(path, fill_type.rule(), anti_alias, w as u32, h as u32) else {
            return RectI::EMPTY;
        };
        let local = surface::slice_bounds(cov.width, cov.height, &cov.alpha);
        if local.is_empty() {
            return RectI::EMPTY;
        }
        let cov_bounds = RectI::from_xywh(cov.left + local.left, cov.top + local.top, local.width(), local.height());
        let coverage = Coverage { left: cov.left, top: cov.top, width: cov.width, data: &cov.alpha };
        let selection = doc.selection().cloned();
        let area = clip_area(bounds, Some((&coverage, cov.height)), selection.as_ref(), None, Some(cov_bounds));
        if area.is_empty() {
            return area;
        }
        return composite_solid_in_area(doc, layer, lock_alpha, fill, Some(coverage), selection.as_ref(), opacity, mode, area, bounds);
    }
    let mask = crate::imaging::mask_ops::from_path(path, fill_type, w, h, anti_alias);
    composite_solid_masked(doc, layer, fill, Some(&mask), opacity, mode, None)
}

#[allow(clippy::too_many_arguments)]
fn composite_solid_in_area(
    doc: &mut PhotoDocument,
    layer: LayerId,
    lock_alpha: bool,
    fill: u32,
    coverage: Option<Coverage<'_>>,
    selection: Option<&Mask>,
    opacity: f32,
    mode: LayerBlendMode,
    area: RectI,
    bounds: RectI,
) -> RectI {
    let raster = doc.raster_mut(layer).expect("raster layer");
    raster.ensure_covers(bounds);
    if area.is_empty() || opacity <= 0.0 {
        return area;
    }
    let (sr, sg, sb, src_a) = color::unpack(fill);
    if src_a <= 0.0 {
        return area;
    }
    let offset = raster.offset;
    let pixmap = raster.surface.make_mut();
    let stride = pixmap.width() as usize;
    let pixels = pixmap.data_mut();
    let row_w = area.width() as usize;
    let row_h = area.height() as usize;
    let row_bytes = stride * 4;
    let x_byte = (area.left - offset.x) as usize * 4;
    let first_row = (area.top - offset.y) as usize;
    let pix_slice = &mut pixels[first_row * row_bytes..(first_row + row_h) * row_bytes];
    let sel_cov = selection.map(mask_coverage);
    let opaque_replace = mode == LayerBlendMode::Normal && !lock_alpha && (fill >> 24) == 255 && opacity >= 1.0;
    let px_bytes = [(fill >> 16) as u8, (fill >> 8) as u8, fill as u8, 255];

    let process_band = |byte_off: usize, band: &mut [u8]| {
        let start_dy = byte_off / row_bytes;
        for (local_dy, full_row) in band.chunks_exact_mut(row_bytes).enumerate() {
            let y = area.top + (start_dy + local_dy) as i32;
            let pix_row = &mut full_row[x_byte..x_byte + row_w * 4];
            let cov_row = coverage.as_ref().map(|c| c.row(y, area.left, row_w));
            let sel_row = sel_cov.as_ref().map(|s| s.row(y, area.left, row_w));
            composite_solid_row(pix_row, cov_row, sel_row, &px_bytes, sr, sg, sb, src_a, opacity, mode, lock_alpha, opaque_replace);
        }
    };

    if mode == LayerBlendMode::Dissolve {
        process_band(0, pix_slice);
    } else {
        let rows_per_chunk = (row_h / (4 * crate::imaging::cpu_threads())).max(1);
        crate::imaging::par_chunks_mut_with_work(pix_slice, rows_per_chunk * row_bytes, row_w * row_h, process_band);
    }
    area
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn composite_normal_weighted_row(
    pix_row: &mut [u8],
    mask_row: &[u8],
    px_bytes: &[u8; 4],
    sr: f32,
    sg: f32,
    sb: f32,
    src_a: f32,
    opacity: f32,
) {
    for (px, &m) in pix_row.as_chunks_mut::<4>().0.iter_mut().zip(mask_row) {
        if m == 0 {
            continue;
        }
        if m == 255 {
            *px = *px_bytes;
            continue;
        }
        composite_normal_pixel(px, sr, sg, sb, src_a * (opacity * (m as f32 / 255.0)));
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn composite_solid_row(
    pix_row: &mut [u8],
    cov_row: Option<&[u8]>,
    sel_row: Option<&[u8]>,
    px_bytes: &[u8; 4],
    sr: f32,
    sg: f32,
    sb: f32,
    src_a: f32,
    opacity: f32,
    mode: LayerBlendMode,
    lock_alpha: bool,
    opaque_replace: bool,
) {
    if opaque_replace {
        match (cov_row, sel_row) {
            (None, None) => {
                pix_row.as_chunks_mut::<4>().0.fill(*px_bytes);
                return;
            }
            (Some(mask), None) | (None, Some(mask)) => {
                composite_normal_weighted_row(pix_row, mask, px_bytes, sr, sg, sb, src_a, opacity);
                return;
            }
            (Some(cov), Some(sel)) => {
                for ((px, &c), &s) in pix_row.as_chunks_mut::<4>().0.iter_mut().zip(cov).zip(sel) {
                    if c == 0 || s == 0 {
                        continue;
                    }
                    if c == 255 && s == 255 {
                        *px = *px_bytes;
                        continue;
                    }
                    let weight = opacity * (c as f32 / 255.0) * (s as f32 / 255.0);
                    composite_normal_pixel(px, sr, sg, sb, src_a * weight);
                }
                return;
            }
        }
    }

    let normal_fast = mode == LayerBlendMode::Normal && !lock_alpha;
    for (col, px) in pix_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let mut weight = opacity;
        if let Some(cov) = cov_row {
            let c = cov[col];
            if c == 0 {
                continue;
            }
            weight *= c as f32 / 255.0;
        }
        if let Some(sel) = sel_row {
            let s = sel[col];
            if s == 0 {
                continue;
            }
            weight *= s as f32 / 255.0;
        }
        if weight <= 0.0 {
            continue;
        }
        let sa = src_a * weight;
        if normal_fast {
            composite_normal_pixel(px, sr, sg, sb, sa);
        } else {
            let p = color::load(px);
            color::store(px, composite_pixel(p, sr, sg, sb, sa, mode, lock_alpha));
        }
    }
}

/// Normal-mode, unlocked-alpha compositing preserving exact [`composite_pixel`] float math while skipping
/// division when destination alpha is `0` or `255`.
#[inline]
fn composite_normal_pixel(px: &mut [u8], sr: f32, sg: f32, sb: f32, mut sa: f32) {
    if sa <= 0.0 {
        return;
    }
    if sa > 1.0 {
        sa = 1.0;
    }
    match px[3] {
        0 => color::store(px, color::pack(sr * sa, sg * sa, sb * sa, sa)),
        255 => {
            let inv = 1.0 - sa;
            let dr = px[0] as f32 / 255.0;
            let dg = px[1] as f32 / 255.0;
            let db = px[2] as f32 / 255.0;
            color::store(px, color::pack(sr * sa + dr * inv, sg * sa + dg * inv, sb * sa + db * inv, sa + inv));
        }
        _ => {
            color::store(px, composite_pixel(color::load(px), sr, sg, sb, sa, LayerBlendMode::Normal, false));
        }
    }
}

/// `LayerOps.StrokeSelection` (Edit > Stroke): a ring `width` wide along the selection's outline (inside it, centred
/// on it or outside it), feathered by 0.75, composited in `color`. Returns the changed rectangle; nothing without a
/// selection.
pub fn stroke_selection(
    doc: &mut PhotoDocument,
    layer: LayerId,
    width: f32,
    color: crate::color::Color,
    position: crate::shape::StrokePosition,
    opacity: f32,
    mode: LayerBlendMode,
) -> RectI {
    use crate::imaging::mask_ops::{self, SelectionMode};
    use crate::shape::StrokePosition;
    let Some(selection) = doc.selection().cloned() else { return RectI::EMPTY };
    let distance = if position == StrokePosition::Center { width / 2.0 } else { width };
    let outer = if position == StrokePosition::Inside { selection.clone() } else { mask_ops::morph(&selection, distance) };
    let inner = if position == StrokePosition::Outside { selection.clone() } else { mask_ops::morph(&selection, -distance) };
    let Some(mut ring) = mask_ops::combine(Some(&outer), &inner, SelectionMode::Subtract) else { return RectI::EMPTY };
    mask_ops::blur(ring.make_mut(), 0.75);
    let c = color::from_color(color);
    doc.set_selection_live(None);
    let changed = composite_solid_masked(doc, layer, c, Some(&ring), opacity, mode, None);
    doc.set_selection_live(Some(selection));
    changed
}

/// Erases layer pixels by coverage and the selection (`LayerOps.EraseMasked`). Returns the changed rectangle.
pub fn erase_masked(doc: &mut PhotoDocument, layer: LayerId, coverage: Option<&Mask>, opacity: f32) -> RectI {
    let bounds = doc.bounds();
    let selection = doc.selection().cloned();
    let mut area = coverage.map_or_else(|| doc.selection_bounds(), |c| c.bounds());
    area.intersect(bounds);
    let Some(raster) = doc.raster_mut(layer) else { return RectI::EMPTY };
    raster.ensure_covers(bounds);
    let offset = raster.offset;
    let pixmap = raster.surface.make_mut();
    let stride = pixmap.width() as usize;
    let pixels = pixmap.data_mut();
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            let cov = coverage.map_or(1.0, |c| c.get(x, y) as f32 / 255.0);
            let sel = selection.as_ref().map_or(1.0, |m| m.get(x, y) as f32 / 255.0);
            let weight = opacity * cov * sel;
            if weight <= 0.0 {
                continue;
            }
            let i = ((y - offset.y) as usize * stride + (x - offset.x) as usize) * 4;
            let p = color::load(&pixels[i..i + 4]);
            color::store(&mut pixels[i..i + 4], scale_pixel(p, ((1.0 - weight) * 255.0) as i32));
        }
    }
    area
}

/// A gradient drawn into a document-sized image (`RenderGradient`). Diamond comes from the gradient's 256 entry
/// table; the other types are Skia's shaders. With `dither` every type is drawn from the stops in floating point and
/// dithered, as C# has Skia dither them, so a smooth gradient shows no bands.
pub fn render_gradient(gradient: &GradientDefinition, start: Point, end: Point, width: i32, height: i32, dither: bool) -> Pixmap {
    let mut result = crate::surface::new_pixmap(width, height);
    let area = crate::geometry::Rect::new(0.0, 0.0, width as f32, height as f32);
    if dither {
        let shape = crate::resources::GradientShape::new(gradient.gradient_type, true, start, end, tiny_skia::Transform::identity());
        gradient.fill_shape_dithered(&mut result, area, &shape);
        return result;
    }
    if gradient.gradient_type == GradientType::Diamond {
        let lut = gradient.build_lut();
        let (ax, ay) = (end.x - start.x, end.y - start.y);
        let length = crate::imaging::color_math::max_nan(0.5, (ax * ax + ay * ay).sqrt());
        let (ux, uy) = (ax / length, ay / length);
        let (vx, vy) = (-uy, ux);
        crate::imaging::par_chunks_mut(result.data_mut(), width as usize * 4, |start_byte, row| {
            let y = (start_byte / (width as usize * 4)) as i32;
            for x in 0..width {
                let (dx, dy) = (x as f32 + 0.5 - start.x, y as f32 + 0.5 - start.y);
                let t = ((dx * ux + dy * uy).abs() + (dx * vx + dy * vy).abs()) / length;
                let i = x as usize * 4;
                color::store(&mut row[i..i + 4], lut[((t * 255.0) as i32).clamp(0, 255) as usize]);
            }
        });
        return result;
    }
    gradient.fill_with_dither(&mut result, area, start, end, tiny_skia::Transform::identity(), false);
    result
}

/// The selected pixels of a raster layer and where they lie in the document, for a floating layer. With `cut` they
/// leave a hole: transparent, or `background` on a layer with locked transparency.
pub(crate) fn lift_selected(doc: &mut PhotoDocument, layer: LayerId, selection: &Mask, cut: bool, background: Color) -> (Pixmap, PointI) {
    let lock_transparency = doc.find_layer(layer).is_some_and(|l| l.lock_transparency);
    let (document, bounds) = (doc.bounds(), doc.selection_bounds());
    let raster = doc.raster_mut(layer).expect("a raster layer");
    raster.ensure_covers(document);
    let pixels = image_ops::extract_masked(raster.surface.pixmap(), raster.offset, selection, bounds);
    if cut && lock_transparency {
        composite_solid_masked(doc, layer, color::from_color(background), None, 1.0, LayerBlendMode::Normal, None);
    } else if cut {
        erase_masked(doc, layer, Some(selection), 1.0);
    }
    (pixels, PointI::new(bounds.left, bounds.top))
}

/// Merges a floating layer back into the raster layer its pixels came from, which becomes the active one. False,
/// changing nothing, when the floating layer is gone.
pub(crate) fn drop_floating(doc: &mut PhotoDocument, floating: LayerId, base: LayerId) -> bool {
    let Some((pixels, offset)) = doc.find_layer(floating).and_then(|l| l.as_raster()).map(|r| (r.surface.clone(), r.offset)) else { return false };
    let bounds = doc.bounds();
    let raster = doc.raster_mut(base).expect("a raster layer");
    raster.ensure_covers(bounds);
    let (dx, dy) = (offset.x - raster.offset.x, offset.y - raster.offset.y);
    crate::skia::draw(raster.surface.make_mut(), pixels.pixmap(), dx, dy, crate::skia::SkBlend::SrcOver, 255);
    doc.remove_layer(floating);
    doc.active_layer = Some(base);
    true
}

/// Turns a locked Background layer into a normal layer, renaming "Background" to "Layer 0" (`UnlockBackground`).
pub fn unlock_background(layer: &mut Layer) {
    if !layer.is_raster() || !layer.is_background {
        return;
    }
    layer.set_background(false);
    if layer.name == sharex_l10n::tr(s::LayerNames_Background) {
        layer.name = sharex_l10n::tr(s::LayerNames_Layer0).to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;
    use crate::geometry::{PointI, Rect};
    use crate::imaging::mask_ops;
    use crate::sk_path::SkPath;
    use crate::surface::Surface;
    use tiny_skia::{Path, PathBuilder};

    fn seeded_doc(w: i32, h: i32, lock_alpha: bool, selection: Option<Mask>) -> (PhotoDocument, LayerId) {
        let mut pixmap = crate::surface::new_pixmap(w, h);
        for y in 0..h {
            for x in 0..w {
                let a = match (x + y * 3) % 5 {
                    0 => 0,
                    1 => 255,
                    2 => 128,
                    3 => 64,
                    _ => 255,
                };
                let c = Color::rgba(((x * 17) & 255) as u8, ((y * 29) & 255) as u8, (((x ^ y) * 13) & 255) as u8, a);
                let i = (y * w + x) as usize * 4;
                color::store(&mut pixmap.data_mut()[i..i + 4], color::from_color(c));
            }
        }
        let mut doc = PhotoDocument::with_options(w, h, 72.0, false, None);
        let root = doc.root().id();
        let mut layer = Layer::raster("Base", Surface::from_pixmap(pixmap), PointI::new(0, 0));
        layer.lock_transparency = lock_alpha;
        let id = layer.id();
        doc.add_to_group(root, layer, None);
        doc.set_selection_live(selection);
        (doc, id)
    }

    fn gradient_mask(w: i32, h: i32) -> Mask {
        let mut m = Mask::new(w, h, 0);
        let data = m.make_mut().data_mut();
        for y in 2..(h - 3) {
            for x in 3..(w - 2) {
                data[(y * w + x) as usize] = if (x + y) % 7 == 0 {
                    0
                } else if x > w / 3 && x < w * 2 / 3 && y > h / 3 && y < h * 2 / 3 {
                    255
                } else {
                    ((x * 11 + y * 5) % 254 + 1) as u8
                };
            }
        }
        m
    }

    fn rect_path(l: f32, t: f32, r: f32, b: f32) -> Path {
        let mut sk = SkPath::new();
        sk.add_rect(Rect::new(l, t, r, b), 0);
        sk.to_vector_path(FillType::Winding).to_path().unwrap()
    }

    fn ellipse_path(l: f32, t: f32, r: f32, b: f32) -> Path {
        let mut sk = SkPath::new();
        sk.add_oval(Rect::new(l, t, r, b), 1);
        sk.to_vector_path(FillType::Winding).to_path().unwrap()
    }

    fn star_path(cx: f32, cy: f32, r: f32) -> Path {
        let mut pb = PathBuilder::new();
        for k in 0..5 {
            let a = -std::f32::consts::FRAC_PI_2 + (k * 2 % 5) as f32 * std::f32::consts::TAU / 5.0;
            let (s, c) = a.sin_cos();
            let (x, y) = (cx + c * r, cy + s * r);
            if k == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        pb.close();
        pb.finish().unwrap()
    }

    #[test]
    fn composite_path_solid_matches_reference_from_path() {
        let (w, h) = (64, 48);
        let sel = gradient_mask(w, h);
        let rect = rect_path(6.0, 5.0, 54.0, 41.0);
        let sub_rect = rect_path(6.25, 5.5, 42.75, 35.25);
        let oval = ellipse_path(8.0, 6.0, 56.0, 42.0);
        let star = star_path(32.0, 24.0, 20.0);
        let clipped = rect_path(-10.0, -5.0, 28.0, 22.0);
        let outside = rect_path(100.0, 100.0, 120.0, 120.0);

        let paths: [(&str, Option<&Path>); 7] = [
            ("rect", Some(&rect)),
            ("sub_rect", Some(&sub_rect)),
            ("ellipse", Some(&oval)),
            ("star", Some(&star)),
            ("clipped", Some(&clipped)),
            ("outside", Some(&outside)),
            ("empty", None),
        ];

        let fills = [FillType::Winding, FillType::EvenOdd, FillType::InverseWinding, FillType::InverseEvenOdd];
        let colors = [color::from_color(Color::rgb(210, 40, 90)), color::from_color(Color::rgba(30, 140, 220, 160))];
        let modes = [LayerBlendMode::Normal, LayerBlendMode::Multiply, LayerBlendMode::Screen, LayerBlendMode::LinearDodge, LayerBlendMode::Clear];

        for (pname, path) in paths {
            for fill_type in fills {
                for aa in [true, false] {
                    for fill in colors {
                        for opacity in [1.0f32, 0.55] {
                            for use_sel in [false, true] {
                                for lock_alpha in [false, true] {
                                    for mode in modes {
                                        let selection = use_sel.then(|| sel.clone());
                                        let (mut doc_ref, id_ref) = seeded_doc(w, h, lock_alpha, selection.clone());
                                        let (mut doc_fast, id_fast) = seeded_doc(w, h, lock_alpha, selection);

                                        let mask = mask_ops::from_path(path, fill_type, w, h, aa);
                                        let area_ref = composite_masked(&mut doc_ref, id_ref, |_, _| fill, Some(&mask), opacity, mode, None);
                                        let area_fast = composite_path_solid(&mut doc_fast, id_fast, path, fill_type, aa, fill, opacity, mode);

                                        assert_eq!(
                                            area_fast, area_ref,
                                            "dirty rect mismatch: path={pname} fill_type={fill_type:?} aa={aa} opacity={opacity} sel={use_sel} lock={lock_alpha} mode={mode:?}"
                                        );
                                        assert_eq!(
                                            doc_fast.find_layer(id_fast).unwrap().as_raster().unwrap().surface.pixmap().data(),
                                            doc_ref.find_layer(id_ref).unwrap().as_raster().unwrap().surface.pixmap().data(),
                                            "pixel mismatch: path={pname} fill_type={fill_type:?} aa={aa} fill={fill:#08x} opacity={opacity} sel={use_sel} lock={lock_alpha} mode={mode:?}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn composite_solid_masked_parallel_and_modes_match_reference() {
        let (w, h) = (320, 240);
        let cov = gradient_mask(w, h);
        let sel = gradient_mask(w, h);
        let fill = color::from_color(Color::rgb(25, 180, 95));

        for mode in crate::blend::paint_modes().into_iter().filter(|&m| m != LayerBlendMode::Dissolve) {
            for lock_alpha in [false, true] {
                for opacity in [0.0f32, 0.45, 1.0] {
                    let (mut doc_ref, id_ref) = seeded_doc(w, h, lock_alpha, Some(sel.clone()));
                    let (mut doc_fast, id_fast) = seeded_doc(w, h, lock_alpha, Some(sel.clone()));

                    let area_ref = composite_masked(&mut doc_ref, id_ref, |_, _| fill, Some(&cov), opacity, mode, None);
                    let area_fast = composite_solid_masked(&mut doc_fast, id_fast, fill, Some(&cov), opacity, mode, None);

                    assert_eq!(area_fast, area_ref, "area mismatch for {mode:?} lock={lock_alpha} opacity={opacity}");
                    assert_eq!(
                        doc_fast.find_layer(id_fast).unwrap().as_raster().unwrap().surface.pixmap().data(),
                        doc_ref.find_layer(id_ref).unwrap().as_raster().unwrap().surface.pixmap().data(),
                        "pixel mismatch for {mode:?} lock={lock_alpha} opacity={opacity}"
                    );
                }
            }
        }
    }

    #[test]
    fn from_path_and_mask_bounds_match_reference() {
        let (w, h) = (120, 90);
        let small = rect_path(10.0, 10.0, 30.0, 30.0);
        let large = ellipse_path(5.0, 5.0, 115.0, 85.0);
        let clipped = star_path(-5.0, 45.0, 40.0);
        let outside = rect_path(200.0, 200.0, 240.0, 240.0);

        for (name, path) in [("small", Some(&small)), ("large", Some(&large)), ("clipped", Some(&clipped)), ("outside", Some(&outside)), ("none", None)] {
            for fill_type in FillType::ALL {
                for aa in [true, false] {
                    let expected = sharex_render::scan::fill_path_mask(path, fill_type.rule(), fill_type.is_inverse(), aa, w as u32, h as u32);
                    let got = mask_ops::from_path(path, fill_type, w, h, aa);
                    assert_eq!(got.data(), expected.as_slice(), "from_path mismatch for {name} {fill_type:?} aa={aa}");
                }
            }
        }

        let empty = Mask::new(w, h, 0);
        assert_eq!(empty.bounds(), RectI::EMPTY);
        for (px, py) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (47, 53)] {
            let mut single = Mask::new(w, h, 0);
            single.make_mut().set(px, py, 1);
            assert_eq!(single.bounds(), RectI::from_xywh(px, py, 1, 1));
        }
        let mut disjoint = Mask::new(w, h, 0);
        disjoint.make_mut().set(80, 12, 5);
        disjoint.make_mut().set(14, 77, 255);
        disjoint.make_mut().set(99, 40, 128);
        assert_eq!(disjoint.bounds(), RectI::new(14, 12, 100, 78));
    }

    /// The premultiplied RGBA bytes of pixel (`x`, `y`).
    fn px(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        p.data()[i..i + 4].try_into().unwrap()
    }

    /// Dithering spreads a value between two levels over both of them, keeping each 8 x 8 block's average, so a
    /// gradient too long for its levels has no bands; every pixel stays within a level of the undithered one.
    #[test]
    fn a_dithered_gradient_keeps_its_average_and_varies_between_levels() {
        let g = GradientDefinition::two_color(Color::rgb(0, 0, 0), Color::rgb(40, 40, 40), "test");
        let (w, h) = (512, 8);
        let (start, end) = (Point::new(0.0, 4.0), Point::new(w as f32, 4.0));
        let plain = render_gradient(&g, start, end, w, h, false);
        let dithered = render_gradient(&g, start, end, w, h, true);
        let mut mixed = 0;
        for x in 0..w as u32 {
            let values: Vec<i32> = (0..h as u32).map(|y| px(&dithered, x, y)[0] as i32).collect();
            for y in 0..h as u32 {
                assert_eq!(px(&dithered, x, y)[3], 255);
                assert!((px(&dithered, x, y)[0] as i32 - px(&plain, x, y)[0] as i32).abs() <= 1, "({x}, {y})");
            }
            let exact = 40.0 * (x as f32 + 0.5) / w as f32;
            let mean = values.iter().sum::<i32>() as f32 / h as f32;
            assert!((mean - exact).abs() <= 0.5, "column {x}: {mean} for {exact}");
            if values.iter().any(|&v| v != values[0]) {
                mixed += 1;
            }
        }
        assert!(mixed > w / 2, "only {mixed} columns are dithered");
    }

    /// Outside the gradient, where the color is a stop's own, every pixel is exactly that color.
    #[test]
    fn dithering_leaves_flat_color_flat() {
        let g = GradientDefinition::two_color(Color::rgb(10, 200, 77), Color::rgb(250, 3, 128), "test");
        for gradient_type in GradientType::ALL {
            let g = GradientDefinition { gradient_type, ..g.clone() };
            let out = render_gradient(&g, Point::new(20.0, 20.0), Point::new(28.0, 20.0), 64, 64, true);
            // Past the end (an Angle gradient has none: it goes all the way round).
            if gradient_type != GradientType::Angle {
                assert_eq!(px(&out, 63, 63), [250, 3, 128, 255], "{gradient_type:?}");
            }
        }
        let linear = render_gradient(&g, Point::new(20.0, 0.0), Point::new(28.0, 0.0), 64, 16, true);
        for y in 0..16 {
            for x in 0..20 {
                assert_eq!(px(&linear, x, y), [10, 200, 77, 255]);
            }
        }
    }

    /// Transparent stops: alpha is not dithered and no color channel goes over it.
    #[test]
    fn dithering_keeps_premultiplied_colors_valid() {
        let g = GradientDefinition::two_color(Color::rgba(255, 128, 0, 0), Color::rgba(255, 128, 0, 255), "test");
        let plain = render_gradient(&g, Point::new(0.0, 0.0), Point::new(300.0, 0.0), 300, 8, false);
        let out = render_gradient(&g, Point::new(0.0, 0.0), Point::new(300.0, 0.0), 300, 8, true);
        for y in 0..8 {
            for x in 0..300 {
                let [r, g, b, a] = px(&out, x, y);
                assert!(r <= a && g <= a && b <= a, "({x}, {y})");
                assert!((a as i32 - px(&plain, x, y)[3] as i32).abs() <= 1, "({x}, {y})");
            }
        }
    }
}
