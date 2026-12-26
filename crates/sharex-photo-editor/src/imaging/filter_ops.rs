//! The pixel operations of the Filter menu (`Imaging/Filters.cs`: `Filters`' static methods). Each takes a
//! premultiplied pixmap and returns a new one. The definitions that tie them to the menu are in
//! [`crate::imaging::filters`].
//!
//! The maths works on the C# packed `0xAARRGGBB` values ([`Px`]), in the same order and precision, so the CPU filters
//! give the C# pixels. Where C# draws with Skia (Gaussian blur, Pointillize's dots, the vignette's gradient, Tiles),
//! this uses the crate's and `sharex-imaging`'s ports of those draws.

use tiny_skia::Pixmap;

use crate::color::{self, Color};
use crate::geometry::{Matrix, RectI};
use crate::imaging::adjustments::rows_per_chunk;
use crate::imaging::color_math::{self as cm, clamp, max_nan};
use sharex_imaging::effects::skia::DotNetRandom;
use crate::imaging::{image_ops, par_chunks_mut, par_map, store_columns};
use crate::resample::{self, Sampling};
use crate::skia::{self, SkBlend};
use crate::surface::{fill_pixmap, new_pixmap};

/// A pixmap's pixels as C# `uint`s, row by row.
pub(crate) struct Px {
    pub width: i32,
    pub height: i32,
    pub data: Vec<u32>,
}

impl Px {
    pub fn of(pixmap: &Pixmap) -> Px {
        Px { width: pixmap.width() as i32, height: pixmap.height() as i32, data: image_ops::to_premul_array(pixmap) }
    }

    pub fn new(width: i32, height: i32) -> Px {
        Px { width, height, data: vec![0; (width.max(0) * height.max(0)) as usize] }
    }

    #[inline]
    pub fn at(&self, x: i32, y: i32) -> u32 {
        self.data[(y * self.width + x) as usize]
    }

    /// The pixel at a position clamped into the image (`src[Math.Clamp(y, ..) * stride + Math.Clamp(x, ..)]`).
    #[inline]
    pub fn clamped(&self, x: i32, y: i32) -> u32 {
        self.at(x.clamp(0, self.width - 1), y.clamp(0, self.height - 1))
    }

    pub fn pixmap(&self) -> Pixmap {
        let mut p = new_pixmap(self.width, self.height);
        for (px, &v) in p.data_mut().chunks_exact_mut(4).zip(&self.data) {
            color::store(px, v);
        }
        p
    }

    /// Runs `f(y, row)` for every row on several threads (`Parallel.For(0, height, ...)`).
    pub fn rows(&mut self, f: impl Fn(i32, &mut [u32]) + Sync) {
        let w = self.width.max(1) as usize;
        let per = rows_per_chunk(self.height);
        par_chunks_mut(&mut self.data, w * per, |start, chunk| {
            for (k, row) in chunk.chunks_exact_mut(w).enumerate() {
                f((start / w + k) as i32, row);
            }
        });
    }
}

/// Sums of the four channels (`Accumulate` into `long a, r, g, b`).
#[derive(Clone, Copy, Default)]
struct Sum {
    a: i64,
    r: i64,
    g: i64,
    b: i64,
}

impl Sum {
    #[inline]
    fn add(&mut self, p: u32, sign: i64) {
        self.a += sign * (p >> 24) as i64;
        self.r += sign * ((p >> 16) & 0xFF) as i64;
        self.g += sign * ((p >> 8) & 0xFF) as i64;
        self.b += sign * (p & 0xFF) as i64;
    }

    /// `PackAverage`: the average pixel, each colour channel clamped to the alpha. Integer division truncates.
    #[inline]
    fn average(&self, count: i64) -> u32 {
        let a = (self.a / count).clamp(0, 255);
        let r = (self.r / count).clamp(0, a);
        let g = (self.g / count).clamp(0, a);
        let b = (self.b / count).clamp(0, a);
        ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
    }
}

/// `(uint)Math.Clamp(v, 0, max)` on a float: NaN and the conversion saturate to 0.
#[inline]
fn channel(v: f32, max: f32) -> u32 {
    clamp(v, 0.0, max) as u32
}

/// `Filters.GaussianBlur`: `SKImageFilter.CreateBlur(sigma, sigma, Clamp)` with sigma half the radius (at least
/// 0.01): the edge pixels repeat outward. Small sigmas blur a little narrower than Skia (#709).
pub fn gaussian_blur(source: &Pixmap, radius: f32) -> Pixmap {
    let sigma = max_nan(0.01, radius / 2.0);
    let pad = sharex_imaging::effects::skia::blur_reach(sigma) as i32 + 1;
    let (w, h) = (source.width() as i32, source.height() as i32);
    let src = Px::of(source);
    let mut padded = Px::new(w + 2 * pad, h + 2 * pad);
    for y in 0..padded.height {
        for x in 0..padded.width {
            padded.data[(y * padded.width + x) as usize] = src.clamped(x - pad, y - pad);
        }
    }
    let mut pixmap = padded.pixmap();
    sharex_imaging::effects::skia::blur_pixmap(&mut pixmap, sigma, sigma);
    image_ops::crop(&pixmap, RectI::from_xywh(pad, pad, w, h))
}

/// `Filters.BoxBlur`: a box of `2 * radius + 1` across, then down, edges repeated.
pub fn box_blur(source: &Pixmap, radius: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let window = (radius * 2 + 1) as i64;
    let mut temp = Px::new(width, height);
    temp.rows(|y, row| {
        let mut s = Sum::default();
        for x in -radius..=radius {
            s.add(src.at(x.clamp(0, width - 1), y), 1);
        }
        for x in 0..width {
            row[x as usize] = s.average(window);
            s.add(src.at((x + radius + 1).min(width - 1), y), 1);
            s.add(src.at((x - radius).max(0), y), -1);
        }
    });
    let columns = par_map(width as usize, height as usize, |x| {
        let x = x as i32;
        let mut s = Sum::default();
        let mut column = vec![0u32; height as usize];
        for y in -radius..=radius {
            s.add(temp.at(x, y.clamp(0, height - 1)), 1);
        }
        for y in 0..height {
            column[y as usize] = s.average(window);
            s.add(temp.at(x, (y + radius + 1).min(height - 1)), 1);
            s.add(temp.at(x, (y - radius).max(0)), -1);
        }
        column
    });
    let mut result = Px::new(width, height);
    store_columns(&mut result.data, columns);
    result.pixmap()
}

/// `Filters.Average`: the whole image filled with its average colour.
pub fn average(source: &Pixmap) -> Pixmap {
    let src = Px::of(source);
    let mut s = Sum::default();
    for &p in &src.data {
        s.add(p, 1);
    }
    let avg = s.average((src.data.len() as i64).max(1));
    // `Erase(ColorMath.ToColor(avg))`: the straight colour, premultiplied again as Skia's erase does.
    let fill = cm::to_color(avg).premultiplied();
    let mut result = new_pixmap(src.width, src.height);
    fill_pixmap(&mut result, fill);
    result
}

/// `Filters.Convolve`: a `size` x `size` kernel over premultiplied channels, edges repeated, divided by `divisor`
/// and offset by `bias`. With `keep_alpha` the alpha stays and the colours clamp on their own (kernels summing to 0).
pub fn convolve(source: &Pixmap, kernel: &[f32], size: i32, divisor: f32, bias: f32, keep_alpha: bool) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let half = size / 2;
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        for x in 0..width {
            let (mut a, mut r, mut g, mut b) = (0f32, 0f32, 0f32, 0f32);
            for ky in 0..size {
                let sy = (y + ky - half).clamp(0, height - 1);
                for kx in 0..size {
                    let k = kernel[(ky * size + kx) as usize];
                    if k == 0.0 {
                        continue;
                    }
                    let p = src.at((x + kx - half).clamp(0, width - 1), sy);
                    a += (p >> 24) as f32 * k;
                    r += ((p >> 16) & 0xFF) as f32 * k;
                    g += ((p >> 8) & 0xFF) as f32 * k;
                    b += (p & 0xFF) as f32 * k;
                }
            }
            let alpha = if keep_alpha { src.at(x, y) >> 24 } else { channel(a / divisor + bias, 255.0) };
            let max = if keep_alpha { 255.0 } else { alpha as f32 };
            row[x as usize] =
                (alpha << 24) | (channel(r / divisor + bias, max) << 16) | (channel(g / divisor + bias, max) << 8) | channel(b / divisor + bias, max);
        }
    });
    result.pixmap()
}

/// `Filters.MapPixels`: a colour function over every visible pixel.
pub fn map_pixels(source: &Pixmap, function: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync)) -> Pixmap {
    let mut px = Px::of(source);
    apply_function(&mut px, function);
    px.pixmap()
}

/// `ApplyFunction`.
fn apply_function(px: &mut Px, function: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync)) {
    px.rows(|_, row| {
        for p in row.iter_mut() {
            if *p >> 24 == 0 {
                continue;
            }
            let (r, g, b, a) = cm::unpack(*p);
            let (r, g, b) = function(r, g, b);
            *p = cm::pack_unpremul(r, g, b, a);
        }
    });
}

/// `Filters.MotionBlur`: the average of `distance` samples along a line at `angle` degrees.
pub fn motion_blur(source: &Pixmap, angle: f32, distance: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let radians = angle * std::f32::consts::PI / 180.0;
    let (dx, dy) = (radians.cos(), -radians.sin());
    let samples = distance.max(1);
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        for x in 0..width {
            let mut s = Sum::default();
            for i in 0..samples {
                let t = i as f32 - (samples - 1) as f32 / 2.0;
                let sx = ((x as f32 + dx * t).round_ties_even() as i32).clamp(0, width - 1);
                let sy = ((y as f32 + dy * t).round_ties_even() as i32).clamp(0, height - 1);
                s.add(src.at(sx, sy), 1);
            }
            row[x as usize] = s.average(samples as i64);
        }
    });
    result.pixmap()
}

/// `Filters.RadialBlur`: 24 samples spun about the centre, or zoomed towards it.
pub fn radial_blur(source: &Pixmap, amount: f32, zoom: bool) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    const SAMPLES: i32 = 24;
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        for x in 0..width {
            let mut s = Sum::default();
            let (ox, oy) = (x as f32 - cx, y as f32 - cy);
            for i in 0..SAMPLES {
                let t = (i as f32 / (SAMPLES - 1) as f32 - 0.5) * amount / 100.0;
                let (sx, sy) = if zoom {
                    (cx + ox * (1.0 - t), cy + oy * (1.0 - t))
                } else {
                    let angle = t * std::f32::consts::PI / 2.0;
                    let (cos, sin) = (angle.cos(), angle.sin());
                    (cx + ox * cos - oy * sin, cy + ox * sin + oy * cos)
                };
                // `(int)` truncates towards zero (and saturates).
                s.add(src.at((sx as i32).clamp(0, width - 1), (sy as i32).clamp(0, height - 1)), 1);
            }
            row[x as usize] = s.average(SAMPLES as i64);
        }
    });
    result.pixmap()
}

/// `Filters.SurfaceBlur`: an edge-preserving blur that averages only neighbours within a colour threshold.
pub fn surface_blur(source: &Pixmap, radius: i32, threshold: f32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let t = max_nan(1.0, threshold);
    let mut result = Px::of(source);
    result.rows(|y, row| {
        for x in 0..width {
            let center = src.at(x, y);
            let (mut wa, mut a, mut r, mut g, mut b) = (0f32, 0f32, 0f32, 0f32, 0f32);
            for ky in -radius..=radius {
                let sy = y + ky;
                if sy < 0 || sy >= height {
                    continue;
                }
                for kx in -radius..=radius {
                    let sx = x + kx;
                    if sx < 0 || sx >= width {
                        continue;
                    }
                    let p = src.at(sx, sy);
                    let w = max_nan(0.0, 1.0 - cm::distance(p, center) as f32 / (2.5 * t));
                    if w <= 0.0 {
                        continue;
                    }
                    wa += w;
                    a += (p >> 24) as f32 * w;
                    r += ((p >> 16) & 0xFF) as f32 * w;
                    g += ((p >> 8) & 0xFF) as f32 * w;
                    b += (p & 0xFF) as f32 * w;
                }
            }
            if wa <= 0.0 {
                continue;
            }
            let alpha = channel(a / wa, 255.0);
            let max = alpha as f32;
            row[x as usize] = (alpha << 24) | (channel(r / wa, max) << 16) | (channel(g / wa, max) << 8) | channel(b / wa, max);
        }
    });
    result.pixmap()
}

/// `Combine`: a function of the two images' straight channels, keeping the first's alpha; transparent pixels of
/// the first stay as they are.
fn combine(a: &Pixmap, b: &Pixmap, f: impl Fn(f32, f32) -> f32 + Sync) -> Pixmap {
    let pb = Px::of(b);
    let mut result = Px::of(a);
    result.rows(|y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            if *p >> 24 == 0 {
                continue;
            }
            let (r1, g1, b1, alpha) = cm::unpack(*p);
            let (r2, g2, b2, _) = cm::unpack(pb.at(x as i32, y));
            *p = cm::pack_unpremul(f(r1, r2), f(g1, g2), f(b1, b2), alpha);
        }
    });
    result.pixmap()
}

/// `Filters.UnsharpMask`: the difference from a Gaussian blur added back, where it is at least `threshold` levels.
pub fn unsharp_mask(source: &Pixmap, radius: f32, amount: f32, threshold: f32) -> Pixmap {
    let blurred = gaussian_blur(source, radius);
    combine(source, &blurred, |o, bl| {
        let diff = o - bl;
        if diff.abs() * 255.0 < threshold { o } else { o + diff * amount }
    })
}

/// `Filters.HighPass`: the difference from a Gaussian blur, around mid grey.
pub fn high_pass(source: &Pixmap, radius: f32) -> Pixmap {
    let blurred = gaussian_blur(source, radius);
    combine(source, &blurred, |o, bl| 0.5 + (o - bl))
}

/// `Filters.AddNoise`: uniform or Gaussian noise of `amount` percent, per channel or the same on all three. Each row
/// has its own generator, seeded from `seed` and the row.
pub fn add_noise(source: &Pixmap, amount: f32, gaussian: bool, monochromatic: bool, seed: i32) -> Pixmap {
    let mut px = Px::of(source);
    let scale = amount / 100.0;
    px.rows(|y, row| {
        let mut random = DotNetRandom::new(seed.wrapping_mul(7919).wrapping_add(y));
        let mut next = || {
            if !gaussian {
                return random.next_single() * 2.0 - 1.0;
            }
            let u1 = 1.0 - random.next_single();
            let u2 = random.next_single();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f32::consts::PI * u2).cos() * 0.5
        };
        for p in row.iter_mut() {
            if *p >> 24 == 0 {
                continue;
            }
            let (mut r, mut g, mut b, a) = cm::unpack(*p);
            if monochromatic {
                let n = next() * scale;
                r += n;
                g += n;
                b += n;
            } else {
                r += next() * scale;
                g += next() * scale;
                b += next() * scale;
            }
            *p = cm::pack_unpremul(r, g, b, a);
        }
    });
    px.pixmap()
}

/// `Filters.Median`: the per-channel median over a round window, edges repeated, kept within the alpha.
pub fn median(source: &Pixmap, radius: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    // Half width of the round window for every row offset.
    let half: Vec<i32> = (-radius..=radius).map(|ky| (((radius * radius + radius - ky * ky).max(0) as f32).sqrt().floor()) as i32).collect();
    let count: i32 = half.iter().map(|w| w * 2 + 1).sum();
    let middle = count / 2;
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        let mut hist = [[0i32; 256]; 4];
        let add = |hist: &mut [[i32; 256]; 4], p: u32, sign: i32| {
            hist[0][(p >> 24) as usize] += sign;
            hist[1][((p >> 16) & 0xFF) as usize] += sign;
            hist[2][((p >> 8) & 0xFF) as usize] += sign;
            hist[3][(p & 0xFF) as usize] += sign;
        };
        // Fill the window for x = 0, then slide it: each step removes one pixel and adds one per window row.
        for ky in -radius..=radius {
            let sy = (y + ky).clamp(0, height - 1);
            let w = half[(ky + radius) as usize];
            for kx in -w..=w {
                add(&mut hist, src.at(kx.clamp(0, width - 1), sy), 1);
            }
        }
        for x in 0..width {
            if x > 0 {
                for ky in -radius..=radius {
                    let sy = (y + ky).clamp(0, height - 1);
                    let w = half[(ky + radius) as usize];
                    add(&mut hist, src.at((x - 1 - w).clamp(0, width - 1), sy), -1);
                    add(&mut hist, src.at((x + w).clamp(0, width - 1), sy), 1);
                }
            }
            let a = median_of(&hist[0], middle);
            row[x as usize] = ((a as u32) << 24)
                | ((median_of(&hist[1], middle).min(a) as u32) << 16)
                | ((median_of(&hist[2], middle).min(a) as u32) << 8)
                | median_of(&hist[3], middle).min(a) as u32;
        }
    });
    result.pixmap()
}

fn median_of(histogram: &[i32; 256], half: i32) -> i32 {
    let mut acc = 0;
    for (i, &v) in histogram.iter().enumerate() {
        acc += v;
        if acc > half {
            return i as i32;
        }
    }
    255
}

/// `Filters.Despeckle`: a radius-1 median where the image is flat, the original along its edges.
pub fn despeckle(source: &Pixmap) -> Pixmap {
    let median = median(source, 1);
    let edges = find_edges_magnitude(source);
    blend(source, &median, &edges, true)
}

/// `Filters.DustAndScratches`: the median wherever a channel differs from it by more than `threshold` levels.
pub fn dust_and_scratches(source: &Pixmap, radius: i32, threshold: f32) -> Pixmap {
    let median = median(source, radius);
    combine(source, &median, |o, m| if (o - m).abs() * 255.0 > threshold { m } else { o })
}

/// `FindEdgesMagnitude`: the Sobel gradient of the luminance as an opaque grey image.
fn find_edges_magnitude(source: &Pixmap) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let l = |x: i32, y: i32| {
        let (r, g, b, _) = cm::unpack(src.clamped(x, y));
        cm::luminance(r, g, b)
    };
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        for x in 0..width {
            let gx = -l(x - 1, y - 1) - 2.0 * l(x - 1, y) - l(x - 1, y + 1) + l(x + 1, y - 1) + 2.0 * l(x + 1, y) + l(x + 1, y + 1);
            let gy = -l(x - 1, y - 1) - 2.0 * l(x, y - 1) - l(x + 1, y - 1) + l(x - 1, y + 1) + 2.0 * l(x, y + 1) + l(x + 1, y + 1);
            let m = channel((gx * gx + gy * gy).sqrt() * 255.0, 255.0);
            row[x as usize] = 0xFF000000 | (m << 16) | (m << 8) | m;
        }
    });
    result.pixmap()
}

/// `Blend`: `a` and `b` mixed by the weight image's blue channel (times 4, clamped), or by its inverse.
fn blend(a: &Pixmap, b: &Pixmap, weights: &Pixmap, inverse: bool) -> Pixmap {
    let (pa, pb, pw) = (Px::of(a), Px::of(b), Px::of(weights));
    let mut result = Px::new(pa.width, pa.height);
    for i in 0..result.data.len() {
        let mut w = clamp((pw.data[i] & 0xFF) as f32 / 255.0 * 4.0, 0.0, 1.0);
        if inverse {
            w = 1.0 - w;
        }
        result.data[i] = cm::lerp_premul(pa.data[i], pb.data[i], w);
    }
    result.pixmap()
}

/// `Filters.FindEdges`: an inverted Laplacian of the image made opaque, with the original alpha put back.
pub fn find_edges(source: &Pixmap) -> Pixmap {
    // The kernel sums to zero, so it must not run on the alpha channel (flat areas would become transparent).
    let mut opaque = Px::of(source);
    for p in &mut opaque.data {
        *p |= 0xFF000000;
    }
    let edges = convolve(&opaque.pixmap(), &[-1.0, -1.0, -1.0, -1.0, 8.0, -1.0, -1.0, -1.0, -1.0], 3, 1.0, 0.0, true);
    let mut result = Px::of(&edges);
    apply_function(&mut result, &|r, g, b| (1.0 - r, 1.0 - g, 1.0 - b));
    // `CopyAlpha`.
    let src = Px::of(source);
    for (d, &s) in result.data.iter_mut().zip(&src.data) {
        let (r, g, b, _) = cm::unpack(*d);
        *d = cm::pack_unpremul(r, g, b, (s >> 24) as f32 / 255.0);
    }
    result.pixmap()
}

/// `Filters.Emboss`: grey relief from the luminance difference across `height` pixels at `angle` degrees.
pub fn emboss(source: &Pixmap, angle: f32, height: f32, amount: f32) -> Pixmap {
    let radians = angle * std::f32::consts::PI / 180.0;
    let dx = (radians.cos() * height).round_ties_even() as i32;
    let dy = (-radians.sin() * height).round_ties_even() as i32;
    let src = Px::of(source);
    let (width, h) = (src.width, src.height);
    let mut result = Px::new(width, h);
    result.rows(|y, row| {
        for x in 0..width {
            let (r1, g1, b1, _) = cm::unpack(src.clamped(x - dx, y - dy));
            let (r2, g2, b2, _) = cm::unpack(src.clamped(x + dx, y + dy));
            let v = 0.5 + (cm::luminance(r2, g2, b2) - cm::luminance(r1, g1, b1)) * amount;
            let (_, _, _, a) = cm::unpack(src.at(x, y));
            row[x as usize] = cm::pack_unpremul(v, v, v, a);
        }
    });
    result.pixmap()
}

/// `Filters.Mosaic`: `size` x `size` blocks of their average colour. A size below 1, which the dialog cannot give,
/// counts as 1 where C# would loop forever.
pub fn mosaic(source: &Pixmap, size: i32) -> Pixmap {
    let size = size.max(1);
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let mut result = Px::of(source);
    for by in (0..height).step_by(size as usize) {
        for bx in (0..width).step_by(size as usize) {
            let mut s = Sum::default();
            let mut count = 0;
            for y in by..(by + size).min(height) {
                for x in bx..(bx + size).min(width) {
                    s.add(src.at(x, y), 1);
                    count += 1;
                }
            }
            let avg = s.average(count);
            for y in by..(by + size).min(height) {
                for x in bx..(bx + size).min(width) {
                    result.data[(y * width + x) as usize] = avg;
                }
            }
        }
    }
    result.pixmap()
}

/// `Filters.Crystallize`: Voronoi cells around jittered grid points, each of its average colour. A size below 1, which
/// the dialog cannot give, counts as 1 where C# throws dividing by zero.
pub fn crystallize(source: &Pixmap, size: i32, seed: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let size = size.max(1);
    let (gw, gh) = (width / size + 2, height / size + 2);
    let mut random = DotNetRandom::new(seed);
    let mut points = Vec::with_capacity((gw * gh) as usize);
    for gy in 0..gh {
        for gx in 0..gw {
            let px = (gx as f32 + random.next_single()) * size as f32;
            let py = (gy as f32 + random.next_single()) * size as f32;
            points.push((px, py));
        }
    }
    let owner: Vec<Vec<usize>> = par_map(height as usize, width as usize * 9, |y| {
        let y = y as i32;
        (0..width)
            .map(|x| {
                let (cx, cy) = (x / size, y / size);
                let mut best = f32::MAX;
                let mut best_index = 0;
                for oy in -1..=1 {
                    for ox in -1..=1 {
                        let (gx, gy) = (cx + ox, cy + oy);
                        if gx < 0 || gy < 0 || gx >= gw || gy >= gh {
                            continue;
                        }
                        let (px, py) = points[(gy * gw + gx) as usize];
                        let d = (px - x as f32) * (px - x as f32) + (py - y as f32) * (py - y as f32);
                        if d < best {
                            best = d;
                            best_index = (gy * gw + gx) as usize;
                        }
                    }
                }
                best_index
            })
            .collect()
    });
    let mut sums = vec![Sum::default(); points.len()];
    let mut counts = vec![0i64; points.len()];
    for y in 0..height {
        for x in 0..width {
            let o = owner[y as usize][x as usize];
            sums[o].add(src.at(x, y), 1);
            counts[o] += 1;
        }
    }
    let mut result = Px::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let o = owner[y as usize][x as usize];
            result.data[(y * width + x) as usize] = sums[o].average(counts[o].max(1));
        }
    }
    result.pixmap()
}

/// `SkUnPreMultiply::PMColorToColor`, which `SKBitmap.GetPixel` returns: each channel scaled by Skia's table for the
/// alpha, rounded.
pub fn skia_unpremultiply(p: u32) -> Color {
    let a = p >> 24;
    if a == 0 {
        return Color::rgba(0, 0, 0, 0);
    }
    let scale = ((255u32 << 24) + (a >> 1)) / a;
    let ch = |c: u32| ((scale * c + (1 << 23)) >> 24) as u8;
    Color::rgba(ch((p >> 16) & 0xFF), ch((p >> 8) & 0xFF), ch(p & 0xFF), a as u8)
}

/// `Filters.Pointillize`: antialiased dots in the colours of Crystallize's cells, at random places on the
/// background colour.
pub fn pointillize(source: &Pixmap, size: i32, background: Color, seed: i32) -> Pixmap {
    let cells = Px::of(&crystallize(source, size, seed));
    let (width, height) = (source.width() as i32, source.height() as i32);
    let mut result = new_pixmap(width, height);
    let mut random = DotNetRandom::new(seed);
    let count = width * height / (size * size / 2).max(1);
    let dots: Vec<(i32, i32)> = (0..count).map(|_| (random.next_max(width), random.next_max(height))).collect();
    // Each band of the image draws, in the same order, the dots that reach into it, on a canvas with room for the
    // whole of them: a dot cut at the band's edge would get another outline than its other half.
    let stride = width as usize * 4;
    let rows_per_band = (height as usize / 64).max(16).max(size as usize);
    par_chunks_mut(result.data_mut(), stride * rows_per_band, |start, rows| {
        let (first, end) = ((start / stride) as i32, ((start + rows.len()) / stride) as i32);
        let (top, bottom) = ((first - size).max(0), (end + size).min(height));
        let mut canvas = sharex_render::sk_canvas::Canvas::new(width as u32, (bottom - top) as u32);
        canvas.clear([background.r, background.g, background.b, background.a]);
        for &(x, y) in dots.iter().filter(|(_, y)| y + size / 2 + 1 >= first && y - size / 2 - 1 < end) {
            let c = skia_unpremultiply(cells.at(x, y));
            let mut dot = sharex_render::sk_path::SkPath::new();
            dot.add_circle(x as f32, (y - top) as f32, size as f32 / 2.0);
            canvas.fill_path(&dot, tiny_skia::FillRule::Winding, [c.r, c.g, c.b, c.a], true);
        }
        rows.copy_from_slice(canvas.pixels()[((first - top) * width) as usize..].as_flattened().split_at(rows.len()).0);
    });
    result
}

/// `Noise2`: a hash of a lattice point to 0..1, with C#'s wrapping `int` and `uint` arithmetic.
fn noise2(x: i32, y: i32, seed: i32) -> f32 {
    let h = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263)).wrapping_add(seed.wrapping_mul(1442695041)) as u32;
    let h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    ((h ^ (h >> 16)) & 0xFFFFFF) as f32 / 0xFFFFFF as f32
}

fn smooth_noise(x: f32, y: f32, seed: i32) -> f32 {
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (mut fx, mut fy) = (x - x0 as f32, y - y0 as f32);
    fx = fx * fx * (3.0 - 2.0 * fx);
    fy = fy * fy * (3.0 - 2.0 * fy);
    let (a, b) = (noise2(x0, y0, seed), noise2(x0.wrapping_add(1), y0, seed));
    let (c, d) = (noise2(x0, y0.wrapping_add(1), seed), noise2(x0.wrapping_add(1), y0.wrapping_add(1), seed));
    a + (b - a) * fx + (c - a) * fy + (a - b - c + d) * fx * fy
}

/// `Filters.FractalNoise`: `octaves` of value noise, 0..1.
pub fn fractal_noise(x: f32, y: f32, seed: i32, octaves: i32) -> f32 {
    let (mut sum, mut amplitude, mut frequency) = (0f32, 0.5f32, 1f32);
    for i in 0..octaves {
        sum += smooth_noise(x * frequency, y * frequency, seed.wrapping_add(i.wrapping_mul(31))) * amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    clamp(sum / 0.984, 0.0, 1.0)
}

/// `Filters.Clouds`: fractal noise between the foreground and background colours, or its difference with the image
/// (which comes out opaque).
pub fn clouds(source: &Pixmap, foreground: Color, background: Color, seed: i32, difference: bool) -> Pixmap {
    let mut px = if difference { Px::of(source) } else { Px::new(source.width() as i32, source.height() as i32) };
    let scale = 1.0 / 128.0;
    px.rows(|y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let n = fractal_noise(x as f32 * scale, y as f32 * scale, seed, 6);
            let c = Color::lerp(foreground, background, n);
            if difference {
                let (r, g, b, a) = cm::unpack(*p);
                let [cr, cg, cb, _] = c.to_f32();
                // `Math.Max(a, 1)`: the alpha is at most 1, so this is 1.
                *p = cm::pack_unpremul((r - cr).abs(), (g - cg).abs(), (b - cb).abs(), max_nan(a, 1.0));
            } else {
                *p = cm::from_color(c);
            }
        }
    });
    px.pixmap()
}

/// `Filters.Fibers`: stretched fractal noise between the foreground and background colours.
pub fn fibers(source: &Pixmap, foreground: Color, background: Color, variance: f32, strength: f32, seed: i32) -> Pixmap {
    let mut px = Px::new(source.width() as i32, source.height() as i32);
    px.rows(|y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let n = fractal_noise(x as f32 / variance, y as f32 / (variance * strength * 8.0), seed, 4);
            *p = cm::from_color(Color::lerp(foreground, background, n));
        }
    });
    px.pixmap()
}

/// `Filters.Vignette`: a radial gradient from transparent (inside `size` of the half diagonal) to black at
/// `amount` alpha, drawn Source Atop. Skia's gradient is evaluated in floats here, so pixels can be a level off.
pub fn vignette(source: &Pixmap, amount: f32, size: f32) -> Pixmap {
    let mut px = Px::of(source);
    let (w, h) = (px.width, px.height);
    // In 64 bits: C#'s `int` overflows for an image over 46,340 pixels long.
    let radius = ((w as i64 * w as i64 + h as i64 * h as i64) as f32).sqrt() / 2.0;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    // `SKColors.Black.WithAlpha((byte)(amount * 255))`.
    let end_alpha = (amount * 255.0) as u8 as f32 / 255.0;
    px.rows(|y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let t = clamp((dx * dx + dy * dy).sqrt() / radius, 0.0, 1.0);
            if t <= size {
                continue;
            }
            // Between the stops at `size` and 1: transparent white to black, interpolated unpremultiplied.
            let u = (t - size) / (1.0 - size);
            let (c, sa) = (1.0 - u, end_alpha * u);
            let (dr, dg, db, da) = ((((*p >> 16) & 0xFF) as f32 / 255.0), (((*p >> 8) & 0xFF) as f32 / 255.0), ((*p & 0xFF) as f32 / 255.0), ((*p >> 24) as f32 / 255.0));
            let src = c * sa;
            let mix = |d: f32| src * da + d * (1.0 - sa);
            *p = color::pack(mix(dr), mix(dg), mix(db), da);
        }
    });
    px.pixmap()
}

/// `Filters.Diffuse`: every pixel taken from a random neighbour within `radius`, a generator per row.
pub fn diffuse(source: &Pixmap, radius: i32, seed: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        let mut random = DotNetRandom::new(seed.wrapping_add(y.wrapping_mul(977)));
        for x in 0..width {
            let sx = (x + random.next_range(-radius, radius + 1)).clamp(0, width - 1);
            let sy = (y + random.next_range(-radius, radius + 1)).clamp(0, height - 1);
            row[x as usize] = src.at(sx, sy);
        }
    });
    result.pixmap()
}

/// `Filters.OilPaint`: the average of the most common luminance band within `radius`, of `levels` bands. Fewer than
/// one band, which the dialog cannot give, counts as one where C# throws.
pub fn oil_paint(source: &Pixmap, radius: i32, levels: i32) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width, src.height);
    let levels = levels.max(1);
    let mut result = Px::new(width, height);
    result.rows(|y, row| {
        let mut counts = vec![0i64; levels as usize];
        let mut sums = vec![Sum::default(); levels as usize];
        for x in 0..width {
            counts.fill(0);
            sums.fill(Sum::default());
            for ky in -radius..=radius {
                let yy = (y + ky).clamp(0, height - 1);
                for kx in -radius..=radius {
                    let p = src.at((x + kx).clamp(0, width - 1), yy);
                    let (r, g, b, _) = cm::unpack(p);
                    let bin = ((cm::luminance(r, g, b) * (levels - 1) as f32) as i32).clamp(0, levels - 1) as usize;
                    counts[bin] += 1;
                    sums[bin].add(p, 1);
                }
            }
            let mut best = 0;
            for i in 1..levels as usize {
                if counts[i] > counts[best] {
                    best = i;
                }
            }
            row[x as usize] = sums[best].average(counts[best].max(1));
        }
    });
    result.pixmap()
}

/// `Filters.Tiles`: the image cut into square tiles moved by up to `max_offset` of a tile, on transparent.
pub fn tiles(source: &Pixmap, count: i32, max_offset: f32, seed: i32) -> Pixmap {
    let (w, h) = (source.width() as i32, source.height() as i32);
    let mut result = new_pixmap(w, h);
    let tile = (w.min(h) / count.max(1)).max(1);
    let mut random = DotNetRandom::new(seed);
    for y in (0..h).step_by(tile as usize) {
        for x in (0..w).step_by(tile as usize) {
            let ox = (random.next_single() * 2.0 - 1.0) * tile as f32 * max_offset;
            let oy = (random.next_single() * 2.0 - 1.0) * tile as f32 * max_offset;
            // `DrawImage(image, src, dst)`: the tile drawn at its new place, nearest neighbour, not antialiased.
            let part = image_ops::crop(source, RectI::from_xywh(x, y, tile, tile));
            resample::draw_image(&mut result, &part, &Matrix::translation(x as f32 + ox, y as f32 + oy), Sampling::Nearest, false);
        }
    }
    result
}

/// `Filters.Morphology` (Maximum, Minimum): the per-channel maximum or minimum of a square window, as two
/// separable van Herk passes; pixels beyond the edge repeat the border.
pub fn morphology(source: &Pixmap, radius: i32, maximum: bool) -> Pixmap {
    let src = Px::of(source);
    let (width, height) = (src.width as usize, src.height as usize);
    let radius = radius.max(1) as usize;
    let window = radius * 2 + 1;
    let pass = |lines: usize, length: usize, read: &(dyn Fn(usize, usize) -> u32 + Sync)| -> Vec<Vec<u32>> {
        let padded = length + window - 1;
        par_map(lines, length * 4, |line| {
            let (mut input, mut g, mut h) = (vec![0u8; padded], vec![0u8; padded], vec![0u8; padded]);
            let mut out = vec![0u32; length];
            let pick = |a: u8, b: u8| if maximum { a.max(b) } else { a.min(b) };
            for shift in [0u32, 8, 16, 24] {
                for (i, v) in input.iter_mut().enumerate() {
                    let k = (i as i64 - radius as i64).clamp(0, length as i64 - 1) as usize;
                    *v = (read(line, k) >> shift) as u8;
                }
                for i in 0..padded {
                    g[i] = if i % window == 0 { input[i] } else { pick(g[i - 1], input[i]) };
                }
                for i in (0..padded).rev() {
                    h[i] = if i == padded - 1 || (i + 1) % window == 0 { input[i] } else { pick(h[i + 1], input[i]) };
                }
                for (x, o) in out.iter_mut().enumerate() {
                    let value = pick(h[x], g[x + window - 1]);
                    *o = (*o & !(0xFFu32 << shift)) | ((value as u32) << shift);
                }
            }
            out
        })
    };
    let rows = pass(height, width, &|y, x| src.data[y * width + x]);
    let columns = pass(width, height, &|x, y| rows[y][x]);
    let mut result = Px::new(width as i32, height as i32);
    store_columns(&mut result.data, columns);
    result.pixmap()
}

/// `Filters.Offset`: the image moved by (`dx`, `dy`), wrapping around.
pub fn offset(source: &Pixmap, dx: i32, dy: i32) -> Pixmap {
    let (w, h) = (source.width() as i32, source.height() as i32);
    let mut result = new_pixmap(w, h);
    let dx = ((dx % w) + w) % w;
    let dy = ((dy % h) + h) % h;
    for oy in -1..=0 {
        for ox in -1..=0 {
            skia::draw(&mut result, source, dx + ox * w, dy + oy * h, SkBlend::SrcOver, 255);
        }
    }
    result
}

/// `Filters.Displace`: every destination pixel centre mapped to a source position, sampled bilinearly.
pub fn displace(source: &Pixmap, map: &(dyn Fn(f32, f32) -> (f32, f32) + Sync)) -> Pixmap {
    let src = Px::of(source);
    let mut result = Px::new(src.width, src.height);
    result.rows(|y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let (sx, sy) = map(x as f32 + 0.5, y as f32 + 0.5);
            *p = sample_bilinear(&src, sx - 0.5, sy - 0.5);
        }
    });
    result.pixmap()
}

/// `Filters.SampleBilinear`: integer interpolation between the four nearest pixels, edges repeated; transparent more
/// than a pixel outside.
pub(crate) fn sample_bilinear(src: &Px, x: f32, y: f32) -> u32 {
    let (width, height) = (src.width as f32, src.height as f32);
    if x < -1.0 || y < -1.0 || x > width || y > height {
        return 0;
    }
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let top = cm::lerp_premul(src.clamped(x0, y0), src.clamped(x0 + 1, y0), fx);
    let bottom = cm::lerp_premul(src.clamped(x0, y0 + 1), src.clamped(x0 + 1, y0 + 1), fx);
    cm::lerp_premul(top, bottom, fy)
}

/// `Filters.Twirl`.
pub fn twirl(source: &Pixmap, angle: f32) -> Pixmap {
    let (cx, cy) = (source.width() as f32 / 2.0, source.height() as f32 / 2.0);
    let radius = cx.min(cy);
    let radians = angle * std::f32::consts::PI / 180.0;
    displace(source, &|x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let d = (dx * dx + dy * dy).sqrt();
        if d >= radius {
            return (x, y);
        }
        let a = radians * (1.0 - d / radius);
        let (cos, sin) = (a.cos(), a.sin());
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    })
}

/// `Filters.Pinch`.
pub fn pinch(source: &Pixmap, amount: f32) -> Pixmap {
    let (cx, cy) = (source.width() as f32 / 2.0, source.height() as f32 / 2.0);
    let radius = cx.min(cy);
    displace(source, &|x, y| {
        let (dx, dy) = ((x - cx) / radius, (y - cy) / radius);
        let d = (dx * dx + dy * dy).sqrt();
        if d >= 1.0 || d == 0.0 {
            return (x, y);
        }
        let factor = (std::f32::consts::PI * d / 2.0).sin().powf(-amount);
        (cx + dx * factor * radius, cy + dy * factor * radius)
    })
}

/// `Filters.Spherize`.
pub fn spherize(source: &Pixmap, amount: f32) -> Pixmap {
    let (cx, cy) = (source.width() as f32 / 2.0, source.height() as f32 / 2.0);
    let (rx, ry) = (cx, cy);
    displace(source, &|x, y| {
        let (dx, dy) = ((x - cx) / rx, (y - cy) / ry);
        let d = (dx * dx + dy * dy).sqrt();
        if d >= 1.0 || d == 0.0 {
            return (x, y);
        }
        let bent = if amount >= 0.0 { d.asin() / (std::f32::consts::PI / 2.0) } else { (d * std::f32::consts::PI / 2.0).sin() };
        let t = d + (bent - d) * amount.abs();
        let k = t / d;
        (cx + dx * k * rx, cy + dy * k * ry)
    })
}

/// `Filters.Wave` (also Ripple).
pub fn wave(source: &Pixmap, amplitude: f32, wavelength_x: f32, wavelength_y: f32) -> Pixmap {
    let tau = 2.0 * std::f32::consts::PI;
    displace(source, &|x, y| (x + amplitude * (tau * y / wavelength_y).sin(), y + amplitude * (tau * x / wavelength_x).sin()))
}

/// `Filters.Polar`: rectangular to polar coordinates, or back.
pub fn polar(source: &Pixmap, to_polar: bool) -> Pixmap {
    let (w, h) = (source.width() as f32, source.height() as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let max_r = cx.min(cy);
    let pi = std::f32::consts::PI;
    displace(source, &|x, y| {
        if to_polar {
            let (dx, dy) = (x - cx, y - cy);
            let r = (dx * dx + dy * dy).sqrt() / max_r;
            let a = (dx.atan2(-dy) + pi) / (2.0 * pi);
            return (a * w, r * h);
        }
        let angle = x / w * 2.0 * pi - pi;
        let radius = y / h * max_r;
        (cx + angle.sin() * radius, cy - angle.cos() * radius)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vignette_darkens_only_the_ends_of_a_very_long_image() {
        let mut white = new_pixmap(50_000, 1);
        white.data_mut().fill(255);
        let out = Px::of(&vignette(&white, 1.0, 0.6));
        assert_eq!(out.at(25_000, 0), 0xFFFF_FFFF);
        assert!(out.at(0, 0) & 0xFF < 8 && out.at(49_999, 0) & 0xFF < 8);
    }

    /// The red of `Filters.Pointillize` at cell size 5 and seed 1 on black, as the C# editor draws it.
    #[test]
    fn pointillize_draws_its_dots_as_skia_does() {
        let mut source = new_pixmap(12, 8);
        fill_pixmap(&mut source, Color::rgb(255, 100, 0).premultiplied());
        let out = pointillize(&source, 5, Color::BLACK, 1);
        let red: Vec<u8> = out.data().iter().step_by(4).copied().collect();
        #[rustfmt::skip]
        assert_eq!(red, [
            255, 255, 255, 255, 112, 32, 111, 127, 32, 0, 0, 0,
            255, 255, 255, 240, 60, 255, 255, 255, 239, 32, 0, 0,
            255, 251, 158, 32, 112, 255, 255, 255, 255, 130, 0, 0,
            255, 255, 239, 60, 183, 255, 255, 255, 255, 246, 32, 0,
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 112, 0,
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 112, 0,
            255, 255, 255, 255, 255, 255, 255, 255, 255, 240, 32, 0,
            192, 255, 255, 255, 255, 255, 249, 130, 128, 32, 0, 0,
        ]);
    }
}
