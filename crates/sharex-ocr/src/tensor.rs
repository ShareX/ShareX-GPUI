//! Pixels into model inputs (`ImageTensor.cs`): the image drawn on white, scaled and cropped with the sampling Skia
//! uses in the C# engine (Catmull-Rom when enlarging; when shrinking, bilinear with linear mipmaps as Skia's float
//! pipeline draws it, [`Shrink`]), and written into NCHW tensors in the BGR channel order PaddleOCR models are trained
//! on.

use image::RgbaImage;
use sharex_onnx::catmull_rom_weights;

use crate::geometry::Point;

/// An opaque image, three bytes a pixel in B, G, R order.
pub(crate) struct BgrImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
    /// Its mipmap levels, built the first time a draw needs them and kept, as Skia keeps an image's: the recognizer
    /// shrinks every tall line from the same image.
    mips: std::sync::OnceLock<Vec<BgrImage>>,
}

impl BgrImage {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, data: vec![0; width * height * 3], mips: std::sync::OnceLock::new() }
    }

    fn mips(&self) -> &[BgrImage] {
        self.mips.get_or_init(|| build_mips(self))
    }

    fn pixel(&self, x: isize, y: isize) -> [f32; 3] {
        // Pixels outside the image repeat the edge (`SKShaderTileMode.Clamp`).
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        let i = (y * self.width + x) * 3;
        [self.data[i] as f32, self.data[i + 1] as f32, self.data[i + 2] as f32]
    }
}

/// Draws the image on white so transparent pixels read as background.
pub(crate) fn to_opaque_bgr(source: &RgbaImage) -> BgrImage {
    let mut result = BgrImage::new(source.width() as usize, source.height() as usize);
    for (out, px) in result.data.chunks_exact_mut(3).zip(source.pixels()) {
        let [r, g, b, a] = px.0;
        let a = a as u32;
        let over = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        out.copy_from_slice(&[over(b), over(g), over(r)]);
    }
    result
}

fn quantize(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// The source pixels and Catmull-Rom weights that make each output pixel along one axis when enlarging. Pixel
/// centres sit at half pixels, as in Skia.
fn axis_weights(src_len: usize, dst_len: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src_len as f32 / dst_len as f32;
    let clamp = |i: isize| i.clamp(0, src_len as isize - 1) as usize;
    (0..dst_len)
        .map(|i| {
            let mut taps: Vec<(usize, f32)> = Vec::new();
            let p = (i as f32 + 0.5) * scale - 0.5;
            let f = p.floor();
            for (k, w) in catmull_rom_weights(p - f).into_iter().enumerate() {
                let index = clamp(f as isize - 1 + k as isize);
                match taps.iter_mut().find(|(j, _)| *j == index) {
                    Some(tap) => tap.1 += w,
                    None => taps.push((index, w)),
                }
            }
            taps
        })
        .collect()
}

/// Scales the whole image to the given size.
pub(crate) fn resize(source: &BgrImage, width: usize, height: usize) -> BgrImage {
    if width < source.width || height < source.height {
        // `SKCanvas.DrawImage` into a rectangle: the inverse of `SkMatrix::RectToRect`'s scale.
        let inverse = Affine {
            a: 1.0 / (width as f32 / source.width as f32),
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 1.0 / (height as f32 / source.height as f32),
            f: 0.0,
        };
        return Shrink::new(source, inverse).draw(width, height);
    }
    let columns = axis_weights(source.width, width);
    let rows = axis_weights(source.height, height);
    // Rows first, into floats, then columns.
    let mut horizontal = vec![0.0f32; width * source.height * 3];
    for y in 0..source.height {
        let src_row = &source.data[y * source.width * 3..(y + 1) * source.width * 3];
        let dst_row = &mut horizontal[y * width * 3..(y + 1) * width * 3];
        for (x, taps) in columns.iter().enumerate() {
            let mut sum = [0.0f32; 3];
            for &(sx, w) in taps {
                for c in 0..3 {
                    sum[c] += src_row[sx * 3 + c] as f32 * w;
                }
            }
            dst_row[x * 3..x * 3 + 3].copy_from_slice(&sum);
        }
    }
    let mut result = BgrImage::new(width, height);
    for (y, taps) in rows.iter().enumerate() {
        let dst_row = &mut result.data[y * width * 3..(y + 1) * width * 3];
        for x in 0..width {
            let mut sum = [0.0f32; 3];
            for &(sy, w) in taps {
                let i = (sy * width + x) * 3;
                for c in 0..3 {
                    sum[c] += horizontal[i + c] * w;
                }
            }
            for c in 0..3 {
                dst_row[x * 3 + c] = quantize(sum[c]);
            }
        }
    }
    result
}

fn sample_cubic(source: &BgrImage, x: f32, y: f32) -> [f32; 3] {
    let (px, py) = (x - 0.5, y - 0.5);
    let (fx, fy) = (px.floor(), py.floor());
    let (wx, wy) = (catmull_rom_weights(px - fx), catmull_rom_weights(py - fy));
    let (ix, iy) = (fx as isize - 1, fy as isize - 1);
    let mut sum = [0.0f32; 3];
    for (dy, wy) in wy.into_iter().enumerate() {
        for (dx, wx) in wx.into_iter().enumerate() {
            let p = source.pixel(ix + dx as isize, iy + dy as isize);
            for c in 0..3 {
                sum[c] += p[c] * wx * wy;
            }
        }
    }
    sum
}

/// Draws the area inside a rectangle as an upright image of the given size, from its origin corner and the two edges
/// that become the x and y axes. The area is a rectangle, so this affine mapping is exact. Pixels outside the image
/// repeat the edge.
pub(crate) fn crop(source: &BgrImage, origin: Point, x_edge: Point, y_edge: Point, width: usize, height: usize) -> BgrImage {
    let x_step = Point::new(x_edge.x / width as f32, x_edge.y / width as f32);
    let y_step = Point::new(y_edge.x / height as f32, y_edge.y / height as f32);
    let downscale = x_edge.length() > width as f32 * 1.01 || y_edge.length() > height as f32 * 1.01;
    if downscale {
        // The shader's matrix maps the source onto the target, so Skia samples through its inverse: this mapping.
        let inverse = Affine { a: x_step.x, b: y_step.x, c: origin.x, d: x_step.y, e: y_step.y, f: origin.y };
        return Shrink::new(source, inverse).draw(width, height);
    }
    let mut result = BgrImage::new(width, height);
    let at = |u: f32, v: f32| Point::new(origin.x + x_step.x * u + y_step.x * v, origin.y + x_step.y * u + y_step.y * v);
    for j in 0..height {
        for i in 0..width {
            let p = at(i as f32 + 0.5, j as f32 + 0.5);
            let value = sample_cubic(source, p.x, p.y);
            let o = (j * width + i) * 3;
            for c in 0..3 {
                result.data[o + c] = quantize(value[c]);
            }
        }
    }
    result
}

/// A target pixel's place in the source: `x * a + (y * b + c)`, `x * d + (y * e + f)`, as Skia's matrix stages map it
/// (without fused multiply-adds, as SkiaSharp's x64 build runs them).
#[derive(Clone, Copy, Debug)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.a + (y * self.b + self.c), x * self.d + (y * self.e + self.f))
    }

    /// `Scale(sx, sy)` after this mapping (`SkMatrix::Concat(Scale, inverse)`).
    fn scaled(&self, sx: f32, sy: f32) -> Self {
        Affine { a: sx * self.a, b: sx * self.b, c: sx * self.c, d: sy * self.d, e: sy * self.e, f: sy * self.f }
    }
}

/// An image shrunk as Skia draws it with `SKFilterMode.Linear` and `SKMipmapMode.Linear` (`ImageTensor.GetSampling`)
/// in its float pipeline: `SkMipmapAccessor` picks the level from the inverse's scale, `-log2(scale) - 0.5`, so a
/// shrink to more than about 71% is plain bilinear on the image itself; smaller ones blend bilinear samples of the
/// two levels around it, built as `SkMipmap::Build` builds them. The same as `sharex-photo-editor`'s `resample`
/// (`MipChoice`), which is checked pixel for pixel against SkiaSharp, for three channels.
struct Shrink<'a> {
    base: &'a BgrImage,
    levels: &'a [BgrImage],
    /// The level sampled first (`None` for the image itself), and the mapping onto it.
    upper: Option<usize>,
    upper_inverse: Affine,
    /// The level below it, blended in with this weight, and the scale from the upper level onto it.
    lower: Option<(usize, f32)>,
    lower_scale: (f32, f32),
}

impl<'a> Shrink<'a> {
    fn new(base: &'a BgrImage, inverse: Affine) -> Self {
        let none = Shrink { base, levels: &[], upper: None, upper_inverse: inverse, lower: None, lower_scale: (1.0, 1.0) };
        let level = mip_level(&inverse);
        if level <= 0.0 {
            return none;
        }
        let num = level.floor() as usize;
        let weight = level - num as f32;
        let levels = base.mips();
        let upper = if num > 0 {
            if num > levels.len() {
                return none;
            }
            Some(num - 1)
        } else {
            None
        };
        let lower = (weight > 0.0 && num < levels.len()).then_some((num, weight));
        let (uw, uh) = upper.map_or((base.width, base.height), |i| (levels[i].width, levels[i].height));
        let upper_inverse = inverse.scaled(uw as f32 / base.width as f32, uh as f32 / base.height as f32);
        let lower_scale =
            lower.map_or((1.0, 1.0), |(i, _)| (levels[i].width as f32 / uw as f32, levels[i].height as f32 / uh as f32));
        Shrink { base, levels, upper, upper_inverse, lower, lower_scale }
    }

    fn sample(&self, x: usize, y: usize) -> [f32; 3] {
        let (ux, uy) = self.upper_inverse.map(x as f32 + 0.5, y as f32 + 0.5);
        let top = bilinear(self.upper.map_or(self.base, |i| &self.levels[i]), ux, uy);
        let Some((i, weight)) = self.lower else { return top };
        let low = bilinear(&self.levels[i], ux * self.lower_scale.0, uy * self.lower_scale.1);
        [0, 1, 2].map(|k| (low[k] - top[k]) * weight + top[k])
    }

    /// The opaque image drawn over the whole target: each pixel stored as `store_8888` rounds it.
    fn draw(&self, width: usize, height: usize) -> BgrImage {
        let mut result = BgrImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let value = self.sample(x, y);
                let o = (y * width + x) * 3;
                for c in 0..3 {
                    result.data[o + c] = (value[c].clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
                }
            }
        }
        result
    }
}

/// `SkMipmap::ComputeLevel` from the inverse's scale (its column lengths), with the -0.5 bias Skia sharpens by.
fn mip_level(inverse: &Affine) -> f32 {
    let (sx, sy) = (inverse.a.hypot(inverse.d), inverse.b.hypot(inverse.e));
    if !sx.is_finite() || !sy.is_finite() || sx <= 1.0 / 4096.0 || sy <= 1.0 / 4096.0 {
        return 0.0;
    }
    let scale = (1.0 / sx).min(1.0 / sy);
    if scale >= 1.0 || scale <= 0.0 || !scale.is_finite() {
        return 0.0;
    }
    (-scale.log2() - 0.5).max(0.0)
}

/// The levels `SkMipmap::Build` makes: each half the size (at least 1), from 2 or 3 taps per axis (3, weighted 1-2-1,
/// where the axis is odd), summed in integers and shifted down.
fn build_mips(base: &BgrImage) -> Vec<BgrImage> {
    let (mut w, mut h) = (base.width, base.height);
    if w <= 1 && h <= 1 {
        return Vec::new();
    }
    let count = usize::BITS - 1 - w.max(h).leading_zeros();
    let mut levels: Vec<BgrImage> = Vec::with_capacity(count as usize);
    let taps = |n: usize| if n == 1 { 1 } else if n & 1 == 1 { 3 } else { 2 };
    let weight = |i: usize, taps: usize| if taps == 3 && i == 1 { 2u16 } else { 1 };
    let total = |taps: usize| if taps == 3 { 4u32 } else { taps as u32 };
    for _ in 0..count {
        let prev = levels.last().map_or(base.data.as_slice(), |l| l.data.as_slice());
        let (tx, ty) = (taps(w), taps(h));
        let shift = (total(tx) * total(ty)).trailing_zeros();
        let mut level = BgrImage::new((w >> 1).max(1), (h >> 1).max(1));
        for y in 0..level.height {
            for x in 0..level.width {
                for k in 0..3 {
                    let mut sum = 0u16;
                    for j in 0..ty {
                        for i in 0..tx {
                            sum += weight(i, tx) * weight(j, ty) * prev[((2 * y + j) * w + 2 * x + i) * 3 + k] as u16;
                        }
                    }
                    level.data[(y * level.width + x) * 3 + k] = (sum >> shift) as u8;
                }
            }
        }
        (w, h) = (level.width, level.height);
        levels.push(level);
    }
    levels
}

/// Skia's float-pipeline `bilinear` stage with clamped edges: the four texels around the point, in 0 to 1.
fn bilinear(image: &BgrImage, cx: f32, cy: f32) -> [f32; 3] {
    let fract = |v: f32| v - v.floor();
    let (fx, fy) = (fract(cx + 0.5), fract(cy + 0.5));
    let mut out = [0f32; 3];
    for (py, wy) in [(-0.5, 1.0 - fy), (0.5, fy)] {
        for (px, wx) in [(-0.5, 1.0 - fx), (0.5, fx)] {
            let (ix, iy) = (clamp_index(cx + px, image.width), clamp_index(cy + py, image.height));
            let i = (iy * image.width + ix) * 3;
            let scale = wx * wy;
            for k in 0..3 {
                out[k] += scale * (image.data[i + k] as f32 * (1.0 / 255.0));
            }
        }
    }
    out
}

/// A coordinate clamped into `0..n` and truncated, as the clamp tile mode does (just under `n` at the far edge).
fn clamp_index(v: f32, n: usize) -> usize {
    let hi = f32::from_bits((n as f32).to_bits() - 1);
    let x = if v.is_nan() { hi } else { v.max(f32::MIN_POSITIVE).min(hi) };
    x as usize
}

/// Writes an image into one image of an NCHW tensor in BGR channel order. Columns past the image width are left as
/// they are (zero), which is how PaddleOCR pads recognition batches.
pub(crate) fn fill(tensor: &mut [f32], batch_index: usize, tensor_width: usize, tensor_height: usize, image: &BgrImage, mean: [f32; 3], std: [f32; 3]) {
    let plane = tensor_width * tensor_height;
    let image_offset = batch_index * plane * 3;
    let width = image.width.min(tensor_width);
    let height = image.height.min(tensor_height);
    let scale = std.map(|s| 1.0 / (255.0 * s));
    let offset = [mean[0] / std[0], mean[1] / std[1], mean[2] / std[2]];
    for y in 0..height {
        let row = image_offset + y * tensor_width;
        for x in 0..width {
            let p = (y * image.width + x) * 3;
            for c in 0..3 {
                tensor[row + x + plane * c] = image.data[p + c] as f32 * scale[c] - offset[c];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: usize, height: usize) -> BgrImage {
        let mut image = BgrImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let i = (y * width + x) * 3;
                image.data[i..i + 3].copy_from_slice(&[(x * 10) as u8, (y * 10) as u8, 128]);
            }
        }
        image
    }

    #[test]
    fn transparent_pixels_become_white() {
        let mut rgba = RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([255, 0, 0, 0]));
        rgba.put_pixel(1, 0, image::Rgba([255, 0, 0, 255]));
        assert_eq!(to_opaque_bgr(&rgba).data, [255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn resize_to_the_same_size_keeps_the_pixels() {
        let image = gradient(7, 5);
        assert_eq!(resize(&image, 7, 5).data, image.data);
    }

    #[test]
    fn halving_averages_pixel_pairs() {
        let mut image = BgrImage::new(4, 1);
        image.data = vec![0, 0, 0, 100, 100, 100, 200, 200, 200, 200, 200, 200];
        assert_eq!(resize(&image, 2, 1).data, [50, 50, 50, 200, 200, 200]);
    }

    #[test]
    fn a_slight_shrink_is_plain_bilinear() {
        // 10 to 9 pixels: level -log2(0.9) - 0.5 < 0, so no mipmap. The second pixel's centre lands at 1.667, a sixth
        // of a pixel past the centre of texel 1 (20) towards texel 2 (40).
        let mut image = BgrImage::new(10, 1);
        image.data = (0..10u8).flat_map(|x| [x * 20; 3]).collect();
        let out = resize(&image, 9, 1);
        assert_eq!(out.data[3], 23);
    }

    #[test]
    fn mip_levels_halve_with_one_two_one_taps_on_odd_sides() {
        let mut image = BgrImage::new(3, 2);
        image.data = [0u8, 40, 80, 120, 160, 200].iter().flat_map(|&v| [v; 3]).collect();
        let levels = build_mips(&image);
        assert_eq!(levels.len(), 1);
        assert_eq!((levels[0].width, levels[0].height), (1, 1));
        // (0 + 2*40 + 80 + 120 + 2*160 + 200) / 8.
        assert_eq!(levels[0].data, [100; 3]);
    }

    #[test]
    fn a_strong_shrink_blends_the_image_and_its_first_mip_level() {
        // 8 to 3 pixels: level -log2(3/8) - 0.5 = 0.915, so the image itself (upper) blended 91.5% towards its first
        // level (lower). A step from 0 to 255 after column 2: the first output pixel reads 0 from the image and 21 from
        // the level ([0, 127, 255, 255]), so the blend gives 19, unlike either one alone.
        let mut image = BgrImage::new(8, 8);
        image.data = (0..64u32).flat_map(|i| [if i % 8 < 3 { 0 } else { 255 }; 3]).collect();
        let level = mip_level(&Affine { a: 8.0 / 3.0, b: 0.0, c: 0.0, d: 0.0, e: 8.0 / 3.0, f: 0.0 });
        assert!((level - 0.915).abs() < 0.001, "{level}");
        assert_eq!(resize(&image, 3, 3).data[0], 19);
    }

    #[test]
    fn upright_crop_copies_pixels() {
        let image = gradient(8, 6);
        let crop = crop(&image, Point::new(2.0, 1.0), Point::new(3.0, 0.0), Point::new(0.0, 2.0), 3, 2);
        assert_eq!(&crop.data[0..3], &[20, 10, 128]);
        assert_eq!(&crop.data[crop.data.len() - 3..], &[40, 20, 128]);
    }

    #[test]
    fn fill_normalizes_bgr_planes_and_leaves_padding() {
        let mut image = BgrImage::new(1, 1);
        image.data = vec![255, 0, 51];
        let mut tensor = vec![0.0; 2 * 3];
        fill(&mut tensor, 0, 2, 1, &image, [0.5; 3], [0.5; 3]);
        assert_eq!(tensor[0], 1.0);
        assert_eq!(tensor[2], -1.0);
        assert!((tensor[4] - (51.0 / 127.5 - 1.0)).abs() < 1e-6);
        assert_eq!([tensor[1], tensor[3], tensor[5]], [0.0; 3]);
    }
}
