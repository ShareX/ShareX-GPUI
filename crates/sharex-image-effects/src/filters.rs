//! The Filters effects (`ShareX.ImageEffectsLib/Filters`): the pixel loops of `SkiaImageHelpers`, the kernels of
//! `SkiaConvolutionMatrixManager` and the canvas drawing of `SkiaDrawing`.
//!
//! The C# effects read and write pixels through `SkiaPixelBuffer`, which unpremultiplies the premultiplied `SKBitmap`
//! on lock and premultiplies it again on unlock. [`lock`] and [`unlock`] do the same round trip, so the loops see the
//! values the C# loops see.

use crate::{Px, color, next_inclusive, stop_px, Applied};
use image::RgbaImage;
use sharex_core::image_effects::{Gradient, GradientMode, PresetEffect};
use sharex_imaging::effects::skia::{self, from_pixmap, par_rows_px as par_rows, skia_round_trip, to_pixmap, DotNetRandom};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

const TRANSPARENT: Px = [0, 0, 0, 0];

// `ImageSides` (the `AnchorStyles` flags).
const TOP: i64 = 1;
const BOTTOM: i64 = 2;
const LEFT: i64 = 4;
const RIGHT: i64 = 8;

pub(crate) fn apply(effect: &PresetEffect, image: RgbaImage) -> Applied {
    let out = match effect.type_name() {
        "Blur" => blur(effect, image),
        "ColorDepth" => color_depth(&image, effect.int("BitsPerChannel")),
        "EdgeDetect" => convolve(&image, &Kernel::edge_detect()),
        "Emboss" => convolve(&image, &Kernel::emboss()),
        "GaussianBlur" => gaussian_blur(&image, effect.int("Radius")),
        "Glow" => glow(effect, image),
        "MatrixConvolution" => matrix_convolution(effect, &image),
        "MeanRemoval" => convolve(&image, &Kernel::mean_removal(9)),
        "Outline" => outline(&image, effect.int("Size"), color(effect, "Color"), effect.int("Padding"), effect.bool("OutlineOnly")),
        "Pixelate" => pixelate(&image, effect.int("Size"), effect.int("BorderSize"), color(effect, "BorderColor")),
        "RGBSplit" => rgb_split(&image, effect.pair("OffsetRed"), effect.pair("OffsetGreen"), effect.pair("OffsetBlue")),
        "Reflection" => draw_reflection(
            &image,
            effect.int("Percentage"),
            effect.int("MaxAlpha"),
            effect.int("MinAlpha"),
            effect.int("Offset"),
            effect.bool("Skew"),
            effect.int("SkewSize"),
        ),
        "Shadow" => add_shadow(
            &image,
            effect.float("Opacity"),
            effect.int("Size"),
            effect.float("Darkness") + 1.0,
            color(effect, "Color"),
            effect.pair("Offset"),
            effect.bool("AutoResize"),
        ),
        "Sharpen" => convolve(&image, &Kernel::sharpen(11)),
        "Slice" => slice(effect, &image),
        "Smooth" => convolve(&image, &Kernel::smooth(1)),
        "TornEdge" => torn_edges(&image, effect.int("Depth"), effect.int("Range"), effect.enum_value("Sides"), effect.bool("CurvedEdges")),
        "WaveEdge" => wavy_edges(&image, effect.int("Depth"), effect.int("Range"), effect.enum_value("Sides")),
        _ => return Applied::NotPorted(image),
    };
    Applied::Done(Some(out))
}

// ---------------------------------------------------------------------------------------------------------------------
// Pixels

/// `new SkiaPixelBuffer(bmp, true)`: the straight pixels of the premultiplied bitmap.
pub(crate) fn lock(image: &RgbaImage) -> Vec<Px> {
    image.as_raw().chunks_exact(4).map(|c| skia_round_trip([c[0], c[1], c[2], c[3]])).collect()
}

/// `SkiaPixelBuffer.Unlock`: the pixels written back to a premultiplied bitmap.
pub(crate) fn unlock(w: u32, h: u32, px: Vec<Px>) -> RgbaImage {
    RgbaImage::from_raw(w, h, px.into_iter().flat_map(skia_round_trip).collect()).expect("pixel count matches the size")
}



/// `SkiaImageHelpers.CreateBitmap(width, height)`: a transparent canvas (at least 1 x 1).
fn canvas(w: i32, h: i32) -> Pixmap {
    crate::check_size(w as i64, h as i64);
    Pixmap::new(w.max(1) as u32, h.max(1) as u32).expect("non-empty size")
}

/// `ImageColorMatrix.Apply` of a GDI+ style matrix given by its Skia 4 x 5 form (`CreateFilter`'s transpose).
fn color_matrix(image: &RgbaImage, m: &[f32; 20]) -> RgbaImage {
    let read = RgbaImage::from_raw(image.width(), image.height(), lock(image).into_flattened()).expect("same size");
    skia::color_matrix(&read, m)
}

/// `SkiaColorMatrixManager.Mask(opacity, color)`: every pixel the color, its alpha scaled by the color's alpha and
/// `opacity`.
fn mask_matrix(opacity: f32, color: Px) -> [f32; 20] {
    let remap = |v: u8| v as f32 / 255.0;
    let a = color[3] as f32 / 255.0 * opacity;
    [0.0, 0.0, 0.0, 0.0, remap(color[0]), 0.0, 0.0, 0.0, 0.0, remap(color[1]), 0.0, 0.0, 0.0, 0.0, remap(color[2]), 0.0, 0.0, 0.0, a, 0.0]
}

// ---------------------------------------------------------------------------------------------------------------------
// Blur (`SkiaImageHelpers.BoxBlur`)

/// `Blur.Apply`: `SkiaImageHelpers.BoxBlur(bmp, Radius)`.
fn blur(effect: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let mut px = lock(&image);
    box_blur(&mut px, w as usize, h as usize, effect.int("Radius"));
    unlock(w, h, px)
}

/// `SkiaImageHelpers.BoxBlur(bmp, range)`: a box of `range` (made odd) run horizontally and vertically twice, on
/// straight channels; pixels outside the image don't count.
fn box_blur(px: &mut [Px], w: usize, h: usize, range: i32) {
    if range <= 1 || w == 0 || h == 0 {
        return;
    }
    let range = if range % 2 == 0 { range + 1 } else { range };
    // A box wider than the image already covers every pixel of a line, so a larger one gives the same pixels; this
    // keeps a huge radius from running for ages.
    let half = ((range / 2) as i64).min(w.max(h) as i64);
    for _ in 0..2 {
        box_blur_horizontal(px, w, h, half);
        box_blur_vertical(px, w, h, half);
    }
}

/// One running-sum box pass over `len` pixels read and written through `at`.
fn box_blur_line(len: usize, half: i64, get: impl Fn(usize) -> Px, out: &mut [Px]) {
    let mut hits = 0i32;
    let mut sum = [0i32; 4];
    for x in -half..len as i64 {
        let old = x - half - 1;
        if old >= 0 {
            let c = get(old as usize);
            for i in 0..4 {
                sum[i] -= c[i] as i32;
            }
            hits -= 1;
        }
        let new = x + half;
        if new < len as i64 {
            let c = get(new as usize);
            for i in 0..4 {
                sum[i] += c[i] as i32;
            }
            hits += 1;
        }
        if x >= 0 {
            out[x as usize] = std::array::from_fn(|i| (sum[i] / hits) as u8);
        }
    }
}

/// `BoxBlurHorizontal`.
fn box_blur_horizontal(px: &mut [Px], w: usize, h: usize, half: i64) {
    let mut line = vec![TRANSPARENT; w];
    for y in 0..h {
        let row = &mut px[y * w..(y + 1) * w];
        box_blur_line(w, half, |x| row[x], &mut line);
        row.copy_from_slice(&line);
    }
}

/// `BoxBlurVertical`.
fn box_blur_vertical(px: &mut [Px], w: usize, h: usize, half: i64) {
    let mut line = vec![TRANSPARENT; h];
    for x in 0..w {
        box_blur_line(h, half, |y| px[y * w + x], &mut line);
        for (y, c) in line.iter().enumerate() {
            px[y * w + x] = *c;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// ColorDepth

/// `SkiaImageHelpers.ColorDepth`: each color channel snapped to one of `2 ^ bits` levels.
fn color_depth(image: &RgbaImage, bits: i32) -> RgbaImage {
    if !(1..=8).contains(&bits) {
        return image.clone();
    }
    let colors = 2f64.powi(bits);
    let interval = 255.0 / (colors - 1.0);
    let table: Vec<u8> = (0..256).map(|c| ((c as f64 / interval).round_ties_even() * interval).round_ties_even() as u8).collect();
    let mut px = lock(image);
    for p in &mut px {
        for c in 0..3 {
            p[c] = table[p[c] as usize];
        }
    }
    unlock(image.width(), image.height(), px)
}

// ---------------------------------------------------------------------------------------------------------------------
// Convolution (`ConvolutionMatrix`, `SkiaConvolutionMatrixManager`)

/// A `ConvolutionMatrix`: `h` rows of `w` weights, an offset added to every channel, and whether alpha is convolved.
struct Kernel {
    w: usize,
    h: usize,
    m: Vec<f64>,
    offset: u8,
    consider_alpha: bool,
}

impl Kernel {
    fn new(h: usize, w: usize) -> Self {
        Self { w, h, m: vec![0.0; w * h], offset: 0, consider_alpha: false }
    }

    fn set(&mut self, y: usize, x: usize, v: f64) {
        self.m[y * self.w + x] = v;
    }

    /// `SkiaConvolutionMatrixManager.Smooth(weight)`.
    fn smooth(weight: i32) -> Self {
        let mut k = Self::new(3, 3);
        let factor = weight as f64 + 8.0;
        k.m.fill(1.0 / factor);
        k.set(1, 1, weight as f64 / factor);
        k
    }

    /// `SkiaConvolutionMatrixManager.MeanRemoval(weight)`.
    fn mean_removal(weight: i32) -> Self {
        let mut k = Self::new(3, 3);
        let factor = weight as f64 - 8.0;
        k.m.fill(-1.0 / factor);
        k.set(1, 1, weight as f64 / factor);
        k
    }

    /// `SkiaConvolutionMatrixManager.Sharpen(weight)`.
    fn sharpen(weight: i32) -> Self {
        let mut k = Self::new(3, 3);
        let factor = weight as f64 - 8.0;
        k.set(1, 1, weight as f64 / factor);
        for (y, x) in [(1, 0), (0, 1), (2, 1), (1, 2)] {
            k.set(y, x, -2.0 / factor);
        }
        k
    }

    /// `SkiaConvolutionMatrixManager.Emboss()`.
    fn emboss() -> Self {
        let mut k = Self::new(3, 3);
        k.m.fill(-1.0);
        k.set(1, 1, 4.0);
        for (y, x) in [(1, 0), (0, 1), (2, 1), (1, 2)] {
            k.set(y, x, 0.0);
        }
        k.offset = 127;
        k
    }

    /// `SkiaConvolutionMatrixManager.EdgeDetect()`.
    fn edge_detect() -> Self {
        let mut k = Self::new(3, 3);
        for x in 0..3 {
            k.set(0, x, -1.0);
            k.set(2, x, 1.0);
        }
        k.offset = 127;
        k
    }

    /// `SkiaConvolutionMatrixManager.GaussianBlur(height, width, sigma)`: normalized, alpha convolved.
    fn gaussian(h: usize, w: usize, sigma: f64) -> Self {
        fn gaussian_function(x: f64, sigma: f64) -> f64 {
            let left = 1.0 / ((2.0 * std::f64::consts::PI).sqrt() * sigma);
            let right = ((-x * x) / (2.0 * sigma.powi(2))).exp();
            left * right
        }
        let mut k = Self::new(h, w);
        k.consider_alpha = true;
        let mid_x = (w as f64 - 1.0) / 2.0;
        let mid_y = (h as f64 - 1.0) / 2.0;
        let mut sum = 0.0;
        for y in 0..h {
            for x in 0..w {
                let v = gaussian_function(x as f64 - mid_x, sigma) * gaussian_function(y as f64 - mid_y, sigma);
                k.set(y, x, v);
                sum += v;
            }
        }
        for v in &mut k.m {
            *v /= sum;
        }
        k
    }
}

/// `SkiaConvolutionMatrixManager.Apply(kernel, bmp)`: edge pixels repeated, straight channels, the offset added,
/// clamped and truncated; alpha kept unless the kernel convolves it.
fn convolve(image: &RgbaImage, k: &Kernel) -> RgbaImage {
    let (w, h) = (image.width() as usize, image.height() as usize);
    if w == 0 || h == 0 {
        return image.clone();
    }
    let src = lock(image);
    let origin_x = (k.w as i64 - 1) / 2;
    let origin_y = (k.h as i64 - 1) / 2;
    let offset = k.offset as f64;
    let px = par_rows(w, h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let (mut r, mut g, mut b, mut a) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for fy in 0..k.h {
                let oy = (y as i64 + fy as i64 - origin_y).clamp(0, h as i64 - 1) as usize;
                for fx in 0..k.w {
                    let ox = (x as i64 + fx as i64 - origin_x).clamp(0, w as i64 - 1) as usize;
                    let c = src[oy * w + ox];
                    let kv = k.m[fy * k.w + fx];
                    r += kv * c[0] as f64;
                    g += kv * c[1] as f64;
                    b += kv * c[2] as f64;
                    if k.consider_alpha {
                        a += kv * c[3] as f64;
                    }
                }
            }
            let ch = |v: f64| (v + offset).clamp(0.0, 255.0) as u8;
            let alpha = if k.consider_alpha { ch(a) } else { src[y * w + x][3] };
            *out = [ch(r), ch(g), ch(b), alpha];
        }
    });
    unlock(w as u32, h as u32, px)
}

/// `MatrixConvolution.Apply`: the nine weights divided by `Factor`, plus `Offset`.
fn matrix_convolution(effect: &PresetEffect, image: &RgbaImage) -> RgbaImage {
    // `Factor` is a double in C#; read it unrounded.
    let factor = effect.raw("Factor").and_then(|v| v.as_f64()).unwrap_or_else(|| effect.float("Factor") as f64);
    let mut k = Kernel::new(3, 3);
    for y in 0..3 {
        for x in 0..3 {
            k.set(y, x, effect.int(&format!("X{x}Y{y}")) as f64 / factor);
        }
    }
    k.offset = effect.int("Offset").clamp(0, 255) as u8;
    convolve(image, &k)
}

/// `SkiaImageHelpers.GaussianBlur(bmp, radius)`: a horizontal then a vertical Gaussian kernel of `2 radius + 1`,
/// sigma `radius / 3`.
fn gaussian_blur(image: &RgbaImage, radius: i32) -> RgbaImage {
    // The two kernels hold `2 radius + 1` doubles each; a radius too large for memory fails the effect.
    crate::check_size(radius.max(0) as i64 * 2 + 1, 4);
    let size = (radius.max(0) * 2 + 1) as usize;
    let sigma = radius as f64 / 3.0;
    let horizontal = Kernel::gaussian(1, size, sigma);
    let mut vertical = Kernel::new(size, 1);
    vertical.consider_alpha = horizontal.consider_alpha;
    for i in 0..size {
        vertical.set(i, 0, horizontal.m[i]);
    }
    let pass = convolve(image, &horizontal);
    convolve(&pass, &vertical)
}

// ---------------------------------------------------------------------------------------------------------------------
// Glow (`SkiaImageHelpers.AddGlow`)

fn glow(effect: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let gradient = effect.bool("UseGradient").then(|| effect.gradient("Gradient"));
    add_glow(&image, effect.int("Size"), effect.float("Strength"), color(effect, "Color"), effect.pair("Offset"), gradient.as_ref())
}

/// `SkiaImageHelpers.AddGlow`: the image box blurred on a canvas `size` larger on every side, turned into a mask of
/// `color` (or of the gradient), with the image drawn on top.
fn add_glow(
    image: &RgbaImage,
    size: i32,
    strength: f32,
    color: Px,
    offset: (i32, i32),
    gradient: Option<&Gradient>,
) -> RgbaImage {
    if size < 0 || strength < 0.1 {
        return image.clone();
    }
    let blurred = if size > 0 {
        let canvas = add_canvas(image, size);
        let (w, h) = canvas.dimensions();
        let mut px = lock(&canvas);
        box_blur(&mut px, w as usize, h as usize, size);
        unlock(w, h, px)
    } else {
        image.clone()
    };
    let mask = match gradient {
        Some(g) if !g.stops.is_empty() => create_gradient_mask(&blurred, g, strength),
        _ => color_matrix(&blurred, &mask_matrix(strength, color)),
    };
    let (ox, oy) = offset;
    let mut result = canvas(mask.width() as i32 + ox.abs(), mask.height() as i32 + oy.abs());
    skia::draw_bitmap(&mut result, &mask, ox.max(0), oy.max(0));
    skia::draw_bitmap(&mut result, image, size.max(-ox + size), size.max(-oy + size));
    from_pixmap(&result)
}

/// `SkiaImageHelpers.AddCanvas(img, margin)`: the image on a transparent canvas `margin` larger on every side.
fn add_canvas(image: &RgbaImage, margin: i32) -> RgbaImage {
    crate::check_size(image.width() as i64 + margin as i64 * 2, image.height() as i64 + margin as i64 * 2);
    let (w, h) = (image.width() as i32 + margin * 2, image.height() as i32 + margin * 2);
    let mut out = RgbaImage::new(w.max(1) as u32, h.max(1) as u32);
    for (x, y, p) in image.enumerate_pixels() {
        let (dx, dy) = (x as i32 + margin, y as i32 + margin);
        if dx >= 0 && dy >= 0 && dx < w && dy < h {
            out.put_pixel(dx as u32, dy as u32, *p);
        }
    }
    out
}

/// `SkiaImageHelpers.CreateGradientMask`: the gradient over the image's size, its alpha scaled by the image's alpha
/// and `opacity`.
fn create_gradient_mask(image: &RgbaImage, gradient: &Gradient, opacity: f32) -> RgbaImage {
    let (w, h) = image.dimensions();
    if opacity <= 0.0 {
        return RgbaImage::new(w, h);
    }
    let mut mask = canvas(w as i32, h as i32);
    draw_gradient(&mut mask, gradient);
    let mask = from_pixmap(&mask);
    let src = lock(image);
    let mut px = lock(&mask);
    for (m, s) in px.iter_mut().zip(&src) {
        m[3] = (s[3] as f32 * (m[3] as f32 / 255.0) * opacity).min(255.0) as u8;
    }
    unlock(w, h, px)
}

/// `GradientInfo.DrawSkia`: the gradient (`SkiaDrawing.Gradient` of the sorted stops) over the whole bitmap.
fn draw_gradient(target: &mut Pixmap, gradient: &Gradient) {
    let mut stops = gradient.stops.clone();
    // `OrderBy` is stable.
    stops.sort_by(|a, b| a.location.partial_cmp(&b.location).unwrap_or(std::cmp::Ordering::Equal));
    let (w, h) = (target.width() as f32, target.height() as f32);
    let mut paint = Paint { anti_alias: true, ..Default::default() };
    match stops.len() {
        0 => paint.set_color(tiny_skia::Color::TRANSPARENT),
        1 => paint.set_color(skia::color(stop_px(&stops[0]))),
        _ => {
            let (mut start, end) = match gradient.mode {
                GradientMode::Horizontal => ((0.0, 0.0), (w, 0.0)),
                GradientMode::Vertical => ((0.0, 0.0), (0.0, h)),
                GradientMode::BackwardDiagonal => ((0.0, 0.0), (0.0, h)),
                GradientMode::ForwardDiagonal => ((0.0, 0.0), (w, h)),
            };
            if gradient.mode == GradientMode::BackwardDiagonal {
                start = (w, 0.0);
            }
            let stops = stops.iter().map(|s| tiny_skia::GradientStop::new(s.location / 100.0, skia::color(stop_px(s)))).collect();
            match tiny_skia::LinearGradient::new(
                tiny_skia::Point::from_xy(start.0, start.1),
                tiny_skia::Point::from_xy(end.0, end.1),
                stops,
                tiny_skia::SpreadMode::Pad,
                Transform::identity(),
            ) {
                Some(shader) => paint.shader = shader,
                None => return,
            }
        }
    }
    if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, w, h) {
        target.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Outline (`SkiaImageHelpers.Outline`, `MakeOutline`)

/// `SkiaImageHelpers.Outline`: a ring of `color` from `padding` to `padding + size + 1` pixels around the opaque
/// pixels, alone or drawn over the image.
fn outline(image: &RgbaImage, size: i32, color: Px, padding: i32, outline_only: bool) -> RgbaImage {
    let ring = make_outline(image, padding, padding + size + 1, color);
    if outline_only {
        return ring;
    }
    let mut result = to_pixmap(image);
    skia::draw_bitmap(&mut result, &ring, 0, 0);
    from_pixmap(&result)
}

/// `SkiaImageHelpers.MakeOutline`: each pixel's distance to the nearest fully opaque pixel (`DistanceToThreshold`,
/// which looks no further than `max_radius`), kept between the radii with a one-pixel fade at each end. The color's
/// alpha is not used, as in C#.
fn make_outline(image: &RgbaImage, min_radius: i32, max_radius: i32, color: Px) -> RgbaImage {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let src = lock(image);
    let cap = max_radius as i64 * max_radius as i64 + 1;
    let d2 = squared_distance_to_opaque(&src, w, h);
    let mut px = vec![TRANSPARENT; w * h];
    for (out, &d) in px.iter_mut().zip(&d2) {
        let dist = (d.min(cap) as f64).sqrt() as f32;
        if dist > min_radius as f32 && dist < max_radius as f32 {
            let alpha = if dist - (min_radius as f32) < 1.0 {
                (255.0 * (dist - min_radius as f32)) as u8
            } else if max_radius as f32 - dist < 1.0 {
                (255.0 * (max_radius as f32 - dist)) as u8
            } else {
                255
            };
            *out = [color[0], color[1], color[2], alpha];
        }
    }
    unlock(w as u32, h as u32, px)
}

/// The exact squared distance from each pixel to the nearest pixel of alpha 255 (Felzenszwalb's distance
/// transform), `i64::MAX` when there is none. `DistanceToThreshold` scans a square of `radius` instead, which gives
/// the same value whenever that is at most `radius` squared, and its cap of `radius^2 + 1` otherwise.
fn squared_distance_to_opaque(px: &[Px], w: usize, h: usize) -> Vec<i64> {
    const BIG: f64 = 1e15;
    let n = w.max(h);
    let mut f = vec![0.0f64; n];
    let mut d = vec![0.0f64; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut grid: Vec<f64> = px.iter().map(|c| if c[3] == 255 { 0.0 } else { BIG }).collect();
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        distance_1d(&f[..h], &mut d[..h], &mut v, &mut z);
        for y in 0..h {
            grid[y * w + x] = d[y];
        }
    }
    for y in 0..h {
        f[..w].copy_from_slice(&grid[y * w..(y + 1) * w]);
        distance_1d(&f[..w], &mut d[..w], &mut v, &mut z);
        grid[y * w..(y + 1) * w].copy_from_slice(&d[..w]);
    }
    grid.into_iter().map(|g| if g >= BIG / 2.0 { i64::MAX } else { g.round() as i64 }).collect()
}

/// The one-dimensional squared distance transform of `f` (the lower envelope of parabolas).
fn distance_1d(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    let sq = |q: usize| (q * q) as f64;
    for q in 1..n {
        let mut s = ((f[q] + sq(q)) - (f[v[k]] + sq(v[k]))) / (2.0 * q as f64 - 2.0 * v[k] as f64);
        while s <= z[k] {
            k -= 1;
            s = ((f[q] + sq(q)) - (f[v[k]] + sq(v[k]))) / (2.0 * q as f64 - 2.0 * v[k] as f64);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for (q, out) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let dq = q as f64 - v[k] as f64;
        *out = dq * dq + f[v[k]];
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Pixelate (`SkiaImageHelpers.Pixelate`)

/// `SkiaImageHelpers.Pixelate(bmp, pixelSize, borderSize, borderColor)`: alpha-weighted block averages, then a grid
/// of `borderColor` squares tiled over the image.
fn pixelate(image: &RgbaImage, size: i32, border_size: i32, border_color: Px) -> RgbaImage {
    let (w, h) = (image.width() as usize, image.height() as usize);
    if size <= 1 {
        return image.clone();
    }
    let ps = size as usize;
    let mut px = lock(image);
    for y in (0..h).step_by(ps) {
        for x in (0..w).step_by(ps) {
            let x_limit = (x + ps).min(w);
            let y_limit = (y + ps).min(h);
            let count = ((x_limit - x) * (y_limit - y)) as f32;
            let (mut r, mut g, mut b, mut a, mut weighted) = (0f32, 0f32, 0f32, 0f32, 0f32);
            for y2 in y..y_limit {
                for x2 in x..x_limit {
                    let c = px[y2 * w + x2];
                    let weight = c[3] as f32 / 255.0;
                    r += c[0] as f32 * weight;
                    g += c[1] as f32 * weight;
                    b += c[2] as f32 * weight;
                    a += c[3] as f32 * weight;
                    weighted += weight;
                }
            }
            // `(byte)(x / 0f)` is NaN cast to 0 in .NET, as in Rust.
            let average = [(r / weighted) as u8, (g / weighted) as u8, (b / weighted) as u8, (a / count) as u8];
            for y2 in y..y_limit {
                px[y2 * w..y2 * w + x_limit][x..].fill(average);
            }
        }
    }
    let pixelated = unlock(w as u32, h as u32, px);
    if border_size <= 0 || border_color[3] == 0 {
        return pixelated;
    }
    // A pixelSize square texture with the border stroked inside it (`DrawRectangleProper`), tiled from the origin
    // (`SkiaDrawing.Texture`: repeat, nearest).
    let mut texture = canvas(size, size);
    let bs = border_size as f32;
    let inset = bs / 2.0;
    let side = (size as f32 - bs).max(0.0);
    if side > 0.0 {
        // Skia strokes a rectangle with round joins as `SkStroke::strokeRect` does: the rectangle grown by half the
        // width with corners of that radius, less the rectangle shrunk by it when the width is below its sides.
        let mut pb = PathBuilder::new();
        skia::push_round_rect(&mut pb, 0.0, 0.0, side + bs, side + bs, inset);
        if bs < side {
            if let Some(inner) = tiny_skia::Rect::from_xywh(bs, bs, side - bs, side - bs) {
                pb.push_rect(inner);
            }
        }
        if let Some(path) = pb.finish() {
            texture.fill_path(&path, &skia::paint(border_color), FillRule::EvenOdd, Transform::identity(), None);
        }
    }
    // An empty square draws nothing (its stroke has no length).
    let mut result = to_pixmap(&pixelated);
    let mut tiled = Paint { anti_alias: true, ..Default::default() };
    tiled.shader = tiny_skia::Pattern::new(texture.as_ref(), tiny_skia::SpreadMode::Repeat, tiny_skia::FilterQuality::Nearest, 1.0, Transform::identity());
    if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
        result.fill_rect(rect, &tiled, Transform::identity(), None);
    }
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// RGBSplit

/// `RGBSplit.Apply`: each channel taken from a shifted pixel (edges repeated) and multiplied by that pixel's alpha;
/// alpha the mean of the three.
fn rgb_split(image: &RgbaImage, red: (i32, i32), green: (i32, i32), blue: (i32, i32)) -> RgbaImage {
    let (w, h) = (image.width() as i32, image.height() as i32);
    if w == 0 || h == 0 {
        return image.clone();
    }
    let src = lock(image);
    let at = |x: i32, y: i32, o: (i32, i32)| src[((y - o.1).clamp(0, h - 1) * w + (x - o.0).clamp(0, w - 1)) as usize];
    let px = par_rows(w as usize, h as usize, |y, row| {
        let y = y as i32;
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            let (r, g, b) = (at(x, y, red), at(x, y, green), at(x, y, blue));
            *out = [
                (r[0] as u32 * r[3] as u32 / 255) as u8,
                (g[1] as u32 * g[3] as u32 / 255) as u8,
                (b[2] as u32 * b[3] as u32 / 255) as u8,
                ((r[3] as u32 + g[3] as u32 + b[3] as u32) / 3) as u8,
            ];
        }
    });
    unlock(w as u32, h as u32, px)
}

// ---------------------------------------------------------------------------------------------------------------------
// Reflection (`SkiaImageHelpers.DrawReflection`)

/// `SkiaImageHelpers.DrawReflection`: the image with its fading mirror image below it.
fn draw_reflection(image: &RgbaImage, percentage: i32, max_alpha: i32, min_alpha: i32, offset: i32, skew: bool, skew_size: i32) -> RgbaImage {
    let mut reflection = add_reflection(image, percentage, max_alpha, min_alpha);
    if skew {
        reflection = add_skew(&reflection, skew_size, 0);
    }
    let h = image.height() as i32;
    let mut result = canvas(reflection.width() as i32, h + reflection.height() as i32 + offset);
    skia::draw_bitmap(&mut result, image, 0, 0);
    skia::draw_bitmap(&mut result, &reflection, 0, h + offset);
    from_pixmap(&result)
}

/// `SkiaImageHelpers.AddReflection`: the bottom `percentage` of the image flipped, its alpha fading from `max_alpha`
/// to `min_alpha`.
fn add_reflection(image: &RgbaImage, percentage: i32, max_alpha: i32, min_alpha: i32) -> RgbaImage {
    let (w, h) = (image.width(), image.height());
    let height = ((h as i32 * percentage.clamp(1, 100)) as f32 / 100.0) as i32;
    let height = height.max(1) as u32;
    // `Translate(0, h)`, `Scale(1, -1)`: row y shows source row h - 1 - y.
    let flipped = RgbaImage::from_fn(w, height, |x, y| {
        let sy = h as i64 - 1 - y as i64;
        if sy >= 0 && sy < h as i64 { *image.get_pixel(x, sy as u32) } else { image::Rgba(TRANSPARENT) }
    });
    let mut px = lock(&flipped);
    let span = (height as i32 - 1).max(1) as f32;
    for y in 0..height as usize {
        let alpha = (max_alpha as f32 - ((max_alpha - min_alpha) * y as i32) as f32 / span) as i32;
        let alpha = alpha.clamp(0, 255) as u8;
        for p in &mut px[y * w as usize..(y + 1) * w as usize] {
            p[3] = p[3].min(alpha);
        }
    }
    unlock(w, height, px)
}

/// `SkiaImageHelpers.AddSkew(img, x, y)`: the image drawn into a parallelogram (`SkiaDrawing.DrawImage` with three
/// points), nearest sampling, no antialiasing.
fn add_skew(image: &RgbaImage, x: i32, y: i32) -> RgbaImage {
    let (w, h) = (image.width() as i32, image.height() as i32);
    // In i64 first, as `manipulations::add_skew` does: `w + x.abs()` wraps for a Skew size near `i32::MAX`, and
    // Reflection's Skew size has no limit.
    crate::check_size(w as i64 + (x as i64).abs(), h as i64 + (y as i64).abs());
    let mut result = canvas(w + x.abs(), h + y.abs());
    let (start_x, start_y) = (-x.min(0), -y.min(0));
    let (end_x, end_y) = (x.max(0), y.max(0));
    let p = [(start_x, start_y), (start_x + w - 1, end_y), (end_x, start_y + h - 1)];
    let (wf, hf) = (w as f32, h as f32);
    let transform = Transform::from_row(
        (p[1].0 - p[0].0) as f32 / wf,
        (p[1].1 - p[0].1) as f32 / wf,
        (p[2].0 - p[0].0) as f32 / hf,
        (p[2].1 - p[0].1) as f32 / hf,
        p[0].0 as f32,
        p[0].1 as f32,
    );
    // The parallelogram's pixels (non-antialiased), each sampled at its center through the inverse matrix as Skia
    // computes it (`SkMatrix::invert`: double determinant, float results), nearest pixel, edges clamped.
    let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, wf, hf) else { return from_pixmap(&result) };
    let mut mask = tiny_skia::Mask::new(result.width(), result.height()).expect("non-empty size");
    mask.fill_path(&PathBuilder::from_rect(rect), FillRule::Winding, false, transform);
    let (sx, ky, kx, sy, tx, ty) = (transform.sx as f64, transform.ky as f64, transform.kx as f64, transform.sy as f64, transform.tx as f64, transform.ty as f64);
    let det = sx * sy - kx * ky;
    if det == 0.0 {
        return from_pixmap(&result);
    }
    let inv_det = 1.0 / det;
    let inv = [
        (sy * inv_det) as f32,
        (-kx * inv_det) as f32,
        ((kx * ty - sy * tx) * inv_det) as f32,
        (-ky * inv_det) as f32,
        (sx * inv_det) as f32,
        ((ky * tx - sx * ty) * inv_det) as f32,
    ];
    let src = lock(image);
    let rw = result.width() as usize;
    for (i, out) in result.pixels_mut().iter_mut().enumerate() {
        if mask.data()[i] == 0 {
            continue;
        }
        let (px, py) = ((i % rw) as f32 + 0.5, (i / rw) as f32 + 0.5);
        // Skia biases nearest sampling down by one 16.16 step, so an exact pixel boundary picks the pixel above
        // (`SkBitmapProcStateAutoMapper`).
        let nearest = |v: f32, len: i32| ((v as f64 - 1.0 / 65536.0).floor() as f32).clamp(0.0, (len - 1) as f32) as usize;
        let u = nearest(inv[0] * px + inv[1] * py + inv[2], w);
        let v = nearest(inv[3] * px + inv[4] * py + inv[5], h);
        let c = src[v * w as usize + u];
        *out = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    }
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// Shadow (`SkiaImageHelpers.AddShadow`)

/// `SkiaImageHelpers.AddShadow`: a mask of `color` box blurred by `size` and darkened, with the image on top.
fn add_shadow(
    image: &RgbaImage,
    opacity: f32,
    size: i32,
    darkness: f32,
    color: Px,
    offset: (i32, i32),
    auto_resize: bool,
) -> RgbaImage {
    let (w, h) = (image.width() as i32, image.height() as i32);
    let mask = color_matrix(image, &mask_matrix(opacity, color));
    let mut shadow = add_canvas(&mask, size);
    let (sw, sh) = shadow.dimensions();
    if size > 0 {
        let mut px = lock(&shadow);
        box_blur(&mut px, sw as usize, sh as usize, size);
        shadow = unlock(sw, sh, px);
    }
    if darkness > 1.0 {
        let m = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, darkness, 0.0];
        shadow = color_matrix(&shadow, &m);
    }
    let (ox, oy) = offset;
    let result = if auto_resize {
        let mut result = canvas(sw as i32 + ox.abs(), sh as i32 + oy.abs());
        skia::draw_bitmap(&mut result, &shadow, ox.max(0), oy.max(0));
        skia::draw_bitmap(&mut result, image, size.max(-ox + size), size.max(-oy + size));
        result
    } else {
        let mut result = canvas(w, h);
        skia::draw_bitmap(&mut result, &shadow, -size + ox, -size + oy);
        skia::draw_bitmap(&mut result, image, 0, 0);
        result
    };
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// Slice (`SkiaImageHelpers.Slice`)

/// `Slice.Apply`: rows cut into strips of random height, each shifted left or right by a random amount. C# draws
/// from one shared, unseeded `Random`, so the strips differ from run to run there as here.
fn slice(effect: &PresetEffect, image: &RgbaImage) -> RgbaImage {
    let (min_h, max_h) = (effect.int("MinSliceHeight"), effect.int("MaxSliceHeight"));
    let (min_s, max_s) = (effect.int("MinSliceShift"), effect.int("MaxSliceShift"));
    slice_with(image, min_h.min(max_h), min_h.max(max_h), min_s.min(max_s), min_s.max(max_s), &mut DotNetRandom::shared())
}

fn slice_with(image: &RgbaImage, min_height: i32, max_height: i32, min_shift: i32, max_shift: i32, rng: &mut DotNetRandom) -> RgbaImage {
    let (w, h) = (image.width() as i32, image.height() as i32);
    let mut out = RgbaImage::new(image.width(), image.height());
    let mut y = 0;
    while y < h {
        let height = next_inclusive(rng, min_height, max_height);
        let shift = if next_inclusive(rng, 0, 1) == 0 {
            next_inclusive(rng, -max_shift, -min_shift)
        } else {
            next_inclusive(rng, min_shift, max_shift)
        };
        // `DrawImage(bmp, destRect, sourceRect)` at the same size: the strip copied, cut at the image's edges.
        for sy in y..(y + height).min(h) {
            for sx in 0..w {
                let dx = sx + shift;
                if dx >= 0 && dx < w {
                    out.put_pixel(dx as u32, sy as u32, *image.get_pixel(sx as u32, sy as u32));
                }
            }
        }
        y += height;
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// TornEdge and WaveEdge (`SkiaImageHelpers.TornEdges`, `WavyEdges`)

/// `canvas.FillPolygon` / `FillClosedCurve` with `SkiaDrawing.Texture(bmp)`: the image cut to the shape, antialiased.
fn fill_with_image(image: &RgbaImage, path: Option<tiny_skia::Path>) -> RgbaImage {
    let mut result = canvas(image.width() as i32, image.height() as i32);
    let Some(path) = path else { return from_pixmap(&result) };
    let src = to_pixmap(image);
    let paint = Paint {
        shader: tiny_skia::Pattern::new(src.as_ref(), tiny_skia::SpreadMode::Repeat, tiny_skia::FilterQuality::Nearest, 1.0, Transform::identity()),
        anti_alias: true,
        ..Default::default()
    };
    result.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    from_pixmap(&result)
}

/// `SkiaDrawing.FillPolygon`'s path.
fn polygon_path(points: &[(i32, i32)]) -> Option<tiny_skia::Path> {
    let (first, rest) = points.split_first()?;
    let mut pb = PathBuilder::new();
    pb.move_to(first.0 as f32, first.1 as f32);
    for p in rest {
        pb.line_to(p.0 as f32, p.1 as f32);
    }
    pb.close();
    pb.finish()
}

/// `SkiaDrawing.FillClosedCurve`'s path: a closed cardinal spline (tension 0.5) as cubics.
fn closed_curve_path(points: &[(i32, i32)]) -> Option<tiny_skia::Path> {
    if points.len() < 3 {
        return polygon_path(points);
    }
    let n = points.len();
    let p = |i: usize| (points[i % n].0 as f32, points[i % n].1 as f32);
    let mut pb = PathBuilder::new();
    pb.move_to(p(0).0, p(0).1);
    for i in 0..n {
        let prev = p(i + n - 1);
        let cur = p(i);
        let next = p(i + 1);
        let after = p(i + 2);
        pb.cubic_to(
            cur.0 + (next.0 - prev.0) / 6.0,
            cur.1 + (next.1 - prev.1) / 6.0,
            next.0 - (after.0 - cur.0) / 6.0,
            next.1 - (after.1 - cur.1) / 6.0,
            next.0,
            next.1,
        );
    }
    pb.close();
    pb.finish()
}

/// `TornEdge.Apply`: `SkiaImageHelpers.TornEdges(bmp, Depth, Range, Sides, CurvedEdges, random: true)`. The points
/// come from C#'s shared, unseeded `Random`, so the edge differs from run to run there as here.
fn torn_edges(image: &RgbaImage, depth: i32, range: i32, sides: i64, curved: bool) -> RgbaImage {
    torn_edges_with(image, depth, range, sides, curved, &mut DotNetRandom::shared())
}

fn torn_edges_with(image: &RgbaImage, depth: i32, range: i32, sides: i64, curved: bool, rng: &mut DotNetRandom) -> RgbaImage {
    if depth < 1 || range < 1 || sides == 0 {
        return image.clone();
    }
    let (w, h) = (image.width() as i32, image.height() as i32);
    let horizontal_count = w / range;
    let vertical_count = h / range;
    if horizontal_count < 2 && vertical_count < 2 {
        return image.clone();
    }
    let has = |side: i64| sides & side != 0;
    let mut points: Vec<(i32, i32)> = Vec::new();

    if has(TOP) && horizontal_count > 1 {
        let start_x = if has(LEFT) && vertical_count > 1 { depth } else { 0 };
        let end_x = if has(RIGHT) && vertical_count > 1 { w - depth } else { w };
        let mut x = start_x;
        while x < end_x {
            points.push((x, next_inclusive(rng, 0, depth)));
            x += range;
        }
    } else {
        points.push((0, 0));
        points.push((w, 0));
    }

    if has(RIGHT) && vertical_count > 1 {
        let start_y = if has(TOP) && horizontal_count > 1 { depth } else { 0 };
        let end_y = if has(BOTTOM) && horizontal_count > 1 { h - depth } else { h };
        let mut y = start_y;
        while y < end_y {
            points.push((w - depth + next_inclusive(rng, 0, depth), y));
            y += range;
        }
    } else {
        points.push((w, 0));
        points.push((w, h));
    }

    if has(BOTTOM) && horizontal_count > 1 {
        let start_x = if has(RIGHT) && vertical_count > 1 { w - depth } else { w };
        let end_x = if has(LEFT) && vertical_count > 1 { depth } else { 0 };
        let mut x = start_x;
        while x >= end_x {
            points.push((x, h - depth + next_inclusive(rng, 0, depth)));
            x = (x / range - 1) * range;
        }
    } else {
        points.push((w, h));
        points.push((0, h));
    }

    if has(LEFT) && vertical_count > 1 {
        let start_y = if has(BOTTOM) && horizontal_count > 1 { h - depth } else { h };
        let end_y = if has(TOP) && horizontal_count > 1 { depth } else { 0 };
        let mut y = start_y;
        while y >= end_y {
            points.push((next_inclusive(rng, 0, depth), y));
            y = (y / range - 1) * range;
        }
    } else {
        points.push((0, h));
        points.push((0, 0));
    }

    // `points.Distinct()`: first occurrences, in order.
    let mut distinct: Vec<(i32, i32)> = Vec::with_capacity(points.len());
    let mut seen = std::collections::HashSet::new();
    for p in points {
        if seen.insert(p) {
            distinct.push(p);
        }
    }
    let path = if curved { closed_curve_path(&distinct) } else { polygon_path(&distinct) };
    fill_with_image(image, path)
}

/// `SkiaImageHelpers.WavyEdges(bmp, Depth, Range, Sides)`: the image cut along cosine waves on the chosen sides.
fn wavy_edges(image: &RgbaImage, depth: i32, range: i32, sides: i64) -> RgbaImage {
    if depth < 1 || range < 1 || sides == 0 {
        return image.clone();
    }
    // A depth near `i32::MAX` saturates the wave into a polygon the rasterizer can't fill.
    assert!(depth <= 1_000_000, "a wave depth of {depth} is too large");
    let (w, h) = (image.width() as i32, image.height() as i32);
    let has = |side: i64| sides & side != 0;
    let horizontal_count = 2.max((w / range + 1) / 2 * 2) - 1;
    let vertical_count = 2.max((h / range + 1) / 2 * 2) - 1;
    let horizontal_range = w / horizontal_count;
    let vertical_range = h / vertical_count;
    let step = 1.max(range / depth).min(10) as usize;
    // `(int)((1 - Math.Cos(t * Math.PI / max)) * depth / 2)`; a NaN (max 0) casts to 0 in .NET as in Rust.
    let wave = |t: i32, max: i32| ((1.0 - (t as f64 * std::f64::consts::PI / max as f64).cos()) * depth as f64 / 2.0) as i32;
    let mut points: Vec<(i32, i32)> = Vec::new();

    if has(TOP) {
        let start_x = if has(LEFT) { depth } else { 0 };
        let end_x = if has(RIGHT) { w - depth } else { w };
        for x in (start_x..end_x).step_by(step) {
            points.push((x, wave(x, horizontal_range)));
        }
        points.push((end_x, wave(end_x, horizontal_range)));
    } else {
        points.push((0, 0));
    }

    if has(RIGHT) {
        let start_y = if has(TOP) { depth } else { 0 };
        let end_y = if has(BOTTOM) { h - depth } else { h };
        for y in (start_y..end_y).step_by(step) {
            points.push((w - depth + wave(y, vertical_range), y));
        }
        points.push((w - depth + wave(end_y, vertical_range), end_y));
    } else {
        let last = points[points.len() - 1];
        points.push((w, last.1));
    }

    if has(BOTTOM) {
        let start_x = if has(RIGHT) { w - depth } else { w };
        let end_x = if has(LEFT) { depth } else { 0 };
        let mut x = start_x;
        while x >= end_x {
            points.push((x, h - depth + wave(x, horizontal_range)));
            x -= step as i32;
        }
        points.push((end_x, h - depth + wave(end_x, horizontal_range)));
    } else {
        let last = points[points.len() - 1];
        points.push((last.0, h));
    }

    if has(LEFT) {
        let start_y = if has(BOTTOM) { h - depth } else { h };
        let end_y = if has(TOP) { depth } else { 0 };
        let mut y = start_y;
        while y >= end_y {
            points.push((wave(y, vertical_range), y));
            y -= step as i32;
        }
        points.push((wave(end_y, vertical_range), end_y));
    } else {
        let last = points[points.len() - 1];
        points.push((0, last.1));
    }

    if !has(TOP) {
        let last = points[points.len() - 1];
        points[0] = (last.0, 0);
    }

    fill_with_image(image, polygon_path(&points))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, 90, 255]))
    }

    #[test]
    fn a_reflection_skew_too_large_for_an_image_fails_instead_of_wrapping() {
        let image = opaque(4, 4);
        for skew in [i32::MAX, i32::MIN] {
            let r = std::panic::catch_unwind(|| draw_reflection(&image, 20, 255, 0, 0, true, skew));
            let message = r.err().and_then(|e| e.downcast::<String>().ok()).map(|s| *s).unwrap_or_default();
            assert!(message.contains("too large"), "{skew}: {message}");
        }
    }

    #[test]
    fn distance_transform_matches_a_brute_force_scan() {
        let (w, h) = (23usize, 17usize);
        let px: Vec<Px> = (0..w * h).map(|i| if (i * 7919) % 13 == 0 { [0, 0, 0, 255] } else { TRANSPARENT }).collect();
        let d2 = squared_distance_to_opaque(&px, w, h);
        for y in 0..h {
            for x in 0..w {
                let mut best = i64::MAX;
                for ty in 0..h {
                    for tx in 0..w {
                        if px[ty * w + tx][3] == 255 {
                            let (dx, dy) = (tx as i64 - x as i64, ty as i64 - y as i64);
                            best = best.min(dx * dx + dy * dy);
                        }
                    }
                }
                assert_eq!(d2[y * w + x], best, "at {x}, {y}");
            }
        }
    }

    #[test]
    fn identity_kernel_keeps_the_image() {
        let src = opaque(9, 7);
        let mut k = Kernel::new(3, 3);
        k.set(1, 1, 1.0);
        assert_eq!(convolve(&src, &k), src);
    }

    #[test]
    fn box_blur_keeps_a_flat_image() {
        let src = RgbaImage::from_pixel(12, 9, image::Rgba([200, 100, 50, 255]));
        let (w, h) = src.dimensions();
        let mut px = lock(&src);
        box_blur(&mut px, w as usize, h as usize, 5);
        assert_eq!(unlock(w, h, px), src);
    }

    #[test]
    fn slice_keeps_the_size_and_shifts_whole_rows() {
        let src = opaque(40, 30);
        let out = slice_with(&src, 5, 10, 0, 0, &mut DotNetRandom::new(1));
        assert_eq!(out, src);
        let out = slice_with(&src, 5, 10, 3, 3, &mut DotNetRandom::new(1));
        assert_eq!(out.dimensions(), src.dimensions());
    }

    #[test]
    fn torn_and_wave_edges_cut_the_corners() {
        let src = opaque(120, 80);
        let torn = torn_edges_with(&src, 15, 20, TOP | BOTTOM | LEFT | RIGHT, true, &mut DotNetRandom::new(7));
        assert_eq!(torn.get_pixel(0, 0)[3], 0);
        assert_eq!(torn.get_pixel(60, 40)[3], 255);
        let wave = wavy_edges(&src, 15, 20, TOP | BOTTOM | LEFT | RIGHT);
        assert_eq!(wave.get_pixel(0, 0)[3], 0);
        assert_eq!(wave.get_pixel(60, 40).0, src.get_pixel(60, 40).0);
    }

    #[test]
    fn shadow_and_glow_grow_the_canvas() {
        let src = opaque(10, 8);
        let out = add_shadow(&src, 0.6, 10, 1.0, [0, 0, 0, 255], (3, -2), true);
        assert_eq!(out.dimensions(), (33, 30));
        let out = add_glow(&src, 5, 1.0, [255; 4], (0, 0), None);
        assert_eq!(out.dimensions(), (20, 18));
    }
}
