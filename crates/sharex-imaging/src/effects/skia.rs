//! The SkiaSharp operations the C# effects call (image filters, color filters, mask filters, `SKColor` color models
//! and `System.Random`), so each effect can be ported call for call.
//!
//! Images are straight alpha (`RgbaImage`, `Px`); tiny-skia pixmaps are premultiplied, as Skia's are. Skia keeps
//! premultiplied pixels, so a transparent pixel has no color: functions that work on straight pixels treat the color
//! of a fully transparent pixel as black, as Skia would see it.

use super::helpers::*;
pub use super::helpers::{check_size, filled_pixmap, fits, from_pixmap, par_rows_px, skia_round_trip, to_pixmap};
use image::RgbaImage;
use tiny_skia::{BlendMode, FillRule, FilterQuality, Mask, Paint, Path, PathBuilder, PathSegment, Pixmap, PixmapMut, PixmapPaint, Point, PremultipliedColorU8, Rect, Stroke, Transform};

// ---------------------------------------------------------------------------------------------------------------------
// Gaussian blur (`SKImageFilter.CreateBlur`, `SKMaskFilter.CreateBlur`)

/// `SKImageFilter.CreateBlur(sigma_x, sigma_y)` drawn onto a canvas of the source's size: pixels outside the image
/// count as transparent (Skia's default `Decal` tile mode), and the result keeps the source size.
///
/// On an unpremultiplied bitmap ([`straight_store`]) Skia's raster blur still treats the bytes as premultiplied and
/// writes its result back as they come (measured), so the straight colours are blurred as they are.
pub fn blur(src: &RgbaImage, sigma_x: f32, sigma_y: f32) -> RgbaImage {
    if straight_store() {
        let mut px = Src::new(src).px.to_vec();
        gauss(&mut px, src.width() as usize, src.height() as usize, sigma_x, sigma_y, false);
        return from_pixels(src.width(), src.height(), px);
    }
    let mut pixmap = to_pixmap(src);
    blur_pixmap(&mut pixmap, sigma_x, sigma_y);
    from_pixmap(&pixmap)
}

/// [`blur`] of a premultiplied pixmap, in place: the layer a shape drawn with `SKMaskFilter.CreateBlur(Normal, sigma)`
/// or `SKImageFilter.CreateBlur` is drawn into before it is composited.
pub fn blur_pixmap(pixmap: &mut Pixmap, sigma_x: f32, sigma_y: f32) {
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    // Blurring premultiplied values keeps every channel at or below alpha.
    blur_premultiplied(pixmap.data_mut().as_chunks_mut().0, w, h, sigma_x, sigma_y);
}

/// Draws `image` at (`x`, `y`) through `SKImageFilter.CreateBlur(sigma, sigma)` (or a shape layer through
/// `SKMaskFilter.CreateBlur(Normal, sigma)`), with `mode` and `opacity`: the blur spreads past the image's edges
/// onto the target, as Skia's does.
pub fn draw_blurred(target: &mut Pixmap, image: &Pixmap, x: i32, y: i32, sigma: f32, mode: Blend, opacity: f32) {
    let r = blur_reach(sigma) as i32 + 1;
    let Some(mut layer) = Pixmap::new(image.width() + 2 * r as u32, image.height() + 2 * r as u32) else { return };
    layer.draw_pixmap(r, r, image.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    blur_pixmap(&mut layer, sigma, sigma);
    draw_layer(target, &layer, x - r, y - r, mode, opacity);
}

/// Blurs one channel (a coverage or alpha mask) of `w` x `h`, transparent outside.
pub fn blur_alpha(mask: &mut [u8], w: usize, h: usize, sigma_x: f32, sigma_y: f32) {
    let mut px: Vec<[u8; 4]> = mask.iter().map(|&a| [a, a, a, a]).collect();
    blur_premultiplied(&mut px, w, h, sigma_x, sigma_y);
    for (m, p) in mask.iter_mut().zip(&px) {
        *m = p[3];
    }
}

/// How far a blur of `sigma` reaches past a pixel, in pixels (Skia's `3 * sigma`, rounded up).
pub fn blur_reach(sigma: f32) -> u32 {
    if !(sigma > 0.0) { 0 } else { (sigma * 3.0).ceil() as u32 }
}

/// The edge-clamped blur `AnalogEffectHelper.CreateBlurredClamp` and many filters build by hand: the source padded
/// by `padding` with its edge pixels repeated (`SKShaderTileMode.Clamp`), blurred with `sigma`, cut back to the source.
pub fn blur_clamped_padded(src: &RgbaImage, sigma: f32, padding: u32) -> RgbaImage {
    let padded = pad_clamp(src, padding);
    let blurred = blur(&padded, sigma, sigma);
    crop_rect(&blurred, padding as i32, padding as i32, src.width(), src.height())
}

/// `AnalogEffectHelper.CreateBlurredClamp(source, radius)`.
pub fn blurred_clamp(src: &RgbaImage, radius: f32) -> RgbaImage {
    if radius <= 0.01 {
        return src.clone();
    }
    let padding = 2.max((radius * 2.0).ceil() as u32);
    blur_clamped_padded(src, (radius / 3.0).max(0.001), padding)
}

/// The source with `padding` pixels added on every side, filled with the nearest edge pixel: a rectangle filled with
/// the source as a clamped bitmap shader. On an unpremultiplied bitmap ([`straight_store`]) Skia draws it through
/// the raster pipeline, which premultiplies and unpremultiplies each pixel, so a transparent pixel loses its colour.
pub fn pad_clamp(src: &RgbaImage, padding: u32) -> RgbaImage {
    let (w, h) = (src.width() as i64, src.height() as i64);
    let p = padding as i64;
    let straight = straight_store();
    RgbaImage::from_fn(src.width() + padding * 2, src.height() + padding * 2, |x, y| {
        let sx = (x as i64 - p).clamp(0, w - 1) as u32;
        let sy = (y as i64 - p).clamp(0, h - 1) as u32;
        let c = *src.get_pixel(sx, sy);
        if straight && c.0[3] == 0 { image::Rgba(TRANSPARENT) } else { c }
    })
}

/// The `w` x `h` part of `src` at (`x`, `y`), transparent where it is outside `src`.
pub fn crop_rect(src: &RgbaImage, x: i32, y: i32, w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |cx, cy| {
        let (sx, sy) = (x + cx as i32, y + cy as i32);
        let inside = sx >= 0 && sy >= 0 && (sx as u32) < src.width() && (sy as u32) < src.height();
        if inside { *src.get_pixel(sx as u32, sy as u32) } else { image::Rgba(TRANSPARENT) }
    })
}

/// Skia's raster Gaussian (`GaussPass`): three box passes per axis, sized as the SVG `feGaussianBlur` spec
/// describes, or two wider ones for a sigma above about 135 (`TentPass`); a window of one (sigma below about 0.8)
/// leaves the image as it is. Measured against SkiaSharp: the impulse responses match exactly. Pixels outside are
/// transparent.
pub fn blur_premultiplied(px: &mut [[u8; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32) {
    gauss(px, w, h, sigma_x, sigma_y, true);
}

/// [`blur_premultiplied`], with each colour kept at or below its alpha when `premultiplied`; Skia does not clamp,
/// which shows only where the bytes are straight colours ([`blur`] on an unpremultiplied bitmap).
fn gauss(px: &mut [[u8; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32, premultiplied: bool) {
    if w == 0 || h == 0 {
        return;
    }
    // One scratch buffer for both passes, only when a pass runs (each pass writes all of it).
    let mut tmp = Vec::new();
    if box_window(sigma_x) > 1 {
        tmp.resize(w * h, [0u8; 4]);
        horizontal(px, &mut tmp, w, h, sigma_x, premultiplied);
    }
    if box_window(sigma_y) > 1 {
        tmp.resize(w * h, [0u8; 4]);
        let mut t = transpose(px, w, h);
        horizontal(&mut t, &mut tmp, h, w, sigma_y, premultiplied);
        px.copy_from_slice(&transpose(&t, h, w));
    }
}

/// `calculate_window`: floor(sigma * 3 * sqrt(2 pi) / 4 + 0.5), at least 1. Skia takes no sigma above 532
/// (`kMaxSigma`).
fn box_window(sigma: f32) -> usize {
    if !(sigma > 0.0) {
        return 1;
    }
    ((sigma.min(532.0) as f64 * 3.0 * (2.0 * std::f64::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize).max(1)
}

/// The box passes a blur of `sigma` makes, each as the pixels it takes before and after its own.
fn box_passes(sigma: f32) -> Vec<(usize, usize)> {
    let window = box_window(sigma);
    if window < 255 {
        let r = window / 2;
        // An even window is two boxes of it, one shifted left and one right, then one of a pixel more, centered.
        return if window % 2 == 1 { vec![(r, r); 3] } else { vec![(r, r - 1), (r - 1, r), (r, r)] };
    }
    // `TentPass`: three sums of a wider window would no longer fit 32 bits.
    let window = 3 * window / 2;
    let r = window / 2;
    if window % 2 == 1 { vec![(r, r); 2] } else { vec![(r, r - 1), (r - 1, r)] }
}

fn horizontal(px: &mut [[u8; 4]], tmp: &mut [[u8; 4]], w: usize, h: usize, sigma: f32, premultiplied: bool) {
    let passes = box_passes(sigma);
    par_bands(px, tmp, w, h, |src, dst| gauss_row(src, dst, &passes, premultiplied));
    px.copy_from_slice(tmp);
}

/// The box passes over one row as one exact convolution, divided and rounded once, as `GaussPass` and `TentPass` do.
fn gauss_row(src: &[[u8; 4]], dst: &mut [[u8; 4]], passes: &[(usize, usize)], premultiplied: bool) {
    let w = src.len();
    let left: usize = passes.iter().map(|p| p.0).sum();
    let right: usize = passes.iter().map(|p| p.1).sum();
    let n = w + left + right;
    let mut a = vec![[0u64; 4]; n];
    for (i, p) in src.iter().enumerate() {
        a[left + i] = [p[0] as u64, p[1] as u64, p[2] as u64, p[3] as u64];
    }
    let mut b = vec![[0u64; 4]; n];
    let mut divisor = 1u64;
    for &(l, r) in passes {
        divisor *= (l + r + 1) as u64;
        let mut sum = [0u64; 4];
        for k in 0..=r.min(n - 1) {
            for c in 0..4 {
                sum[c] += a[k][c];
            }
        }
        for x in 0..n {
            b[x] = sum;
            if x >= l {
                for c in 0..4 {
                    sum[c] -= a[x - l][c];
                }
            }
            if x + r + 1 < n {
                for c in 0..4 {
                    sum[c] += a[x + r + 1][c];
                }
            }
        }
        std::mem::swap(&mut a, &mut b);
    }
    // `skvx::ScaledDividerU32`: the sum starts at `(divisor + 1) >> 1` and is multiplied by the rounded 32-bit
    // reciprocal, keeping the high half.
    let half = (divisor + 1) >> 1;
    let factor = ((1.0 / divisor as f64) * (1u64 << 32) as f64).round() as u64;
    let divide = |v: u64| ((v + half) * factor) >> 32;
    for (x, d) in dst.iter_mut().enumerate() {
        let v = a[left + x];
        let alpha = divide(v[3]).min(255) as u8;
        let limit = if premultiplied { alpha } else { 255 };
        let ch = |c: usize| (divide(v[c]).min(255) as u8).min(limit);
        *d = [ch(0), ch(1), ch(2), alpha];
    }
}

/// Runs `f(source row, target row)` for every row, split over the CPU cores.
pub fn par_bands(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, f: impl Fn(&[[u8; 4]], &mut [[u8; 4]]) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(h).min((w * h / 65_536).max(1));
    if threads <= 1 {
        for (s, d) in src.chunks(w).zip(dst.chunks_mut(w)) {
            f(s, d);
        }
        return;
    }
    let band = h.div_ceil(threads) * w;
    std::thread::scope(|scope| {
        for (s, d) in src.chunks(band).zip(dst.chunks_mut(band)) {
            let f = &f;
            scope.spawn(move || {
                for (s, d) in s.chunks(w).zip(d.chunks_mut(w)) {
                    f(s, d);
                }
            });
        }
    });
}

/// The `w` x `h` pixels with rows and columns swapped.
pub fn transpose(px: &[[u8; 4]], w: usize, h: usize) -> Vec<[u8; 4]> {
    let mut out = vec![[0u8; 4]; w * h];
    const B: usize = 32;
    for by in (0..h).step_by(B) {
        for bx in (0..w).step_by(B) {
            for y in by..(by + B).min(h) {
                for x in bx..(bx + B).min(w) {
                    out[x * h + y] = px[y * w + x];
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Color filters

/// The straight color Skia sees for a pixel: no color under zero alpha.
#[inline]
pub fn skia_px(c: Px) -> Px {
    if c[3] == 0 { TRANSPARENT } else { c }
}

/// `SKColorFilter.CreateColorMatrix(m)` on one straight pixel: a 4 x 5 row-major matrix over unpremultiplied
/// channels in 0..1, the fifth column a translation in 0..1, results clamped.
pub fn color_matrix_px(c: Px, m: &[f32; 20]) -> Px {
    let c = skia_px(c);
    let [r, g, b, a] = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0];
    let row = |i: usize| clamp01(m[i] * r + m[i + 1] * g + m[i + 2] * b + m[i + 3] * a + m[i + 4]);
    let oa = row(15);
    if oa <= 0.0 {
        return TRANSPARENT;
    }
    [to_byte(row(0) * 255.0), to_byte(row(5) * 255.0), to_byte(row(10) * 255.0), to_byte(oa * 255.0)]
}

/// `ApplyColorMatrix`: the source drawn through `SKColorFilter.CreateColorMatrix(m)`.
pub fn color_matrix(src: &RgbaImage, m: &[f32; 20]) -> RgbaImage {
    map_pixels(src, |c| color_matrix_px(c, m))
}

/// `SKColorFilter.CreateTable(a, r, g, b)` (a `None` table keeps the channel), on unpremultiplied channels.
pub fn color_table(src: &RgbaImage, a: Option<&[u8; 256]>, r: Option<&[u8; 256]>, g: Option<&[u8; 256]>, b: Option<&[u8; 256]>) -> RgbaImage {
    map_pixels(src, |c| {
        let c = skia_px(c);
        let t = |table: Option<&[u8; 256]>, v: u8| table.map_or(v, |t| t[v as usize]);
        let out = [t(r, c[0]), t(g, c[1]), t(b, c[2]), t(a, c[3])];
        if out[3] == 0 { TRANSPARENT } else { out }
    })
}

/// `ApplyPixelOperation`: every pixel mapped by `f`, rows split over the CPU cores.
pub fn map_pixels(src: &RgbaImage, f: impl Fn(Px) -> Px + Sync) -> RgbaImage {
    let s = Src::new(src);
    par_rows(s.w, s.h, |y, row| {
        let line = &s.px[y * s.w..(y + 1) * s.w];
        for (d, c) in row.iter_mut().zip(line) {
            *d = f(*c);
        }
    })
}

/// The Skia blend modes the effects use (`SKBlendMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Src,
    SrcOver,
    SrcIn,
    DstOut,
    Modulate,
    Screen,
}

impl Blend {
    pub fn tiny_skia(self) -> BlendMode {
        use tiny_skia::BlendMode as B;
        match self {
            Self::Src => B::Source,
            Self::SrcOver => B::SourceOver,
            Self::SrcIn => B::SourceIn,
            Self::DstOut => B::DestinationOut,
            Self::Modulate => B::Modulate,
            Self::Screen => B::Screen,
        }
    }
}

/// Skia's blend of a straight source pixel over a straight destination pixel with `mode`, computed on premultiplied
/// values as Skia does, returned straight.
pub fn blend_px(mode: Blend, src: Px, dst: Px) -> Px {
    let s = premul_f(skia_px(src));
    let d = premul_f(skia_px(dst));
    let (sa, da) = (s[3], d[3]);
    let o: [f32; 4] = match mode {
        Blend::Src => s,
        Blend::SrcOver => std::array::from_fn(|i| s[i] + d[i] * (1.0 - sa)),
        Blend::SrcIn => std::array::from_fn(|i| s[i] * da),
        Blend::DstOut => std::array::from_fn(|i| d[i] * (1.0 - sa)),
        Blend::Modulate => std::array::from_fn(|i| s[i] * d[i]),
        Blend::Screen => std::array::from_fn(|i| s[i] + d[i] - s[i] * d[i]),
    };
    unpremul_f(o)
}

/// `SKColorFilter.CreateBlendMode(color, mode)` on one pixel: `color` blended onto the pixel.
pub fn blend_color_filter_px(c: Px, color: Px, mode: Blend) -> Px {
    blend_px(mode, color, c)
}

fn premul_f(c: Px) -> [f32; 4] {
    let a = c[3] as f32 / 255.0;
    [c[0] as f32 / 255.0 * a, c[1] as f32 / 255.0 * a, c[2] as f32 / 255.0 * a, a]
}

fn unpremul_f(o: [f32; 4]) -> Px {
    let a = clamp01(o[3]);
    if a <= 0.0 {
        return TRANSPARENT;
    }
    let ab = to_byte(a * 255.0);
    if ab == 0 {
        return TRANSPARENT;
    }
    [to_byte(clamp01(o[0] / a) * 255.0), to_byte(clamp01(o[1] / a) * 255.0), to_byte(clamp01(o[2] / a) * 255.0), ab]
}

// ---------------------------------------------------------------------------------------------------------------------
// Image filters

/// `SKImageFilter.CreateMatrixConvolution` with a 3 x 3 kernel and its target at the center
/// (`ConvolutionHelper.Apply3x3`). Skia applies the tile mode only to a crop rectangle, which the effects never pass,
/// so pixels outside the image are transparent whatever tile mode the C# code names (measured against SkiaSharp).
/// `bias` is in 0..255 units. With `convolve_alpha` the premultiplied channels and alpha are convolved; without, the
/// unpremultiplied colors are and alpha stays.
pub fn convolve_3x3(src: &RgbaImage, kernel: &[f32; 9], gain: f32, bias: f32, convolve_alpha: bool) -> RgbaImage {
    let s = Src::new(src);
    let (w, h) = (s.w as i64, s.h as i64);
    par_rows(s.w, s.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut acc = [0f32; 4];
            for ky in 0..3i64 {
                for kx in 0..3i64 {
                    let (sx, sy) = (x as i64 + kx - 1, y as i64 + ky - 1);
                    if sx < 0 || sy < 0 || sx >= w || sy >= h {
                        continue;
                    }
                    let p = skia_px(s.at(sx as usize, sy as usize));
                    let k = kernel[(ky * 3 + kx) as usize];
                    if convolve_alpha {
                        let a = p[3] as f32 / 255.0;
                        acc[0] += p[0] as f32 * a * k;
                        acc[1] += p[1] as f32 * a * k;
                        acc[2] += p[2] as f32 * a * k;
                        acc[3] += p[3] as f32 * k;
                    } else {
                        for c in 0..3 {
                            acc[c] += p[c] as f32 * k;
                        }
                    }
                }
            }
            *out = if convolve_alpha {
                let a = (acc[3] * gain + bias).clamp(0.0, 255.0);
                if a <= 0.0 {
                    TRANSPARENT
                } else {
                    let c = |v: f32| (v * gain + bias).clamp(0.0, a) / a * 255.0;
                    let ab = to_byte(a);
                    if ab == 0 { TRANSPARENT } else { [to_byte(c(acc[0])), to_byte(c(acc[1])), to_byte(c(acc[2])), ab] }
                }
            } else {
                let center = skia_px(s.at(x, y));
                if center[3] == 0 {
                    TRANSPARENT
                } else {
                    [to_byte(acc[0] * gain + bias), to_byte(acc[1] * gain + bias), to_byte(acc[2] * gain + bias), center[3]]
                }
            };
        }
    })
}

/// `SKImageFilter.CreateDilate(rx, ry)`: each channel the maximum over a (2 rx + 1) x (2 ry + 1) box, on premultiplied
/// values, transparent outside.
pub fn dilate(src: &RgbaImage, rx: u32, ry: u32) -> RgbaImage {
    let pixmap = to_pixmap(src);
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data: Vec<[u8; 4]> = pixmap.pixels().iter().map(|p| [p.red(), p.green(), p.blue(), p.alpha()]).collect();
    let pass = |data: &[[u8; 4]], w: usize, h: usize, r: usize| -> Vec<[u8; 4]> {
        let mut out = vec![[0u8; 4]; w * h];
        par_bands(data, &mut out, w, h, |s, d| {
            // The row in blocks as long as the window (van Herk): a window spans at most two of them, so its maximum is
            // that of the end of one block and of the start of the next, whatever the radius.
            let window = 2 * r + 1;
            let max = |a: [u8; 4], b: [u8; 4]| -> [u8; 4] { std::array::from_fn(|c| a[c].max(b[c])) };
            let (mut from_start, mut to_end) = (s.to_vec(), s.to_vec());
            for x in (1..w).filter(|x| x % window != 0) {
                from_start[x] = max(from_start[x], from_start[x - 1]);
            }
            for x in (0..w - 1).rev().filter(|x| (x + 1) % window != 0) {
                to_end[x] = max(to_end[x], to_end[x + 1]);
            }
            for (x, out) in d.iter_mut().enumerate() {
                let last = (x + r).min(w - 1);
                *out = match x.checked_sub(r) {
                    // Cut off by the left edge, the window starts with the first block and lies in it.
                    None => from_start[last],
                    // Cut off by the right edge, it can lie in one block without starting with it.
                    Some(first) if first / window == last / window => to_end[first],
                    Some(first) => max(to_end[first], from_start[last]),
                };
            }
        });
        out
    };
    let mut data = if rx > 0 { pass(&data, w, h, rx as usize) } else { data };
    if ry > 0 {
        let t = transpose(&data, w, h);
        let t = pass(&t, h, w, ry as usize);
        data = transpose(&t, h, w);
    }
    let mut out = Pixmap::new(w as u32, h as u32).expect("non-empty size");
    for (d, p) in out.pixels_mut().iter_mut().zip(&data) {
        *d = PremultipliedColorU8::from_rgba(p[0].min(p[3]), p[1].min(p[3]), p[2].min(p[3]), p[3]).unwrap_or(PremultipliedColorU8::TRANSPARENT);
    }
    from_pixmap(&out)
}

/// Draws a premultiplied `layer` onto `target` at (`x`, `y`) with `mode` and `opacity` (a `SKPaint` with
/// `BlendMode` and `Color.WithAlpha`).
pub fn draw_layer(target: &mut Pixmap, layer: &Pixmap, x: i32, y: i32, mode: Blend, opacity: f32) {
    let paint = PixmapPaint { opacity: clamp01(opacity), blend_mode: mode.tiny_skia(), quality: FilterQuality::Nearest };
    target.draw_pixmap(x, y, layer.as_ref(), &paint, Transform::identity(), None);
}

/// A tiny-skia color from a straight pixel.
pub fn color(c: Px) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3])
}

/// A solid, antialiased paint of a straight color (`new SKPaint { Color = c, IsAntialias = true }`).
pub fn paint(c: Px) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(c));
    p.anti_alias = true;
    p
}

/// `SKColor.WithAlpha`.
pub fn with_alpha(c: Px, a: u8) -> Px {
    [c[0], c[1], c[2], a]
}

// ---------------------------------------------------------------------------------------------------------------------
// Paths flattened as Skia flattens them

/// The quarter arcs of a circle of radius `r` about the origin as Skia flattens its conics into quads: from the
/// right point clockwise (y down), the bottom-right, bottom-left, top-left and top-right quarters. Skia keeps one
/// quad per quarter when that is within a quarter pixel of the arc (`SkConic::computeQuadPOW2`), which tiny-skia
/// never does (it splits every conic at least once), so small circles there are rounder and slightly smaller.
pub fn circle_quarters(r: f32) -> [Vec<(Point, Point)>; 4] {
    let mut quarters: [Vec<(Point, Point)>; 4] = Default::default();
    let a = std::f32::consts::FRAC_1_SQRT_2 - 1.0;
    let k = a / (4.0 * (2.0 + a));
    let error = ((k * -r) * (k * -r) * 2.0).sqrt();
    if error <= 0.25 {
        let p = |x: f32, y: f32| Point::from_xy(x, y);
        quarters[0].push((p(r, r), p(0.0, r)));
        quarters[1].push((p(-r, r), p(-r, 0.0)));
        quarters[2].push((p(-r, -r), p(0.0, -r)));
        quarters[3].push((p(r, -r), p(r, 0.0)));
        return quarters;
    }
    let Some(oval) = PathBuilder::from_circle(0.0, 0.0, r) else { return quarters };
    let mut quarter = 0;
    for seg in oval.segments() {
        if let PathSegment::QuadTo(c, p) = seg {
            quarters[quarter.min(3)].push((c, p));
            if (p.x.abs() < 1e-4 && p.y.abs() > 0.0) || (p.y.abs() < 1e-4 && p.x.abs() > 0.0) {
                quarter += 1;
            }
        }
    }
    quarters
}

/// Adds a circle (`SKPath.AddCircle`, `canvas.DrawCircle`) flattened as Skia does.
pub fn push_circle(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32) {
    if !(r > 0.0) {
        return;
    }
    pb.move_to(cx + r, cy);
    for q in circle_quarters(r) {
        for (c, p) in q {
            pb.quad_to(c.x + cx, c.y + cy, p.x + cx, p.y + cy);
        }
    }
    pb.close();
}

/// Adds a rounded rectangle (`SKPath.AddRoundRect`, `canvas.DrawRoundRect`) with circular corners of `r`, flattened
/// as Skia does.
pub fn push_round_rect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let Some(rect) = Rect::from_xywh(x, y, w, h) else { return };
    if !(r > 0.0) {
        pb.push_rect(rect);
        return;
    }
    let quarters = circle_quarters(r);
    let (l, t, rt, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let centers = [(rt - r, b - r), (l + r, b - r), (l + r, t + r), (rt - r, t + r)];
    let starts = [(rt, b - r), (l + r, b), (l, t + r), (rt - r, t)];
    pb.move_to(rt, t + r);
    for (i, q) in quarters.iter().enumerate() {
        pb.line_to(starts[i].0, starts[i].1);
        let (cx, cy) = centers[i];
        for (c, p) in q {
            pb.quad_to(c.x + cx, c.y + cy, p.x + cx, p.y + cy);
        }
    }
    pb.close();
}

/// A circle path (`SKPath.AddCircle`), flattened as Skia flattens it: use it instead of `PathBuilder::from_circle`,
/// whose small circles come out rounder and smaller than Skia's.
pub fn circle_path(cx: f32, cy: f32, r: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    push_circle(&mut pb, cx, cy, r);
    pb.finish()
}

/// `canvas.DrawCircle(cx, cy, r, paint)` filled.
pub fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, paint: &Paint) {
    if let Some(path) = circle_path(cx, cy, r) {
        pm.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Text (`SKFont`, `SKCanvas.DrawText`)

/// Laid-out text as glyph outlines, from the editor's text engine (system fonts with fallback).
pub struct TextPath {
    /// The outlines, with the layout box's top-left at (0, 0); `None` for blank text.
    pub path: Option<Path>,
    pub width: f32,
    pub height: f32,
    /// The first line's baseline, from the top of the box: `SKCanvas.DrawText` takes the baseline as its `y`.
    pub baseline: f32,
}

/// The outlines of `text` in `family` (empty: the default sans serif) at `size` pixels.
pub fn text_path(text: &str, family: &str, size: f32, bold: bool, italic: bool) -> TextPath {
    let spec = sharex_render::text::TextSpec { text, family, size: size.max(1.0), bold, italic };
    let mut engine = sharex_render::text::engine();
    let outline = engine.outline(&spec, None, sharex_render::text::LineAlign::Left);
    TextPath { path: outline.path, width: outline.width, height: outline.height, baseline: outline.baseline }
}

/// `SKFont.MeasureText`: the advance width of `text`.
pub fn measure_text(text: &str, family: &str, size: f32, bold: bool, italic: bool) -> f32 {
    let spec = sharex_render::text::TextSpec { text, family, size: size.max(1.0), bold, italic };
    let mut engine = sharex_render::text::engine();
    engine.measure(&spec).0
}

/// A typeface at a size as the effects make one: `new SKFont(SKTypeface.FromFamilyName(family, weight, slant), size)`
/// with SkiaSharp's defaults (anti-aliased, no subpixel positioning, normal hinting). An empty or unknown family is the
/// default typeface, as `?? SKTypeface.Default` gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSpec<'a> {
    pub family: &'a str,
    pub size: f32,
    /// `SKFontStyleWeight`: 400 normal, 500 medium, 700 bold.
    pub weight: u16,
    pub italic: bool,
}

impl<'a> FontSpec<'a> {
    /// `SKFontStyleWeight.Bold` or `Normal`.
    pub fn new(family: &'a str, size: f32, bold: bool, italic: bool) -> Self {
        Self { family, size, weight: if bold { 700 } else { 400 }, italic }
    }

    pub fn bold(&self) -> bool {
        self.weight >= 600
    }
}

/// `SKFont.Metrics`: `ascent` above the baseline (negative), `descent` below it, `leading` between lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
}

impl FontMetrics {
    /// `SKFont.Spacing`: the distance from one baseline to the next.
    pub fn spacing(&self) -> f32 {
        self.descent - self.ascent + self.leading
    }
}

/// Arial's ascent + descent and line gap per pixel of size (its `hhea`/`OS/2` values 1854 + 434 and 67 of 2048).
const ASCENT_PLUS_DESCENT: f32 = (1854.0 + 434.0) / 2048.0;
const LEADING: f32 = 67.0 / 2048.0;

/// A font's metrics from the shared text engine. It gives only where it puts the first baseline, centred in a line of
/// `LINE_HEIGHT` x size, which fixes ascent - descent; ascent + descent and the line gap are taken as Arial's (exact
/// for the default font, close for most others).
pub fn engine_metrics(family: &str, size: f32, bold: bool, italic: bool) -> FontMetrics {
    let baseline = text_path("H", family, size, bold, italic).baseline;
    let difference = 2.0 * baseline - size * sharex_render::text::LINE_HEIGHT;
    let sum = ASCENT_PLUS_DESCENT * size;
    FontMetrics { ascent: -(sum + difference) / 2.0, descent: (sum - difference) / 2.0, leading: LEADING * size }
}

/// Draws and measures text as Skia does on this system: glyph masks from the system's scaler context (DirectWrite on
/// Windows), pre-blended and blitted as Skia's raster backend blits them. The Photo editor implements it
/// (`sharex_photo_editor::effect_text`), which depends on this crate, so the app installs it with
/// [`set_text_backend`]. Without one, the effects fill the shared text engine's outlines.
pub trait TextBackend: Send + Sync {
    /// `SKFont.Metrics`.
    fn metrics(&self, font: &FontSpec) -> FontMetrics;
    /// `SKFont.MeasureText(text)`: the sum of the advances, no kerning or shaping.
    fn measure(&self, font: &FontSpec, text: &str) -> f32;
    /// `SKFont.GetTextPath(text, (x, y))`: the glyph outlines with the first glyph's origin at (`x`, `y`) on the
    /// baseline; `None` for blank text.
    fn path(&self, font: &FontSpec, text: &str, x: f32, y: f32) -> Option<Path>;
    /// `SKCanvas.DrawText(text, x, y, font, paint)` with an anti-aliased solid paint of `color` (straight alpha), the
    /// canvas's matrix `transform`: the first glyph's origin at (`x`, `y`) on the baseline.
    #[allow(clippy::too_many_arguments)]
    fn draw(&self, target: &mut PixmapMut<'_>, font: &FontSpec, text: &str, x: f32, y: f32, color: Px, transform: Transform);
}

static TEXT_BACKEND: std::sync::OnceLock<&'static dyn TextBackend> = std::sync::OnceLock::new();

/// Installs the text backend for every effect; the first one installed stays.
pub fn set_text_backend(backend: &'static dyn TextBackend) {
    let _ = TEXT_BACKEND.set(backend);
}

/// The installed text backend, if any.
pub fn text_backend() -> Option<&'static dyn TextBackend> {
    TEXT_BACKEND.get().copied()
}

/// `SKCanvas.DrawText(text, x, y, font, paint)` with a solid anti-aliased paint under `transform`, cut by `clip`'s
/// coverage: through the [`TextBackend`] when one is installed, otherwise by filling the shared text engine's outlines.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    target: &mut PixmapMut<'_>,
    font: &FontSpec,
    text: &str,
    x: f32,
    y: f32,
    color: Px,
    transform: Transform,
    clip: Option<&Mask>,
) {
    let Some(backend) = text_backend() else {
        let t = text_path(text, font.family, font.size, font.bold(), font.italic);
        if let Some(path) = &t.path {
            target.fill_path(path, &paint(color), FillRule::Winding, transform.pre_translate(x, y - t.baseline), clip);
        }
        return;
    };
    let Some(clip) = clip else {
        backend.draw(target, font, text, x, y, color, transform);
        return;
    };
    // Skia's anti-aliased clip scales each blitted pixel's coverage by the clip's; drawn on a copy and mixed back by the
    // clip's coverage, the pixels the clip covers fully are the same, and the edges within a level.
    let before = target.data_mut().to_vec();
    backend.draw(target, font, text, x, y, color, transform);
    let coverage = clip.data();
    for (i, (px, old)) in target.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(before.as_chunks::<4>().0).enumerate() {
        let c = coverage.get(i).copied().unwrap_or(0) as u32;
        if c == 255 || px == old {
            continue;
        }
        for (p, &o) in px.iter_mut().zip(old) {
            *p = ((o as u32 * (255 - c) + *p as u32 * c + 127) / 255) as u8;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Color models (`SKColor`)

const EPSILON: f32 = 0.001;

/// `SKColor.FromHsl(h, s, l, a)`: hue in degrees, saturation and lightness in percent; channels truncated.
pub fn from_hsl(h: f32, s: f32, l: f32, a: u8) -> Px {
    let (h, s, l) = (h / 360.0, s / 100.0, l / 100.0);
    let (mut r, mut g, mut b) = (l * 255.0, l * 255.0, l * 255.0);
    if s.abs() > EPSILON {
        let v2 = if l < 0.5 { l * (1.0 + s) } else { (l + s) - (s * l) };
        let v1 = 2.0 * l - v2;
        r = 255.0 * hue_to_rgb(v1, v2, h + 1.0 / 3.0);
        g = 255.0 * hue_to_rgb(v1, v2, h);
        b = 255.0 * hue_to_rgb(v1, v2, h - 1.0 / 3.0);
    }
    [trunc_byte(r), trunc_byte(g), trunc_byte(b), a]
}

fn hue_to_rgb(v1: f32, v2: f32, mut vh: f32) -> f32 {
    if vh < 0.0 {
        vh += 1.0;
    }
    if vh > 1.0 {
        vh -= 1.0;
    }
    if 6.0 * vh < 1.0 {
        return v1 + (v2 - v1) * 6.0 * vh;
    }
    if 2.0 * vh < 1.0 {
        return v2;
    }
    if 3.0 * vh < 2.0 {
        return v1 + (v2 - v1) * ((2.0 / 3.0) - vh) * 6.0;
    }
    v1
}

/// `(byte)value` of a float: truncated, and wrapped as .NET's unchecked conversion does for 0..=255 only (values the
/// color models produce).
fn trunc_byte(v: f32) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

/// `SKColor.ToHsl`: (hue in degrees, saturation and lightness in percent).
pub fn to_hsl(c: Px) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let min = r.min(g).min(b);
    let max = r.max(g).max(b);
    let delta = max - min;
    let (mut h, mut s) = (0.0, 0.0);
    let l = (max + min) / 2.0;
    if delta.abs() > EPSILON {
        s = if l < 0.5 { delta / (max + min) } else { delta / (2.0 - max - min) };
        h = hue_of(r, g, b, max, delta);
    }
    (h * 360.0, s * 100.0, l * 100.0)
}

/// `SKColor.FromHsv(h, s, v, a)`: hue in degrees, saturation and value in percent; channels truncated.
pub fn from_hsv(h: f32, s: f32, v: f32, a: u8) -> Px {
    let (mut h, s, v) = (h / 360.0, s / 100.0, v / 100.0);
    let (mut r, mut g, mut b) = (v, v, v);
    if s.abs() > EPSILON {
        h *= 6.0;
        if (h - 6.0).abs() < EPSILON {
            h = 0.0;
        }
        let hi = h as i32;
        let v1 = v * (1.0 - s);
        let v2 = v * (1.0 - s * (h - hi as f32));
        let v3 = v * (1.0 - s * (1.0 - (h - hi as f32)));
        (r, g, b) = match hi {
            0 => (v, v3, v1),
            1 => (v2, v, v1),
            2 => (v1, v, v3),
            3 => (v1, v2, v),
            4 => (v3, v1, v),
            _ => (v, v1, v2),
        };
    }
    [trunc_byte(r * 255.0), trunc_byte(g * 255.0), trunc_byte(b * 255.0), a]
}

fn hue_of(r: f32, g: f32, b: f32, max: f32, delta: f32) -> f32 {
    let dr = (((max - r) / 6.0) + (delta / 2.0)) / delta;
    let dg = (((max - g) / 6.0) + (delta / 2.0)) / delta;
    let db = (((max - b) / 6.0) + (delta / 2.0)) / delta;
    let mut h = if (r - max).abs() < EPSILON {
        db - dg
    } else if (g - max).abs() < EPSILON {
        (1.0 / 3.0) + dr - db
    } else {
        (2.0 / 3.0) + dg - dr
    };
    if h < 0.0 {
        h += 1.0;
    }
    if h > 1.0 {
        h -= 1.0;
    }
    h
}

// ---------------------------------------------------------------------------------------------------------------------
// System.Random

/// `System.Random`. Seeded, it is .NET's subtractive generator (`Net5CompatSeedImpl`), so a seeded effect draws
/// the same pattern as the C# editor. `Random.Shared` is unseeded there, so [`DotNetRandom::shared`] seeds from
/// the clock.
#[derive(Clone, Debug)]
pub struct DotNetRandom {
    seed_array: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl DotNetRandom {
    const MBIG: i32 = i32::MAX;
    const MSEED: i32 = 161_803_398;

    /// `new Random(seed)`.
    pub fn new(seed: i32) -> Self {
        let mut seed_array = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = Self::MSEED - subtraction;
        seed_array[55] = mj;
        let mut mk = 1i32;
        let mut ii = 0usize;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seed_array[ii] = mk;
            mk = mj - mk;
            if mk < 0 {
                mk += Self::MBIG;
            }
            mj = seed_array[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let mut n = i + 30;
                if n >= 55 {
                    n -= 55;
                }
                seed_array[i] = seed_array[i].wrapping_sub(seed_array[1 + n]);
                if seed_array[i] < 0 {
                    seed_array[i] = seed_array[i].wrapping_add(Self::MBIG);
                }
            }
        }
        Self { seed_array, inext: 0, inextp: 21 }
    }

    /// `Random.Shared`: a generator seeded from the clock and a counter, different on every call.
    pub fn shared() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mixed = nanos ^ ((COUNTER.fetch_add(1, Ordering::Relaxed) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        Self::new((mixed ^ (mixed >> 32)) as i32)
    }

    fn internal_sample(&mut self) -> i32 {
        let mut inext = self.inext + 1;
        if inext >= 56 {
            inext = 1;
        }
        let mut inextp = self.inextp + 1;
        if inextp >= 56 {
            inextp = 1;
        }
        let mut ret = self.seed_array[inext].wrapping_sub(self.seed_array[inextp]);
        if ret == Self::MBIG {
            ret -= 1;
        }
        if ret < 0 {
            ret = ret.wrapping_add(Self::MBIG);
        }
        self.seed_array[inext] = ret;
        self.inext = inext;
        self.inextp = inextp;
        ret
    }

    fn sample(&mut self) -> f64 {
        self.internal_sample() as f64 * (1.0 / Self::MBIG as f64)
    }

    fn sample_large_range(&mut self) -> f64 {
        let mut result = self.internal_sample();
        if self.internal_sample() % 2 == 0 {
            result = -result;
        }
        let mut d = result as f64;
        d += (i32::MAX - 1) as f64;
        d / (2.0 * i32::MAX as f64 - 1.0)
    }

    /// `Next()`: 0 to `i32::MAX - 1`.
    pub fn next(&mut self) -> i32 {
        self.internal_sample()
    }

    /// `Next(max)`: 0 to `max - 1` (0 when `max` is 0, which takes a sample as in .NET, or less).
    pub fn next_max(&mut self, max: i32) -> i32 {
        if max < 0 {
            return 0;
        }
        (self.sample() * max as f64) as i32
    }

    /// `Next(min, max)`: `min` to `max - 1` (`min` when they are equal, which takes a sample as in .NET, or when `max`
    /// is less).
    pub fn next_range(&mut self, min: i32, max: i32) -> i32 {
        if max < min {
            return min;
        }
        let range = max as i64 - min as i64;
        if range <= i32::MAX as i64 {
            (self.sample() * range as f64) as i32 + min
        } else {
            ((self.sample_large_range() * range as f64) as i64 + min as i64) as i32
        }
    }

    /// `NextDouble()`: 0 to 1, 1 excluded.
    pub fn next_double(&mut self) -> f64 {
        self.sample()
    }

    /// `NextSingle()`: a float in 0..1. A sample that rounds up to 1 is drawn again, as .NET does.
    pub fn next_single(&mut self) -> f32 {
        loop {
            let v = self.sample() as f32;
            if v < 1.0 {
                return v;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Drawing on a canvas (`SKCanvas.DrawBitmap`, `DrawPath` with a stroke)

/// `SKCanvas.DrawBitmap(source, x, y)`: the source drawn source-over at a whole-pixel offset.
pub fn draw_bitmap(pixmap: &mut Pixmap, source: &RgbaImage, x: i32, y: i32) {
    draw_bitmap_mut(&mut pixmap.as_mut(), source, x, y);
}

/// [`draw_bitmap`] onto a pixmap view (a canvas's pixels, [`canvas_pixmap`]).
pub fn draw_bitmap_mut(pixmap: &mut PixmapMut, source: &RgbaImage, x: i32, y: i32) {
    let src = to_pixmap(source);
    pixmap.draw_pixmap(x, y, src.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
}

/// `SKCanvas.ClipPath(path, Intersect, antialias: true)` then `DrawBitmap(source, 0, 0)` on a cleared canvas: the
/// clip's coverage from the port of Skia's scan converters (`SkAAClip`), each premultiplied channel scaled by it as the shader
/// blitter does (`SkAlpha255To256`, then `SkAlphaMul`). On an unpremultiplied bitmap ([`straight_store`]) Skia
/// draws in floats: the colour stays and the alpha is `a * coverage / 255`, rounded half up.
pub fn clip_bitmap(source: &RgbaImage, path: &sharex_render::sk_path::SkPath) -> RgbaImage {
    let (w, h) = (source.width(), source.height());
    let mask = sharex_render::scan::clip_sk_path_mask(path, FillRule::Winding, false, w, h);
    let straight = straight_store();
    let mut out = source.clone();
    for (p, &m) in out.pixels_mut().zip(&mask) {
        if m == 255 {
            continue;
        }
        if straight {
            let a = (p.0[3] as f32 * (1.0 / 255.0)) * (m as f32 * (1.0 / 255.0));
            let a = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            p.0 = if a == 0 { TRANSPARENT } else { [p.0[0], p.0[1], p.0[2], a] };
            continue;
        }
        let scale = m as u32 + 1;
        let ch = |v: u8| ((v as u32 * scale) >> 8) as u8;
        let [r, g, b, a] = premultiply(p.0).map(ch);
        p.0 = PremultipliedColorU8::from_rgba(r, g, b, a).map_or(TRANSPARENT, demultiply);
    }
    out
}

/// A stroke of `path` with `width` and Skia's defaults (miter join, butt cap).
pub fn stroke_path(pm: &mut Pixmap, path: &Path, width: f32, paint: &Paint) {
    let stroke = Stroke { width, ..Default::default() };
    pm.stroke_path(path, paint, &stroke, Transform::identity(), None);
}

// ---------------------------------------------------------------------------------------------------------------------
// Image sampling (`SKSamplingOptions`)

/// How an image is sampled (`SKSamplingOptions`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sampling {
    Nearest,
    /// `SKFilterMode.Linear` without mipmaps.
    Linear,
    /// `SKCubicResampler` with its B and C.
    Cubic { b: f32, c: f32 },
}

/// `SKCubicResampler.Mitchell` (`SkiaImageHelpers.HighQualitySampling`).
pub const MITCHELL: Sampling = Sampling::Cubic { b: 1.0 / 3.0, c: 1.0 / 3.0 };

/// The Mitchell-Netravali cubic of `b` and `c` at distance `x`.
pub fn cubic_weight(x: f32, b: f32, c: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * x * x * x + (-18.0 + 12.0 * b + 6.0 * c) * x * x + (6.0 - 2.0 * b)) / 6.0
    } else if x < 2.0 {
        ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + (8.0 * b + 24.0 * c)) / 6.0
    } else {
        0.0
    }
}

/// A premultiplied image to sample, edges clamped or repeated (`SKShaderTileMode.Clamp` / `Repeat`).
pub struct Sampler<'a> {
    px: &'a [PremultipliedColorU8],
    w: i32,
    h: i32,
    repeat: bool,
    pub sampling: Sampling,
}

impl<'a> Sampler<'a> {
    pub fn new(image: &'a Pixmap, sampling: Sampling, repeat: bool) -> Self {
        Self { px: image.pixels(), w: image.width() as i32, h: image.height() as i32, repeat, sampling }
    }

    #[inline]
    fn texel(&self, x: i32, y: i32) -> [f32; 4] {
        let (x, y) = if self.repeat { (x.rem_euclid(self.w), y.rem_euclid(self.h)) } else { (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1)) };
        let p = self.px[(y * self.w + x) as usize];
        [p.red() as f32, p.green() as f32, p.blue() as f32, p.alpha() as f32]
    }

    /// The premultiplied color (0..255) at image point (`u`, `v`), pixel centers at half coordinates.
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        match self.sampling {
            // Skia biases nearest sampling down by one 16.16 fixed-point step, so a point exactly on a pixel edge
            // takes the pixel before it.
            Sampling::Nearest => self.texel((u - 1.0 / 65536.0).floor() as i32, (v - 1.0 / 65536.0).floor() as i32),
            Sampling::Linear => {
                let (cx, cy) = (u - 0.5, v - 0.5);
                let (x0, y0) = (cx.floor(), cy.floor());
                let (tx, ty) = (cx - x0, cy - y0);
                let (x0, y0) = (x0 as i32, y0 as i32);
                let (a, b, c, d) = (self.texel(x0, y0), self.texel(x0 + 1, y0), self.texel(x0, y0 + 1), self.texel(x0 + 1, y0 + 1));
                std::array::from_fn(|i| {
                    let top = a[i] + (b[i] - a[i]) * tx;
                    let bottom = c[i] + (d[i] - c[i]) * tx;
                    top + (bottom - top) * ty
                })
            }
            Sampling::Cubic { b, c } => {
                let (cx, cy) = (u - 0.5, v - 0.5);
                let (x0, y0) = (cx.floor(), cy.floor());
                let (tx, ty) = (cx - x0, cy - y0);
                let (x0, y0) = (x0 as i32, y0 as i32);
                let wx = [cubic_weight(1.0 + tx, b, c), cubic_weight(tx, b, c), cubic_weight(1.0 - tx, b, c), cubic_weight(2.0 - tx, b, c)];
                let wy = [cubic_weight(1.0 + ty, b, c), cubic_weight(ty, b, c), cubic_weight(1.0 - ty, b, c), cubic_weight(2.0 - ty, b, c)];
                let mut out = [0.0f32; 4];
                for (j, wyj) in wy.iter().enumerate() {
                    let mut row = [0.0f32; 4];
                    for (i, wxi) in wx.iter().enumerate() {
                        let t = self.texel(x0 - 1 + i as i32, y0 - 1 + j as i32);
                        for k in 0..4 {
                            row[k] += t[k] * wxi;
                        }
                    }
                    for k in 0..4 {
                        out[k] += row[k] * wyj;
                    }
                }
                // Skia clamps a cubic's overshoot: alpha into 0..1, colors into 0..alpha.
                let a = out[3].clamp(0.0, 255.0);
                [out[0].clamp(0.0, a), out[1].clamp(0.0, a), out[2].clamp(0.0, a), a]
            }
        }
    }
}

/// `SkiaDrawing.Fill(color)`: a solid-color paint with antialiasing on or off.
pub fn solid(c: Px, anti_alias: bool) -> Paint<'static> {
    let mut p = paint(c);
    p.anti_alias = anti_alias;
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dilate_takes_the_maximum_of_the_whole_window() {
        let image = RgbaImage::from_fn(23, 9, |x, y| {
            let v = (x * 73 + y * 151 + x * y * 7) % 256;
            image::Rgba([v as u8, 255 - v as u8, (v / 2) as u8, 255])
        });
        for (rx, ry) in [(0, 1), (1, 0), (2, 3), (5, 4), (11, 2), (30, 30)] {
            let out = dilate(&image, rx, ry);
            for (x, y, p) in out.enumerate_pixels() {
                let (columns, rows) = (x.saturating_sub(rx)..=(x + rx).min(22), y.saturating_sub(ry)..=(y + ry).min(8));
                let window = rows.flat_map(|sy| columns.clone().map(move |sx| (sx, sy)));
                let expected = window.fold([0; 4], |m: Px, (sx, sy)| std::array::from_fn(|c| m[c].max(image.get_pixel(sx, sy).0[c])));
                assert_eq!(p.0, expected, "radius {rx} x {ry} at {x}, {y}");
            }
        }
    }

    #[test]
    fn a_large_blur_keeps_a_bright_line_bright() {
        let row = [[255u8, 128, 0, 255]; 40];
        for sigma in [100.0f32, 135.0, 136.0, 150.0, 200.0] {
            let passes = box_passes(sigma);
            let mut src = vec![row[0]; 3 * box_window(sigma) + 40];
            let mut dst = vec![[0u8; 4]; src.len()];
            src[..40].copy_from_slice(&row);
            gauss_row(&src, &mut dst, &passes, true);
            assert_eq!(dst[src.len() / 2], [255, 128, 0, 255], "sigma {sigma}");
        }
    }

    /// The alpha a white line of 400 pixels keeps at every 50th one, as SkiaSharp's `CreateBlur` leaves it.
    #[test]
    fn a_large_blur_takes_two_wider_boxes() {
        for (sigma, expected) in [
            (100.0, [128, 177, 217, 240, 248, 240, 216, 176]),
            (135.0, [128, 165, 196, 217, 224, 217, 196, 164]),
            (136.0, [128, 158, 179, 192, 196, 192, 179, 157]),
            (150.0, [127, 152, 170, 181, 184, 180, 170, 152]),
            (200.0, [117, 131, 141, 147, 149, 147, 141, 131]),
            (532.0, [59, 61, 62, 63, 63, 63, 62, 61]),
            (600.0, [59, 61, 62, 63, 63, 63, 62, 61]),
        ] {
            let mut line = vec![[255u8; 4]; 400];
            blur_premultiplied(&mut line, 400, 1, sigma, 0.0);
            let alpha: Vec<u8> = line.iter().step_by(50).map(|p| p[3]).collect();
            assert_eq!(alpha, expected, "sigma {sigma}");
        }
    }

    #[test]
    fn seeded_random_matches_dotnet() {
        // new Random(42).Next() x 3 and Next(100) in .NET.
        let mut r = DotNetRandom::new(42);
        assert_eq!([r.next(), r.next(), r.next()], [1_434_747_710, 302_596_119, 269_548_474]);
        let mut r = DotNetRandom::new(0);
        assert_eq!(r.next(), 1_559_595_546);
        let mut r = DotNetRandom::new(42);
        assert_eq!(r.next_max(100), 66);
    }

    #[test]
    fn hsl_round_trips_primary_colors() {
        assert_eq!(from_hsl(0.0, 100.0, 50.0, 255), [255, 0, 0, 255]);
        assert_eq!(from_hsl(120.0, 100.0, 50.0, 255), [0, 255, 0, 255]);
        let (h, s, l) = to_hsl([0, 0, 255, 255]);
        assert!((h - 240.0).abs() < 0.01 && (s - 100.0).abs() < 0.01 && (l - 50.0).abs() < 0.01);
        assert_eq!(from_hsv(240.0, 100.0, 100.0, 255), [0, 0, 255, 255]);
    }

    #[test]
    fn blur_keeps_flat_interior_and_fades_at_edges() {
        let src = RgbaImage::from_pixel(40, 40, image::Rgba([200, 100, 50, 255]));
        let out = blur(&src, 3.0, 3.0);
        assert_eq!(out.get_pixel(20, 20).0, [200, 100, 50, 255]);
        assert!(out.get_pixel(0, 0)[3] < 255, "transparent outside darkens the corner");
        let clamped = blur_clamped_padded(&src, 3.0, 12);
        assert_eq!(clamped.get_pixel(0, 0)[3], 255);
        let small = blur(&src, 1.0, 1.0);
        assert_eq!(small.get_pixel(20, 20).0, [200, 100, 50, 255]);
    }

    #[test]
    fn identity_matrix_and_convolution_keep_the_image() {
        let src = RgbaImage::from_fn(5, 4, |x, y| image::Rgba([(x * 50) as u8, (y * 60) as u8, 90, 255]));
        let id = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        assert_eq!(color_matrix(&src, &id), src);
        let k = [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(convolve_3x3(&src, &k, 1.0, 0.0, false), src);
        assert_eq!(convolve_3x3(&src, &k, 1.0, 0.0, true), src);
    }

    #[test]
    fn dilate_spreads_opaque_pixels() {
        let mut src = RgbaImage::new(5, 5);
        src.put_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let out = dilate(&src, 1, 1);
        assert_eq!(out.get_pixel(1, 1).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn blend_modes_follow_skia() {
        assert_eq!(blend_px(Blend::SrcOver, [255, 0, 0, 255], [0, 0, 255, 255]), [255, 0, 0, 255]);
        assert_eq!(blend_px(Blend::Modulate, [128, 255, 255, 255], [200, 100, 50, 255]), [100, 100, 50, 255]);
        assert_eq!(blend_px(Blend::Screen, [0, 0, 0, 255], [200, 100, 50, 255]), [200, 100, 50, 255]);
        assert_eq!(blend_px(Blend::DstOut, [0, 0, 0, 255], [200, 100, 50, 255]), TRANSPARENT);
    }
}
