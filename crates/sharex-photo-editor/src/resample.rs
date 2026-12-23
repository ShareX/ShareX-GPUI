//! Images drawn through a matrix as SkiaSharp 3.119 draws them with `SKCanvas.DrawImage` and sampling options
//! (`ImageOps.Transform`, `ImageOps.Resize`, `MaskOps.Transform` and the document transforms).
//!
//! Skia takes one of four paths, and each rounds differently, so this takes the same one:
//! - A colour image moved without antialiasing, or moved by whole pixels, with a sampler that leaves an unscaled
//!   image unchanged, is copied with the sprite blitter (`SkTreatAsSprite`).
//! - Nearest neighbour through scale and translate on a colour image uses the legacy bitmap sampler
//!   (`SkBitmapProcState`, in 32.32 fixed point).
//! - Other nearest-neighbour draws, and bilinear draws by whole pixels, run in the 8-bit raster pipeline.
//! - Bilinear with the nearest mipmap level through scale and translate on a colour image also uses the legacy
//!   sampler, with its 4-bit weights; elsewhere it runs in the 8-bit pipeline's `bilerp_clamp_8888` on that level, as
//!   colour images drawn bilinear under perspective do ([`draw_image_bilerp_8888`]).
//! - Bilinear (with mipmaps, built as `SkMipmap` builds them) and the cubics run in the float pipeline.
//!
//! The pixels drawn are Skia's too: for a rectangle, edges rounded half up without antialiasing and `antifillrect`'s
//! 8-bit edges with it; for other shapes, the fixed-point edge walker without antialiasing and, with it, Skia's own
//! path fill (`sharex_render::scan`: the analytic rasterizer, or 4 x 4 supersampling for small paths), including
//! which fully covered pixels it hands the blitter through a mask.

use sharex_l10n::{Key, photo_editor as s};
use tiny_skia::Pixmap;

use crate::geometry::{Matrix, Point, Rect};
use crate::skia;
use crate::surface::MaskData;

/// How pixels are resampled when an image is scaled, rotated or warped (`ResampleMethod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResampleMethod {
    NearestNeighbor,
    Bilinear,
    Bicubic,
    BicubicSmoother,
    BicubicSharper,
    Lanczos,
}

impl ResampleMethod {
    pub const ALL: [ResampleMethod; 6] =
        [Self::NearestNeighbor, Self::Bilinear, Self::Bicubic, Self::BicubicSmoother, Self::BicubicSharper, Self::Lanczos];

    /// The C# enum member name.
    pub fn id(self) -> &'static str {
        match self {
            Self::NearestNeighbor => "NearestNeighbor",
            Self::Bilinear => "Bilinear",
            Self::Bicubic => "Bicubic",
            Self::BicubicSmoother => "BicubicSmoother",
            Self::BicubicSharper => "BicubicSharper",
            Self::Lanczos => "Lanczos",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    pub fn name_key(self) -> Key {
        match self {
            Self::NearestNeighbor => s::Enum_ResampleMethod_NearestNeighbor,
            Self::Bilinear => s::Enum_ResampleMethod_Bilinear,
            Self::Bicubic => s::Enum_ResampleMethod_Bicubic,
            Self::BicubicSmoother => s::Enum_ResampleMethod_BicubicSmoother,
            Self::BicubicSharper => s::Enum_ResampleMethod_BicubicSharper,
            Self::Lanczos => s::Enum_ResampleMethod_Lanczos,
        }
    }

    pub fn name(self) -> &'static str {
        sharex_l10n::tr(self.name_key())
    }

    /// `ImageOps.GetSampling`. Lanczos is drawn with Catmull-Rom, as in C#.
    pub fn sampling(self) -> Sampling {
        match self {
            Self::NearestNeighbor => Sampling::Nearest,
            Self::Bilinear => Sampling::LinearMipmap,
            Self::BicubicSmoother => Sampling::MITCHELL,
            Self::BicubicSharper => Sampling::Cubic { b: 0.0, c: 0.75 },
            Self::Bicubic | Self::Lanczos => Sampling::CATMULL_ROM,
        }
    }
}

/// Skia's sampling options (`SKSamplingOptions`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sampling {
    /// `SKFilterMode.Nearest`, no mipmaps.
    Nearest,
    /// `SKFilterMode.Linear`, no mipmaps. Only alpha masks are drawn this way here; on a colour image it runs the
    /// float bilinear path, where Skia has an 8-bit one.
    Linear,
    /// `SKFilterMode.Linear` with `SKMipmapMode.Linear`.
    LinearMipmap,
    /// `SKFilterMode.Linear` with `SKMipmapMode.Nearest`, as Skia's FreeType scaler context scales a bitmap glyph.
    LinearMipmapNearest,
    /// `SKCubicResampler(B, C)`.
    Cubic { b: f32, c: f32 },
}

impl Sampling {
    pub const MITCHELL: Sampling = Sampling::Cubic { b: 1.0 / 3.0, c: 1.0 / 3.0 };
    pub const CATMULL_ROM: Sampling = Sampling::Cubic { b: 0.0, c: 0.5 };

    /// `SkSamplingPriv::NoChangeWithIdentityMatrix`.
    fn no_change_with_identity(self) -> bool {
        !matches!(self, Sampling::Cubic { b, .. } if b != 0.0)
    }
}

/// Draws `source` through `matrix` onto `target` with Source Over, as `SKCanvas.SetMatrix(matrix)` then
/// `DrawImage(image, 0, 0, sampling, paint)` with the paint's antialiasing.
pub fn draw_image(target: &mut Pixmap, source: &Pixmap, matrix: &Matrix, sampling: Sampling, anti_alias: bool) {
    draw_image_with(target, source, matrix, sampling, anti_alias, None);
}

/// The mipmap levels of an image (`SkMipmap`), built once for drawing it many times at different scales with
/// [`draw_image_with_mipmaps`] (a window redrawing the same image as it pans).
#[derive(Clone, Debug, Default)]
pub struct Mipmaps {
    levels: Vec<Level>,
}

impl Mipmaps {
    /// `SkMipmap::Build` for a colour image.
    pub fn build(source: &Pixmap) -> Self {
        Mipmaps { levels: build_mips(Src { w: source.width() as i32, h: source.height() as i32, ch: 4, data: source.data() }) }
    }
}

/// [`draw_image`] with [`Sampling::LinearMipmap`], from mipmap levels built beforehand from `source`.
pub fn draw_image_with_mipmaps(target: &mut Pixmap, source: &Pixmap, mipmaps: &Mipmaps, matrix: &Matrix, anti_alias: bool) {
    draw_image_with(target, source, matrix, Sampling::LinearMipmap, anti_alias, Some(&mipmaps.levels));
}

fn draw_image_with(target: &mut Pixmap, source: &Pixmap, matrix: &Matrix, sampling: Sampling, anti_alias: bool, mipmaps: Option<&[Level]>) {
    let src = Src { w: source.width() as i32, h: source.height() as i32, ch: 4, data: source.data() };
    if let Some((x, y)) = sprite_offset(matrix, src.w, src.h, sampling, anti_alias) {
        skia::draw(target, source, x, y, skia::SkBlend::SrcOver, 255);
        return;
    }
    let (w, h) = (target.width() as i32, target.height() as i32);
    for_each_tile(target.data_mut(), w, h, 4, matrix, src.w, src.h, |dst, m| draw(dst, src, m, sampling, anti_alias, mipmaps));
}

/// `draw_image` for alpha masks. Skia never copies an alpha-only image as a sprite, so these always go through the
/// pipeline.
pub fn draw_mask(target: &mut MaskData, source: &MaskData, matrix: &Matrix, sampling: Sampling, anti_alias: bool) {
    let src = Src { w: source.width(), h: source.height(), ch: 1, data: source.data() };
    let (w, h) = (target.width(), target.height());
    for_each_tile(target.data_mut(), w, h, 1, matrix, src.w, src.h, |dst, m| draw(dst, src, m, sampling, anti_alias, None));
}

/// Clears the pixels of a mask an aliased path fill of the `width` x `height` rectangle mapped by `matrix` covers
/// (`SKPath.AddRect`, `Transform`, then `DrawPath` with `SKBlendMode.Clear`).
pub fn clear_footprint(target: &mut MaskData, matrix: &Matrix, width: i32, height: i32) {
    let (tw, th) = (target.width(), target.height());
    if !matrix.values.iter().all(|v| v.is_finite()) {
        return;
    }
    // C# transforms the path to device space first; a tile then moves its points by the tile's origin.
    let (device, device_bounds) = device_polygon(matrix, width, height);
    for_each_tile(target.data_mut(), tw, th, 1, matrix, width, height, |dst, _| {
        let (ox, oy) = (dst.ox as f32, dst.oy as f32);
        let shift = |x: f64, o: f32| (x as f32 - o) as f64;
        let poly: Vec<(f64, f64)> = device.iter().map(|&(x, y)| (shift(x, ox), shift(y, oy))).collect();
        let b = &device_bounds;
        let bounds = [shift(b[0], ox), shift(b[1], oy), shift(b[2], ox), shift(b[3], oy)];
        let poly = aliased_polygon(poly, bounds, dst.w, dst.h);
        let Some(cov) = (if poly.len() < 3 { None } else { edge_fill(&poly, dst.w, dst.h) }) else { return };
        for y in cov.y0..cov.y0 + cov.h {
            for x in cov.x0..cov.x0 + cov.w {
                if cov.get(x, y) != 0 {
                    let i = dst.index(x, y);
                    dst.data[i] = 0;
                }
            }
        }
    });
}

/// Skia's bitmap device draws on targets wider or taller than this in tiles of this size (`SkDrawTiler`), so its
/// fixed-point rasterizers never see coordinates past it.
const MAX_TILE: i32 = 8192 - 1;

/// Runs `draw` once for the whole target, or, when the drawn image reaches past `MAX_TILE`, once a tile as
/// `SkDrawTiler` does: tiles of `MAX_TILE` from the drawing's own top-left, each with the matrix moved by the tile's
/// origin.
#[allow(clippy::too_many_arguments)]
fn for_each_tile(data: &mut [u8], w: i32, h: i32, ch: usize, matrix: &Matrix, sw: i32, sh: i32, mut draw: impl FnMut(&mut Dst, &Matrix)) {
    let whole = |data: &mut [u8], draw: &mut dyn FnMut(&mut Dst, &Matrix)| draw(&mut Dst { w, h, stride: w, ox: 0, oy: 0, ch, data }, matrix);
    if w <= MAX_TILE && h <= MAX_TILE {
        return whole(data, &mut draw);
    }
    let r = matrix.map_rect(Rect::from_xywh(0.0, 0.0, sw as f32, sh as f32));
    let (left, top) = ((r.left.floor() as i32).max(0), (r.top.floor() as i32).max(0));
    let (right, bottom) = ((r.right.ceil() as i32).min(w), (r.bottom.ceil() as i32).min(h));
    if left >= right || top >= bottom {
        return;
    }
    if right <= MAX_TILE && bottom <= MAX_TILE {
        return whole(data, &mut draw);
    }
    let mut oy = top;
    while oy < bottom {
        let mut ox = left;
        while ox < right {
            let tile = Matrix::translation(-ox as f32, -oy as f32);
            let m = if matrix.has_perspective() {
                Matrix::concat(&tile, matrix)
            } else {
                let mut m = *matrix;
                m.values[2] += -ox as f32;
                m.values[5] += -oy as f32;
                m
            };
            let mut dst = Dst { w: MAX_TILE.min(w - ox), h: MAX_TILE.min(h - oy), stride: w, ox, oy, ch, data };
            draw(&mut dst, &m);
            ox += MAX_TILE;
        }
        oy += MAX_TILE;
    }
}

/// The premultiplied pixel `canvas.Clear(color)` stores: the colour premultiplied in floats, then rounded.
pub fn clear_pixel(c: crate::color::Color) -> [u8; 4] {
    let a = c.a as f32 * (1.0 / 255.0);
    let ch = |v: u8| ((v as f32 * (1.0 / 255.0) * a) * 255.0 + 0.5) as u8;
    [ch(c.r), ch(c.g), ch(c.b), c.a]
}

/// `canvas.Clear(color)`: every pixel set to [`clear_pixel`] of the colour.
pub(crate) fn clear(pixmap: &mut Pixmap, c: crate::color::Color) {
    let p = clear_pixel(c);
    for px in pixmap.data_mut().chunks_exact_mut(4) {
        px.copy_from_slice(&p);
    }
}

#[derive(Clone, Copy)]
struct Src<'a> {
    w: i32,
    h: i32,
    ch: usize,
    data: &'a [u8],
}

impl Src<'_> {
    #[inline]
    fn texel(&self, x: i32, y: i32) -> [u8; 4] {
        let i = (y as usize * self.w as usize + x as usize) * self.ch;
        if self.ch == 4 { [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]] } else { [0, 0, 0, self.data[i]] }
    }
}

/// The target, or one tile of it: `w` x `h` pixels at (`ox`, `oy`) in rows `stride` pixels apart.
struct Dst<'a> {
    w: i32,
    h: i32,
    stride: i32,
    ox: i32,
    oy: i32,
    ch: usize,
    data: &'a mut [u8],
}

impl Dst<'_> {
    #[inline]
    fn index(&self, x: i32, y: i32) -> usize {
        ((y + self.oy) as usize * self.stride as usize + (x + self.ox) as usize) * self.ch
    }
}

/// A mipmap level (`SkMipmap::Level`), in the base image's channel layout.
#[derive(Clone, Debug, Default)]
struct Level {
    w: i32,
    h: i32,
    data: Vec<u8>,
}

impl Level {
    fn src(&self, ch: usize) -> Src<'_> {
        Src { w: self.w, h: self.h, ch, data: &self.data }
    }
}

/// `SkTreatAsSprite`: where a colour image is copied rather than sampled.
fn sprite_offset(m: &Matrix, w: i32, h: i32, sampling: Sampling, aa: bool) -> Option<(i32, i32)> {
    let v = &m.values;
    if !sampling.no_change_with_identity() || v[1] != 0.0 || v[3] != 0.0 || v[6] != 0.0 || v[7] != 0.0 || v[8] != 1.0 {
        return None;
    }
    let round = |x: f32| (x + 0.5).floor() as i32;
    let (ix, iy) = (round(v[2]), round(v[5]));
    if !aa && v[0] == 1.0 && v[4] == 1.0 {
        return Some((ix, iy));
    }
    if v[0] < 0.0 || v[4] < 0.0 {
        return None;
    }
    // With antialiasing the image must land on whole pixels to within 1/16.
    let shift = if aa { 4 } else { 0 };
    let scale = (1 << shift) as f32;
    let dst = m.map_rect(Rect::from_xywh(0.0, 0.0, w as f32, h as f32));
    let isrc = [ix << shift, iy << shift, (ix + w) << shift, (iy + h) << shift];
    let idst = [round(dst.left * scale), round(dst.top * scale), round(dst.right * scale), round(dst.bottom * scale)];
    (isrc == idst).then_some((ix, iy))
}

fn draw(dst: &mut Dst, src: Src, m: &Matrix, sampling: Sampling, aa: bool, mipmaps: Option<&[Level]>) {
    if src.w <= 0 || src.h <= 0 || !m.values.iter().all(|v| v.is_finite()) {
        return;
    }
    let Some(inv) = m.try_invert() else { return };
    let Some(cov) = coverage(m, src.w, src.h, dst.w, dst.h, aa) else { return };
    let iv = &inv.values;
    let scale_translate = iv[1] == 0.0 && iv[3] == 0.0 && iv[6] == 0.0 && iv[7] == 0.0 && iv[8] == 1.0;
    if dst.ch == 4 && sampling == Sampling::Nearest && scale_translate && legacy_handles(&inv, src.w, src.h) {
        return legacy_nearest(dst, src, &inv, &cov);
    }
    let mut built = Vec::new();
    let (src, inv) = if sampling == Sampling::LinearMipmapNearest { nearest_level(src, &inv, mipmaps, &mut built) } else { (src, inv) };
    if dst.ch == 4 && src.ch == 4 && sampling == Sampling::LinearMipmapNearest && scale_translate && legacy_handles(&inv, src.w, src.h) {
        return legacy_bilerp(dst, src, &inv, &cov);
    }
    let iv = &inv.values;
    let integer_translate = scale_translate && iv[0] == 1.0 && iv[4] == 1.0 && iv[2] == iv[2] as i32 as f32 && iv[5] == iv[5] as i32 as f32;
    // `tweak_sampling`: bilinear by whole pixels is nearest neighbour.
    let nearest = sampling == Sampling::Nearest || (matches!(sampling, Sampling::Linear | Sampling::LinearMipmap | Sampling::LinearMipmapNearest) && integer_translate);
    if nearest {
        return for_each(dst, &cov, |x, y| lowp_nearest(src, &inv, x, y), store_lowp);
    }
    // `bilerp_clamp_8888` on the chosen level, in the 8-bit pipeline.
    if dst.ch == 4 && src.ch == 4 && sampling == Sampling::LinearMipmapNearest {
        return for_each(dst, &cov, |x, y| lowp_bilerp(src, &inv, x, y), store_lowp);
    }
    match sampling {
        Sampling::Cubic { b, c } => {
            let rows = cubic_rows(b, c);
            let fast = src.ch == 4;
            for_each(dst, &cov, |x, y| {
                let (sx, sy) = map(&inv, x as f32 + 0.5, y as f32 + 0.5);
                cubic(src, sx, sy, &rows, fast)
            }, store_highp)
        }
        Sampling::LinearMipmap => {
            let mips = MipChoice::new(src, &inv, mipmaps);
            for_each(dst, &cov, |x, y| mips.sample(src, x, y), store_highp)
        }
        _ => for_each(dst, &cov, |x, y| {
            let (sx, sy) = map(&inv, x as f32 + 0.5, y as f32 + 0.5);
            bilinear(src, sx, sy)
        }, store_highp),
    }
}

/// Runs a shader and a store over every covered pixel. Each pixel is computed on its own, so the rows are split
/// over the CPU's threads ([`par_rows`]) with the same results.
fn for_each<T>(dst: &mut Dst, cov: &Coverage, shade: impl Fn(i32, i32) -> T + Sync, store: fn(&mut Dst, usize, T, u8, bool)) {
    par_rows(dst, cov.y0, cov.y0 + cov.h, cov.w, |dst, y0, y1| {
        for y in y0..y1 {
            for x in cov.x0..cov.x0 + cov.w {
                let c = cov.get(x, y);
                if c == 0 {
                    continue;
                }
                let color = shade(x, y);
                let i = dst.index(x, y);
                store(dst, i, color, c, c == 255 && dst.ch == 4 && cov.fused_at(x, y));
            }
        }
    });
}

/// Runs `band(dst, y0, y1)` over the target rows `y0..y1` (`width` pixels of each drawn), split into one band of rows
/// a thread when there are enough pixels to pay for the threads. Each band gets a `Dst` over its own rows only, with
/// the same coordinates, so bands never touch each other's pixels.
fn par_rows(dst: &mut Dst, y0: i32, y1: i32, width: i32, band: impl Fn(&mut Dst, i32, i32) + Sync) {
    let rows = (y1 - y0).max(0) as usize;
    #[cfg(test)]
    if tests::SERIAL.with(|s| s.get()) {
        return band(dst, y0, y1);
    }
    let threads = crate::imaging::cpu_threads().min(rows);
    // Below about 64k pixels the threads cost more than they save.
    if threads <= 1 || rows * width.max(0) as usize <= 65_536 {
        return band(dst, y0, y1);
    }
    let per = rows.div_ceil(threads) as i32;
    let (w, h, stride, ox, ch) = (dst.w, dst.h, dst.stride, dst.ox, dst.ch);
    let row_bytes = stride as usize * ch;
    let mut rest = &mut dst.data[(y0 + dst.oy) as usize * row_bytes..];
    std::thread::scope(|scope| {
        let mut y = y0;
        while y < y1 {
            let end = (y + per).min(y1);
            let len = ((end - y) as usize * row_bytes).min(rest.len());
            let (rows, tail) = std::mem::take(&mut rest).split_at_mut(len);
            rest = tail;
            let band = &band;
            // `oy` puts row `y` at the start of the band's slice.
            scope.spawn(move || band(&mut Dst { w, h, stride, ox, oy: -y, ch, data: rows }, y, end));
            y = end;
        }
    });
}

// --- Coordinates and texel fetches -------------------------------------------------------------------------------

/// A device point through the pipeline's matrix stage (`matrix_translate`, `matrix_scale_translate`, `matrix_2x3`
/// or `matrix_perspective`). SkiaSharp's x64 build runs the pipeline without fused multiply-adds, so neither do these.
#[inline]
fn map(m: &Matrix, x: f32, y: f32) -> (f32, f32) {
    let v = &m.values;
    if v[6] != 0.0 || v[7] != 0.0 || v[8] != 1.0 {
        let xx = x * v[0] + (y * v[1] + v[2]);
        let yy = x * v[3] + (y * v[4] + v[5]);
        let z = x * v[6] + (y * v[7] + v[8]);
        let r = 1.0 / z;
        return (xx * r, yy * r);
    }
    if v[1] != 0.0 || v[3] != 0.0 {
        return (x * v[0] + (y * v[1] + v[2]), x * v[3] + (y * v[4] + v[5]));
    }
    if v[0] != 1.0 || v[4] != 1.0 {
        return (x * v[0] + v[2], y * v[4] + v[5]);
    }
    (x + v[2], y + v[5])
}

/// `ix_and_ptr`: a coordinate clamped into the image and truncated; nearest neighbour also rounds whole values down,
/// so a pixel center on a texel edge picks the texel above or to the left.
#[inline]
fn clamp_index(v: f32, n: i32, round_down: bool) -> i32 {
    let hi = f32::from_bits((n as f32).to_bits() - 1);
    let mut x = if v.is_nan() { hi } else { v.max(f32::MIN_POSITIVE).min(hi) };
    if round_down {
        x = f32::from_bits(x.to_bits() - 1);
    }
    x as i32
}

#[inline]
fn from_byte(b: u8) -> f32 {
    b as f32 * (1.0 / 255.0)
}

#[inline]
fn fract(v: f32) -> f32 {
    v - v.floor()
}

#[inline]
fn gather(src: Src, x: f32, y: f32) -> [f32; 4] {
    src.texel(clamp_index(x, src.w, false), clamp_index(y, src.h, false)).map(from_byte)
}

fn lowp_nearest(src: Src, inv: &Matrix, x: i32, y: i32) -> [u8; 4] {
    let (sx, sy) = map(inv, x as f32 + 0.5, y as f32 + 0.5);
    src.texel(clamp_index(sx, src.w, true), clamp_index(sy, src.h, true))
}

/// The 8-bit pipeline's `bilerp_clamp_8888` at a target pixel: its centre through the matrix stage, quantized to 16.16
/// fixed point less half a texel; the four texels around it clamped into the image; each pair lerped across, then down,
/// with Q15 weights (`scaled_mult`, which is `mulhrs` on x86) and the sums `lerpX` and `lerpY` round.
fn lowp_bilerp(src: Src, inv: &Matrix, x: i32, y: i32) -> [u8; 4] {
    let (sx, sy) = map(inv, x as f32 + 0.5, y as f32 + 0.5);
    // `cast<I32>` truncates, giving `i32::MIN` (x86's integer indefinite) out of range.
    let fixed = |v: f32| {
        let v = (65536.0 * v + 0.5).floor();
        (if (-2_147_483_648.0..2_147_483_648.0).contains(&v) { v as i32 } else { i32::MIN }).wrapping_sub(32768)
    };
    let (qx, qy) = (fixed(sx), fixed(sy));
    let (ix, iy) = (qx >> 16, qy >> 16);
    let (tx, ty) = ((qx ^ 0x8000) as i16, (qy ^ 0x8000) as i16);
    let scaled_mult = |a: i16, b: i16| ((a as i32 * b as i32 + (1 << 14)) >> 15) as i16;
    let lerp_x = |l: u16, r: u16| {
        let width = (r.wrapping_sub(l) as i16).wrapping_shl(7);
        let middle = r.wrapping_add(l).wrapping_shl(7);
        (scaled_mult(tx, width) as u16).wrapping_add(middle).wrapping_add(1) >> 1
    };
    let lerp_y = |top: u16, bottom: u16| {
        let width = (bottom as i16).wrapping_sub(top as i16);
        let middle = bottom.wrapping_add(top);
        (scaled_mult(ty, width) as u16).wrapping_add(middle).wrapping_add(0x80) >> 8
    };
    let texel = |x: i32, y: i32| src.texel(x.clamp(0, src.w - 1), y.clamp(0, src.h - 1)).map(u16::from);
    let (tl, tr) = (texel(ix, iy), texel(ix.wrapping_add(1), iy));
    let (bl, br) = (texel(ix, iy.wrapping_add(1)), texel(ix.wrapping_add(1), iy.wrapping_add(1)));
    std::array::from_fn(|k| lerp_y(lerp_x(tl[k], tr[k]), lerp_x(bl[k], br[k])) as u8)
}

/// Draws a premultiplied 32-bit image (`image`, `image_width` x `image_height`) through `matrix` onto a premultiplied
/// 32-bit target with Source Over, as `SkDraw::drawBitmap` draws it with `SkFilterMode::kLinear`, no mipmaps and a
/// paint of `alpha`, under a perspective matrix (which takes neither the sprite blitter nor the legacy sampler): the
/// image rectangle filled as a path, antialiased with `anti_alias`, through the 8-bit pipeline's `bilerp_clamp_8888`,
/// then `scale_1_float` by the paint's alpha. The glyph painter draws colour glyphs this way under perspective (#1236).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_image_bilerp_8888(target: &mut [u8], width: u32, height: u32, image: &[u8], image_width: u32, image_height: u32, matrix: &Matrix, alpha: u8, anti_alias: bool) {
    let src = Src { w: image_width as i32, h: image_height as i32, ch: 4, data: image };
    if src.w <= 0 || src.h <= 0 || alpha == 0 || image.len() < (image_width * image_height * 4) as usize {
        return;
    }
    let c = (alpha as f32 * (1.0 / 255.0) * 255.0 + 0.5) as u32;
    for_each_tile(target, width as i32, height as i32, 4, matrix, src.w, src.h, |dst, m| {
        if !m.values.iter().all(|v| v.is_finite()) {
            return;
        }
        let Some(inv) = m.try_invert() else { return };
        let Some(cov) = coverage(m, src.w, src.h, dst.w, dst.h, anti_alias) else { return };
        for_each(dst, &cov, |x, y| {
            let s = lowp_bilerp(src, &inv, x, y);
            if c < 255 { s.map(|v| skia::div255(v as u32 * c) as u8) } else { s }
        }, store_lowp);
    });
}

/// The float pipeline's bilinear stages: four texels at half a pixel each way, weighted by area.
fn bilinear(src: Src, cx: f32, cy: f32) -> [f32; 4] {
    let (fx, fy) = (fract(cx + 0.5), fract(cy + 0.5));
    let mut out = [0f32; 4];
    for (py, wy) in [(-0.5, 1.0 - fy), (0.5, fy)] {
        for (px, wx) in [(-0.5, 1.0 - fx), (0.5, fx)] {
            let c = gather(src, cx + px, cy + py);
            let scale = wx * wy;
            for k in 0..4 {
                out[k] += scale * c[k];
            }
        }
    }
    out
}

/// The rows of `SkImageShader::CubicResamplerMatrix(B, C)`: row `i` holds the polynomial of the weight of the texel
/// at `i - 1.5` pixels.
fn cubic_rows(b: f32, c: f32) -> [[f32; 4]; 4] {
    let s = 1.0f32 / 6.0;
    [
        [s * b, -(3.0 / 6.0) * b - c, (3.0 / 6.0) * b + 2.0 * c, -(s * b) - c],
        [1.0 - (2.0 / 6.0) * b, 0.0, -3.0 + (12.0 / 6.0) * b + c, 2.0 - (9.0 / 6.0) * b - c],
        [s * b, (3.0 / 6.0) * b + c, 3.0 - (15.0 / 6.0) * b - 2.0 * c, -2.0 + (9.0 / 6.0) * b + c],
        [0.0, 0.0, -c, s * b + c],
    ]
}

/// `bicubic_clamp_8888` (or the general bicubic stages for masks), then `clamp_gamut` / `clamp_01`.
fn cubic(src: Src, cx: f32, cy: f32, rows: &[[f32; 4]; 4], fast: bool) -> [f32; 4] {
    let (fx, fy) = (fract(cx + 0.5), fract(cy + 0.5));
    let weights = |t: f32| rows.map(|r| t * (t * (t * r[3] + r[2]) + r[1]) + r[0]);
    let (wx, wy) = (weights(fx), weights(fy));
    let mut out = [0f32; 4];
    let mut sample_y = cy - 1.5;
    for (yy, wyy) in wy.iter().enumerate() {
        let mut sample_x = cx - 1.5;
        for (xx, wxx) in wx.iter().enumerate() {
            let (px, py) = if fast { (sample_x, sample_y) } else { (cx + (xx as f32 - 1.5), cy + (yy as f32 - 1.5)) };
            let c = gather(src, px, py);
            let scale = wxx * wyy;
            for k in 0..4 {
                out[k] += scale * c[k];
            }
            sample_x += 1.0;
        }
        sample_y += 1.0;
    }
    let a = out[3].clamp(0.0, 1.0);
    let limit = if src.ch == 4 { a } else { 1.0 };
    [out[0].max(0.0).min(limit), out[1].max(0.0).min(limit), out[2].max(0.0).min(limit), a]
}

// --- Mipmaps -------------------------------------------------------------------------------------------------------

/// The levels `SkMipmap::Build` makes: each half the size (at least 1), from 2 or 3 taps per axis (3, weighted
/// 1-2-1, where the axis is odd), summed in integers and shifted down.
fn build_mips(src: Src) -> Vec<Level> {
    let (mut w, mut h) = (src.w, src.h);
    if w <= 1 && h <= 1 {
        return Vec::new();
    }
    let count = 31 - (w.max(h) as u32).leading_zeros();
    let mut levels: Vec<Level> = Vec::with_capacity(count as usize);
    let ch = src.ch;
    for _ in 0..count {
        let prev = levels.last().map_or(src.data, |l| l.data.as_slice());
        let taps = |n: i32| if n == 1 { 1 } else if n & 1 == 1 { 3 } else { 2 };
        let (tx, ty) = (taps(w), taps(h));
        let weight = |i: usize, taps: usize| if taps == 3 && i == 1 { 2u16 } else { 1 };
        let total = |taps: usize| if taps == 3 { 4u32 } else { taps as u32 };
        let shift = (total(tx) * total(ty)).trailing_zeros();
        let (nw, nh) = ((w >> 1).max(1), (h >> 1).max(1));
        let mut data = vec![0u8; (nw * nh) as usize * ch];
        // Each pixel of a level is made on its own from the level above, so its rows run on the CPU's threads.
        let row = nw as usize * ch;
        let work = data.len() * tx * ty;
        crate::imaging::par_chunks_mut_with_work(&mut data, row * 16, work, |start, chunk| {
            let first = (start / row) as i32;
            for (r, line) in chunk.chunks_exact_mut(row).enumerate() {
                let y = first + r as i32;
                for x in 0..nw {
                    for k in 0..ch {
                        let mut sum = 0u16;
                        for j in 0..ty {
                            for i in 0..tx {
                                let (sx, sy) = ((2 * x) as usize + i, (2 * y) as usize + j);
                                sum += weight(i, tx) * weight(j, ty) * prev[(sy * w as usize + sx) * ch + k] as u16;
                            }
                        }
                        line[x as usize * ch + k] = (sum >> shift) as u8;
                    }
                }
            }
        });
        levels.push(Level { w: nw, h: nh, data });
        (w, h) = (nw, nh);
    }
    levels
}

/// `SkMipmapAccessor` for linear mipmaps: the level above the wanted size, and the one below with its weight.
struct MipChoice<'a> {
    mips: std::borrow::Cow<'a, [Level]>,
    upper: Option<usize>,
    lower: Option<(usize, f32)>,
    upper_inv: Matrix,
    lower_scale: (f32, f32),
}

impl<'a> MipChoice<'a> {
    /// The levels to sample for `inv`, from `prebuilt` (built from `src`) when given, else built here.
    fn new(src: Src, inv: &Matrix, prebuilt: Option<&'a [Level]>) -> Self {
        let none = MipChoice { mips: std::borrow::Cow::Borrowed(&[]), upper: None, lower: None, upper_inv: *inv, lower_scale: (1.0, 1.0) };
        let level = Self::level(inv);
        if level <= 0.0 {
            return none;
        }
        let num = level.floor() as usize;
        let weight = level - num as f32;
        let mips = match prebuilt {
            Some(levels) => std::borrow::Cow::Borrowed(levels),
            None => std::borrow::Cow::Owned(build_mips(src)),
        };
        let upper = if num > 0 {
            if num > mips.len() {
                return none;
            }
            Some(num - 1)
        } else {
            None
        };
        let lower = (weight > 0.0 && num < mips.len()).then_some((num, weight));
        let (uw, uh) = upper.map_or((src.w, src.h), |i| (mips[i].w, mips[i].h));
        let upper_inv = Matrix::concat(&Matrix::scale(uw as f32 / src.w as f32, uh as f32 / src.h as f32), inv);
        let lower_scale = lower.map_or((1.0, 1.0), |(i, _)| (mips[i].w as f32 / uw as f32, mips[i].h as f32 / uh as f32));
        MipChoice { mips, upper, lower, upper_inv, lower_scale }
    }

    /// `SkMipmap::ComputeLevel` from the inverse's scale: the -0.5 bias sharpens as the GPU does.
    fn level(inv: &Matrix) -> f32 {
        let v = &inv.values;
        if v[6] != 0.0 || v[7] != 0.0 || v[8] != 1.0 {
            return 0.0;
        }
        let (sx, sy) = ((v[0] * v[0] + v[3] * v[3]).sqrt(), (v[1] * v[1] + v[4] * v[4]).sqrt());
        if !sx.is_finite() || !sy.is_finite() || sx.abs() <= 1.0 / 4096.0 || sy.abs() <= 1.0 / 4096.0 {
            return 0.0;
        }
        let scale = (1.0 / sx).min(1.0 / sy);
        if scale >= 1.0 || scale <= 0.0 || !scale.is_finite() {
            return 0.0;
        }
        (-scale.log2() - 0.5).max(0.0)
    }

    fn sample(&self, base: Src, x: i32, y: i32) -> [f32; 4] {
        let (ux, uy) = map(&self.upper_inv, x as f32 + 0.5, y as f32 + 0.5);
        let upper = self.upper.map_or(base, |i| self.mips[i].src(base.ch));
        let top = bilinear(upper, ux, uy);
        let Some((i, weight)) = self.lower else { return top };
        let low = bilinear(self.mips[i].src(base.ch), ux * self.lower_scale.0, uy * self.lower_scale.1);
        [0, 1, 2, 3].map(|k| (low[k] - top[k]) * weight + top[k])
    }
}

// --- The legacy sampler and the stores ------------------------------------------------------------------------------

/// `SkMipmapAccessor` with `SkMipmapMode::kNearest`: the level the inverse's scale rounds to (the base image below
/// half a level), and the inverse taken on to that level (`Scale(level / base)` before `inv`). The levels come from
/// `prebuilt` when given, else they are built into `built`.
fn nearest_level<'a>(src: Src<'a>, inv: &Matrix, prebuilt: Option<&'a [Level]>, built: &'a mut Vec<Level>) -> (Src<'a>, Matrix) {
    let level = MipChoice::level(inv);
    // `sk_float_round2int`.
    let num = if level <= 0.0 { 0 } else { (level + 0.5).floor() as usize };
    if num == 0 {
        return (src, *inv);
    }
    let mips: &'a [Level] = match prebuilt {
        Some(levels) => levels,
        None => {
            *built = build_mips(src);
            built
        }
    };
    let Some(chosen) = mips.get(num - 1) else { return (src, *inv) };
    let scale = Matrix::scale(chosen.w as f32 / src.w as f32, chosen.h as f32 / src.h as f32);
    (chosen.src(src.ch), Matrix::concat(&scale, inv))
}

/// How many pixels `shadeSpan` maps and samples at once when filtering through scale and translate
/// (`maxCountForBufferSize` of its 128-word buffer: `(512 - 4) >> 1 >> 1`).
const LEGACY_FILTER_CHUNK: usize = 127;

/// `SkBitmapProcState` filtering (`filter_scale` with clamped tiles, then `S32_alpha_D32_filter_DX`): the first
/// pixel center of each span, and of each 127-pixel chunk of it, mapped in floats and moved back half a pixel, stepped
/// in 32.32 fixed point; the two texels on each
/// axis and a 4-bit weight between them from the 16.16 position, `(a * (16 - w) + b * w)` across then down, divided by
/// 256 once. Blended with `SkBlitRow`'s Source Over. Positions that land on whole pixels (to 1/256) or a source wider
/// or taller than 14 bits sample the nearest texel instead.
fn legacy_bilerp(dst: &mut Dst, src: Src, inv: &Matrix, cov: &Coverage) {
    let m = just_trans_general(inv);
    let v = m.values;
    // `just_trans_integral` and `valid_for_filtering`.
    let near_whole = |t: f32| (t - (t + 0.5).floor()).abs() <= 1.0 / 256.0;
    let integral = v[0] == 1.0 && v[4] == 1.0 && near_whole(v[2]) && near_whole(v[5]);
    if integral || (src.w | src.h) & !0x3FFF != 0 {
        return legacy_nearest(dst, src, &m, cov);
    }
    let fractional = |x: f32| (x as f64 * 4294967296.0) as i64;
    // Half of `fFilterOne` (one pixel, 16.16), as 32.32.
    const BIAS: i64 = 1 << 31;
    let dx = fractional(v[0]);
    let (maxx, maxy) = (src.w - 1, src.h - 1);
    // `pack`: the low and high texels, clamped, and the 4-bit weight of the high one.
    let pack = |fixed: i32, max: i32| ((fixed >> 16).clamp(0, max), ((fixed.wrapping_add(1 << 16)) >> 16).clamp(0, max), ((fixed >> 12) & 0xF) as u32);
    par_rows(dst, cov.y0, cov.y0 + cov.h, cov.w, |dst, y0, y1| for y in y0..y1 {
        let mut fx = 0i64;
        let mut rows = (0, 0, 0);
        // Pixels left in the chunk `shadeSpan` maps at once; 0 outside a span.
        let mut left = 0;
        for x in cov.x0..cov.x0 + cov.w {
            let c = cov.get(x, y);
            if c == 0 {
                left = 0;
                continue;
            }
            if left == 0 {
                left = LEGACY_FILTER_CHUNK;
                let (px, py) = ((x as f32 + 0.5) * v[0] + v[2], (y as f32 + 0.5) * v[4] + v[5]);
                fx = fractional(px).wrapping_sub(BIAS);
                rows = pack((fractional(py).wrapping_sub(BIAS) >> 16) as i32, maxy);
            }
            left -= 1;
            let (x0, x1, wx) = pack((fx >> 16) as i32, maxx);
            fx = fx.wrapping_add(dx);
            let (r0, r1, wy) = rows;
            let (tl, tr, bl, br) = (src.texel(x0, r0), src.texel(x1, r0), src.texel(x0, r1), src.texel(x1, r1));
            let s: [u8; 4] = std::array::from_fn(|k| {
                let top = tl[k] as u32 * (16 - wx) + tr[k] as u32 * wx;
                let bottom = bl[k] as u32 * (16 - wx) + br[k] as u32 * wx;
                ((top * (16 - wy) + bottom * wy) >> 8) as u8
            });
            let i = dst.index(x, y);
            let d = [dst.data[i], dst.data[i + 1], dst.data[i + 2], dst.data[i + 3]];
            dst.data[i..i + 4].copy_from_slice(&skia::sprite_src_over(s, d, skia::SkBlend::SrcOver, c));
        }
    });
}

/// `just_trans_general`: an inverse whose scale is this close to 1 is treated as a move.
fn just_trans_general(inv: &Matrix) -> Matrix {
    let mut m = *inv;
    if m.values[0] != 1.0 || m.values[4] != 1.0 {
        if let Some(f) = m.try_invert() {
            let tol = 1.0 / 32768.0;
            if (f.values[0] - 1.0).abs() <= tol && (f.values[4] - 1.0).abs() <= tol {
                m = Matrix::translation(-f.values[2], -f.values[5]);
            }
        }
    }
    m
}

/// `legacy_shader_can_handle`: the inverse keeps device coordinates inside the fixed-point range.
fn legacy_handles(inv: &Matrix, w: i32, h: i32) -> bool {
    if w > 32767 || h > 32767 {
        return false;
    }
    let r = inv.map_rect(Rect::new(0.0, 0.0, 32767.0, 32767.0));
    let max = i32::MAX as f32 * 0.25;
    r.left >= -max && r.top >= -max && r.right <= max && r.bottom <= max
}

/// `SkBitmapProcState` with `Clamp_S32_opaque_D32_nofilter_DX_shaderproc`: each span's first pixel center mapped in
/// floats and moved up by 1/65536, then stepped in 32.32 fixed point; blended with `SkBlitRow`'s Source Over.
fn legacy_nearest(dst: &mut Dst, src: Src, inv: &Matrix, cov: &Coverage) {
    let m = just_trans_general(inv);
    let v = m.values;
    let fractional = |x: f32| (x as f64 * 4294967296.0) as i64;
    const BIAS: i64 = 1 << 16;
    let dx = fractional(v[0]);
    let (maxx, maxy) = (src.w as i64 - 1, src.h as i64 - 1);
    par_rows(dst, cov.y0, cov.y0 + cov.h, cov.w, |dst, y0, y1| for y in y0..y1 {
        let mut fx = 0i64;
        let mut row = 0i32;
        let mut in_span = false;
        for x in cov.x0..cov.x0 + cov.w {
            let c = cov.get(x, y);
            if c == 0 {
                in_span = false;
                continue;
            }
            if !in_span {
                in_span = true;
                let (px, py) = ((x as f32 + 0.5) * v[0] + v[2], (y as f32 + 0.5) * v[4] + v[5]);
                fx = fractional(px).wrapping_sub(BIAS);
                row = ((fractional(py).wrapping_sub(BIAS)) >> 32).clamp(0, maxy) as i32;
            }
            let s = src.texel((fx >> 32).clamp(0, maxx) as i32, row);
            fx = fx.wrapping_add(dx);
            let i = dst.index(x, y);
            let d = [dst.data[i], dst.data[i + 1], dst.data[i + 2], dst.data[i + 3]];
            dst.data[i..i + 4].copy_from_slice(&skia::sprite_src_over(s, d, skia::SkBlend::SrcOver, c));
        }
    });
}

/// The 8-bit pipeline: coverage as `scale_1_float`, then Source Over with the exact division by 255; a fully covered
/// run on a 32-bit target goes through the fused `srcover_rgba_8888` stage, which divides with `(v + 255) >> 8`.
fn store_lowp(dst: &mut Dst, i: usize, s: [u8; 4], cov: u8, fused: bool) {
    if fused {
        let inv = 255 - s[3] as u32;
        for (d, &sv) in dst.data[i..i + 4].iter_mut().zip(&s) {
            *d = (sv as u32 + skia::div255(*d as u32 * inv)).min(255) as u8;
        }
        return;
    }
    let mut s = s.map(|v| v as u32);
    if cov < 255 {
        let c = (cov as f32 * (1.0 / 255.0) * 255.0 + 0.5) as u32;
        s = s.map(|v| skia::div255(v * c));
    }
    let inv = 255 - s[3];
    let over = |s: u32, d: u8| (s + skia::div255_accurate(d as u32 * inv)).min(255) as u8;
    if dst.ch == 4 {
        for (d, &sv) in dst.data[i..i + 4].iter_mut().zip(&s) {
            *d = over(sv, *d);
        }
    } else {
        dst.data[i] = over(s[3], dst.data[i]);
    }
}

/// The float pipeline: coverage as `scale_1_float`, Source Over as `d * (1 - sa) + s`, stored rounded; a fully
/// covered run on a 32-bit target goes through the fused `srcover_rgba_8888`, which works in 0..255.
fn store_highp(dst: &mut Dst, i: usize, s: [f32; 4], cov: u8, fused: bool) {
    if fused {
        let inv = 1.0 - s[3];
        for (d, &sv) in dst.data[i..i + 4].iter_mut().zip(&s) {
            *d = ((*d as f32 * inv + sv * 255.0).clamp(0.0, 255.0)).round_ties_even() as u8;
        }
        return;
    }
    let mut s = s;
    if cov < 255 {
        let c = cov as f32 * (1.0 / 255.0);
        s = s.map(|v| v * c);
    }
    let inv = 1.0 - s[3];
    let unorm = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
    if dst.ch == 4 {
        for (d, &sv) in dst.data[i..i + 4].iter_mut().zip(&s) {
            *d = unorm(from_byte(*d) * inv + sv);
        }
    } else {
        dst.data[i] = unorm(from_byte(dst.data[i]) * inv + s[3]);
    }
}

// --- Coverage -------------------------------------------------------------------------------------------------------

/// How much of each target pixel the drawn image rectangle covers, 255 being all of it.
struct Coverage {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    data: Vec<u8>,
    /// Whether fully covered pixels are blitted as runs (`blitRect`, the fused store) rather than through a mask.
    fused: bool,
    /// Pixels blitted through a mask even so (`blitV`, which the pipeline blitter turns into `blitMask`); empty when
    /// there are none.
    masked: Vec<bool>,
}

impl Coverage {
    fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Option<Self> {
        (x1 > x0 && y1 > y0).then(|| Coverage { x0, y0, w: x1 - x0, h: y1 - y0, data: vec![0; ((x1 - x0) * (y1 - y0)) as usize], fused: true, masked: Vec::new() })
    }

    #[inline]
    fn get(&self, x: i32, y: i32) -> u8 {
        self.data[((y - self.y0) * self.w + (x - self.x0)) as usize]
    }

    /// Sets a pixel blitted through a mask (`blitV`).
    fn set_masked(&mut self, x: i32, y: i32, v: u8) {
        if x >= self.x0 && x < self.x0 + self.w && y >= self.y0 && y < self.y0 + self.h {
            if self.masked.is_empty() {
                self.masked = vec![false; self.data.len()];
            }
            self.masked[((y - self.y0) * self.w + (x - self.x0)) as usize] = true;
        }
        self.set(x, y, v);
    }

    /// Whether a fully covered pixel goes through the fused store.
    #[inline]
    fn fused_at(&self, x: i32, y: i32) -> bool {
        self.fused && (self.masked.is_empty() || !self.masked[((y - self.y0) * self.w + (x - self.x0)) as usize])
    }

    fn set(&mut self, x: i32, y: i32, v: u8) {
        if x >= self.x0 && x < self.x0 + self.w && y >= self.y0 && y < self.y0 + self.h {
            self.data[((y - self.y0) * self.w + (x - self.x0)) as usize] = v;
        }
    }
}


fn coverage(m: &Matrix, sw: i32, sh: i32, tw: i32, th: i32, aa: bool) -> Option<Coverage> {
    let v = &m.values;
    let persp = v[6] != 0.0 || v[7] != 0.0 || v[8] != 1.0;
    let stays_rect = !persp
        && ((v[1] == 0.0 && v[3] == 0.0 && v[0] != 0.0 && v[4] != 0.0) || (v[0] == 0.0 && v[4] == 0.0 && v[1] != 0.0 && v[3] != 0.0));
    if stays_rect {
        let pt = |x: f32, y: f32| (v[0] * x + v[1] * y + v[2], v[3] * x + v[4] * y + v[5]);
        let (a, b) = (pt(0.0, 0.0), pt(sw as f32, sh as f32));
        let r = Rect::new(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
        return if aa { anti_fill_rect(r, tw, th) } else { fill_rect(r, tw, th) };
    }
    let (poly, bounds) = device_polygon(m, sw, sh);
    if poly.len() < 3 {
        return None;
    }
    if !aa {
        return edge_fill(&aliased_polygon(poly, bounds, tw, th), tw, th);
    }
    // `draw_rect_as_path`: the image rectangle through the matrix as a path, filled by `SkScan::AntiFillPath` on the
    // target (its analytic rasterizer or its supersampling one, as `ShouldUseAAA` picks), clipped to the target.
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(poly[0].0 as f32, poly[0].1 as f32);
    for p in &poly[1..] {
        pb.line_to(p.0 as f32, p.1 as f32);
    }
    // Through perspective `SkPath::transform` rebuilds the path with `SkPath::Iter`, which closes the contour with
    // an explicit line: one point more, which `ShouldUseAAA` counts.
    if m.has_perspective() && poly[poly.len() - 1] != poly[0] {
        pb.line_to(poly[0].0 as f32, poly[0].1 as f32);
    }
    pb.close();
    let path = pb.finish()?;
    let c = sharex_render::scan::fill_path_coverage(&path, tiny_skia::FillRule::Winding, true, tw as u32, th as u32)?;
    Some(Coverage { x0: c.left, y0: c.top, w: c.width, h: c.height, data: c.alpha, fused: true, masked: c.masked })
}

/// `SkScan::FillRect`: the rectangle's edges rounded half up.
fn fill_rect(r: Rect, tw: i32, th: i32) -> Option<Coverage> {
    let round = |x: f32| (x + 0.5).floor() as i32;
    let mut cov = Coverage::new(round(r.left).max(0), round(r.top).max(0), round(r.right).min(tw), round(r.bottom).min(th))?;
    cov.data.fill(255);
    Some(cov)
}

/// `SkScan::AntiFillRect` (`antifilldot8`): the rectangle clipped to the target, its edges in 24.8 fixed point, and
/// the partial edge pixels scaled with `SkAlphaMul`.
fn anti_fill_rect(r: Rect, tw: i32, th: i32) -> Option<Coverage> {
    let r = Rect::new(r.left.max(0.0), r.top.max(0.0), r.right.min(tw as f32), r.bottom.min(th as f32));
    if !(r.left < r.right && r.top < r.bottom) {
        return None;
    }
    let dot8 = |x: f32| (((x * 65536.0) as i32) + 0x80) >> 8;
    let (l, t, rr, b) = (dot8(r.left), dot8(r.top), dot8(r.right), dot8(r.bottom));
    if l >= rr || t >= b {
        return None;
    }
    let mut cov = Coverage::new(l >> 8, t >> 8, ((rr + 255) >> 8).min(tw), ((b + 255) >> 8).min(th))?;
    let alpha_mul = |a: i32, scale: i32| ((a * scale) >> 8) as u8;
    let row = |cov: &mut Coverage, y: i32, alpha: i32| {
        if (l >> 8) == ((rr - 1) >> 8) {
            cov.set_masked(l >> 8, y, alpha_mul(alpha, rr - l));
            return;
        }
        let mut left = l >> 8;
        if l & 0xFF != 0 {
            cov.set_masked(left, y, alpha_mul(alpha, 256 - (l & 0xFF)));
            left += 1;
        }
        let rite = rr >> 8;
        for x in left..rite {
            cov.set(x, y, alpha.min(255) as u8);
        }
        if rr & 0xFF != 0 {
            cov.set_masked(rite, y, alpha_mul(alpha, rr & 0xFF));
        }
    };
    let mut top = t >> 8;
    if top == ((b - 1) >> 8) {
        row(&mut cov, top, b - t - 1);
        return Some(cov);
    }
    if t & 0xFF != 0 {
        row(&mut cov, top, 256 - (t & 0xFF));
        top += 1;
    }
    let bot = b >> 8;
    for y in top..bot {
        let mut left = l >> 8;
        if left == ((rr - 1) >> 8) {
            cov.set_masked(left, y, (rr - l - 1) as u8);
            continue;
        }
        if l & 0xFF != 0 {
            cov.set_masked(left, y, (256 - (l & 0xFF)) as u8);
            left += 1;
        }
        let rite = rr >> 8;
        for x in left..rite {
            cov.set(x, y, 255);
        }
        if rr & 0xFF != 0 {
            cov.set_masked(rite, y, (rr & 0xFF) as u8);
        }
    }
    if b & 0xFF != 0 {
        row(&mut cov, bot, b & 0xFF);
    }
    Some(cov)
}

/// The image rectangle mapped to the target, clipped in front of the perspective horizon (in floats, as
/// `SkPathPriv::PerspectiveClip`), and its bounds.
fn device_polygon(m: &Matrix, sw: i32, sh: i32) -> (Vec<(f64, f64)>, [f64; 4]) {
    let (w, h) = (sw as f32, sh as f32);
    let corners = [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)];
    let mv = &m.values;
    let poly: Vec<(f64, f64)> = if m.has_perspective() {
        m.perspective_clip(&corners)
            .into_iter()
            .map(|p| {
                let q = m.map_point(p);
                (q.x as f64, q.y as f64)
            })
            .collect()
    } else {
        corners.iter().map(|p| ((mv[0] * p.x + mv[1] * p.y + mv[2]) as f64, (mv[3] * p.x + mv[4] * p.y + mv[5]) as f64)).collect()
    };
    let bounds = poly.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, p| {
        [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)]
    });
    (poly, bounds)
}

/// A polygon clipped to the target, as `SkEdgeClipper` clips a path that crosses it.
fn clip_to_target(poly: &[(f64, f64)], tw: i32, th: i32) -> Vec<(f64, f64)> {
    let mut out = poly.to_vec();
    for (axis, value, keep_above) in [(0, 0.0, true), (0, tw as f64, false), (1, 0.0, true), (1, th as f64, false)] {
        out = clip_axis(&out, axis, value, keep_above);
    }
    out
}

/// An aliased fill (`SkScan::FillPath`) clips the path's edges only when its bounds, rounded out by
/// `conservative_round_to_int`, leave the target; otherwise the walker just skips the rows outside it.
fn aliased_polygon(poly: Vec<(f64, f64)>, bounds: [f64; 4], tw: i32, th: i32) -> Vec<(f64, f64)> {
    const BIAS: f64 = 0.5 + 1.5 / 64.0;
    let (l, t) = (((bounds[0] as f32) as f64 - BIAS).ceil(), ((bounds[1] as f32) as f64 - BIAS).ceil());
    let (r, b) = (((bounds[2] as f32) as f64 + BIAS).floor(), ((bounds[3] as f32) as f64 + BIAS).floor());
    let contained = l >= 0.0 && t >= 0.0 && r <= tw as f64 && b <= th as f64;
    if contained { poly } else { clip_to_target(&poly, tw, th) }
}

/// One step of Sutherland-Hodgman: the part of a polygon on one side of an axis-aligned line.
fn clip_axis(poly: &[(f64, f64)], axis: usize, value: f64, keep_above: bool) -> Vec<(f64, f64)> {
    let coord = |p: (f64, f64)| if axis == 0 { p.0 } else { p.1 };
    let inside = |p: (f64, f64)| if keep_above { coord(p) >= value } else { coord(p) <= value };
    let mut out = Vec::with_capacity(poly.len() + 2);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if inside(a) {
            out.push(a);
        }
        if inside(a) != inside(b) {
            let t = (value - coord(a)) / (coord(b) - coord(a));
            let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            out.push(if axis == 0 { (value, p.1) } else { (p.0, value) });
        }
    }
    out
}

/// Aliased coverage by Skia's edge walker (`SkEdge::setLine`, `walk_convex_edges`): vertices truncated to 26.6 fixed
/// point, scanlines whose center is inside an edge's rounded span, x stepped in 16.16 and rounded half up.
fn edge_fill(poly: &[(f64, f64)], width: i32, height: i32) -> Option<Coverage> {
    struct Edge {
        x: i32,
        dx: i32,
        first: i32,
        last: i32,
    }
    let mut cov = Coverage::new(0, 0, width, height)?;
    let mut edges = Vec::new();
    for i in 0..poly.len() {
        let (p0, p1) = (poly[i], poly[(i + 1) % poly.len()]);
        let fdot6 = |v: f64| (v as f32 * 64.0) as i32;
        let (mut x0, mut y0, mut x1, mut y1) = (fdot6(p0.0), fdot6(p0.1), fdot6(p1.0), fdot6(p1.1));
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        let (top, bot) = ((y0 + 32) >> 6, (y1 + 32) >> 6);
        if top == bot {
            continue;
        }
        let slope = (((x1 - x0) as i64) << 16) / (y1 - y0) as i64;
        let dy = (top << 6) + 32 - y0;
        let x = (x0 + ((slope * dy as i64) >> 16) as i32) << 10;
        edges.push(Edge { x, dx: slope as i32, first: top, last: bot - 1 });
    }
    let (Some(first), Some(last)) = (edges.iter().map(|e| e.first).min(), edges.iter().map(|e| e.last).max()) else { return Some(cov) };
    let mut xs = Vec::new();
    for y in first.max(0)..(last + 1).min(height) {
        xs.clear();
        xs.extend(edges.iter().filter(|e| e.first <= y && y <= e.last).map(|e| e.x.wrapping_add(e.dx.wrapping_mul(y - e.first))));
        xs.sort_unstable();
        for pair in xs.chunks_exact(2) {
            let (l, r) = (((pair[0] + 0x8000) >> 16).max(0), ((pair[1] + 0x8000) >> 16).min(width));
            for x in l..r {
                cov.set(x, y, 255);
            }
        }
    }
    Some(cov)
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Draws on the calling thread in one band, to compare with the threaded bands.
        pub(super) static SERIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn serial<R>(f: impl FnOnce() -> R) -> R {
        SERIAL.with(|s| s.set(true));
        let r = f();
        SERIAL.with(|s| s.set(false));
        r
    }

    #[test]
    fn lowp_bilerp_rounds_as_skia_fixed_point_does() {
        // Two texels, transparent then white: a pixel centre on a texel gives it, and one 129/256 of the way gives 129
        // through the 16-bit lerps, where the float pipeline's 128.496 rounds to 128.
        let data = [0u8, 0, 0, 0, 255, 255, 255, 255];
        let src = Src { w: 2, h: 1, ch: 4, data: &data };
        assert_eq!(lowp_bilerp(src, &Matrix::IDENTITY, 0, 0), [0; 4]);
        assert_eq!(lowp_bilerp(src, &Matrix::IDENTITY, 1, 0), [255; 4]);
        assert_eq!(lowp_bilerp(src, &Matrix::translation(0.5 + 1.0 / 256.0, 0.0), 0, 0), [129; 4]);
        assert_eq!(bilinear(src, 1.0 + 1.0 / 256.0, 0.5).map(|v| (v * 255.0).round_ties_even() as u8), [128; 4]);
        // Past the edges the texels clamp.
        assert_eq!(lowp_bilerp(src, &Matrix::translation(-10.0, 0.0), 0, 0), [0; 4]);
        assert_eq!(lowp_bilerp(src, &Matrix::translation(10.0, 3.0), 0, 0), [255; 4]);
    }

    #[test]
    fn bilerp_8888_draws_through_perspective_with_the_paint_alpha() {
        // A white 4 x 4 image through a mild perspective: the inside is white at full alpha, scaled by the paint's.
        let image = [255u8; 4 * 4 * 4];
        let m = Matrix::new([2.0, 0.0, 2.0, 0.0, 2.0, 2.0, 0.002, 0.0, 1.0]);
        let mut opaque = vec![0u8; 16 * 16 * 4];
        draw_image_bilerp_8888(&mut opaque, 16, 16, &image, 4, 4, &m, 255, true);
        let at = |d: &[u8], x: usize, y: usize| d[(y * 16 + x) * 4..][..4].to_vec();
        assert_eq!(at(&opaque, 5, 5), vec![255; 4]);
        assert_eq!(at(&opaque, 0, 0), vec![0; 4]);
        let mut half = vec![0u8; 16 * 16 * 4];
        draw_image_bilerp_8888(&mut half, 16, 16, &image, 4, 4, &m, 128, true);
        // `scale_1_float`: (255 * 128 + 255) >> 8.
        assert_eq!(at(&half, 5, 5), vec![128; 4]);
    }

    #[test]
    fn threaded_bands_draw_the_same_pixels_as_one() {
        // Big enough for several bands, with every sampling path: the legacy nearest sampler, the 8-bit and float
        // pipelines, mipmaps, antialiased and aliased edges, colour and masks, and a target taller than its draw.
        let (w, h) = (700u32, 500u32);
        let mut source = Pixmap::new(w, h).unwrap();
        for (i, px) in source.data_mut().chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let a = [255u32, 200, 128, 64, 0][((x / 3 + y / 5) % 5) as usize];
            let c = |v: u32| ((v & 255) * a / 255) as u8;
            px.copy_from_slice(&[c(x), c(y), c(x ^ y), a as u8]);
        }
        let mask_src = crate::surface::Mask::from_data(w as i32, h as i32, source.data().chunks_exact(4).map(|p| p[0]).collect());
        let matrices = [
            Matrix::scale(0.37, 0.41),
            Matrix::scale(1.9, 2.3),
            Matrix::concat(&Matrix::translation(120.5, -30.25), &Matrix::rotation_degrees(17.0)),
            Matrix::new([1.0, 0.0, 3.0, 0.0, 1.0, -2.0, 0.0, 0.0, 1.0]),
            Matrix::new([0.9, 0.2, 10.0, -0.1, 1.1, 5.0, 0.0002, 0.0001, 1.0]),
        ];
        let samplings = [Sampling::Nearest, Sampling::Linear, Sampling::LinearMipmap, Sampling::Cubic { b: 0.0, c: 0.5 }];
        for m in &matrices {
            for &sampling in &samplings {
                for aa in [false, true] {
                    let draw = || {
                        let mut target = Pixmap::new(900, 1200).unwrap();
                        target.data_mut().iter_mut().enumerate().for_each(|(i, v)| *v = (i % 7) as u8 * 9);
                        draw_image(&mut target, &source, m, sampling, aa);
                        let mut mask = crate::surface::Mask::new(900, 1200, 30);
                        draw_mask(mask.make_mut(), mask_src.as_data(), m, sampling, aa);
                        (target.data().to_vec(), mask.as_data().data().to_vec())
                    };
                    let one = serial(draw);
                    assert!(one == draw(), "{m:?} {sampling:?} aa {aa}");
                }
            }
        }
    }

    #[test]
    fn mipmap_levels_halve_down_to_one_pixel() {
        let data = vec![255u8; 5 * 3];
        let levels = build_mips(Src { w: 5, h: 3, ch: 1, data: &data });
        assert_eq!(levels.iter().map(|l| (l.w, l.h)).collect::<Vec<_>>(), vec![(2, 1), (1, 1)]);
        assert!(levels.iter().all(|l| l.data.iter().all(|&v| v == 255)));
    }

    #[test]
    fn whole_pixel_moves_are_sprites() {
        assert_eq!(sprite_offset(&Matrix::translation(3.0, -2.0), 4, 4, Sampling::CATMULL_ROM, true), Some((3, -2)));
        assert_eq!(sprite_offset(&Matrix::translation(3.4, 0.0), 4, 4, Sampling::Nearest, false), Some((3, 0)));
        assert_eq!(sprite_offset(&Matrix::translation(3.4, 0.0), 4, 4, Sampling::Nearest, true), None);
        assert_eq!(sprite_offset(&Matrix::translation(3.0, 0.0), 4, 4, Sampling::MITCHELL, false), None);
    }
}
