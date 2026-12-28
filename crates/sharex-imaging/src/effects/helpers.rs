//! Pixel helpers shared by the effects (`ProceduralEffectHelper`, `DistortionEffectHelper`).

use image::{Rgba, RgbaImage};
use sharex_render::sk_canvas::Canvas;
use tiny_skia::{ColorU8, Pixmap, PixmapMut, PixmapPaint, PremultipliedColorU8, Rect, Transform};

pub type Px = [u8; 4];

pub const TRANSPARENT: Px = [0, 0, 0, 0];

thread_local! {
    static STRAIGHT_STORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the effect running on this thread is handed an unpremultiplied bitmap, as the Photo editor's smart filters
/// do (`SmartFilterFactory.LibraryFunc` converts with `ToUnpremul`): its raw bytes are then the straight colours, and
/// `SKBitmap.Pixels` reads and writes them as they are. The Image Editor's bitmaps are premultiplied (the default).
pub fn straight_store() -> bool {
    STRAIGHT_STORE.with(|s| s.get())
}

/// Runs `f` with [`straight_store`] set to `straight` on this thread, restoring it afterwards.
pub fn with_store<R>(straight: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            STRAIGHT_STORE.with(|s| s.set(self.0));
        }
    }
    let _restore = Restore(STRAIGHT_STORE.with(|s| s.replace(straight)));
    f()
}

pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smooth_step(edge0: f32, edge1: f32, value: f32) -> f32 {
    if (edge1 - edge0).abs() < 0.000_001 {
        return if value >= edge1 { 1.0 } else { 0.0 };
    }
    let t = clamp01((value - edge0) / (edge1 - edge0));
    t * t * (3.0 - 2.0 * t)
}

/// `ClampToByte`: clamped to 0..=255 and rounded like `MathF.Round`, halves to even, so results match the C# editor.
pub fn to_byte(v: f32) -> u8 {
    if v <= 0.0 {
        0
    } else if v >= 255.0 {
        255
    } else {
        round_half_even(v) as u8
    }
}

/// `MathF.Round(v)`: to the nearest whole number, halves to the even one.
pub fn round_half_even(v: f32) -> f32 {
    v.round_ties_even()
}

/// `Math.Round(double)`: halves to even.
pub fn round_half_even_f64(v: f64) -> f64 {
    v.round_ties_even()
}

/// `new SKColor(r, g, b, a)` from 0..1 floats through `ClampToByte(v * 255)`.
pub fn rgb01(r: f32, g: f32, b: f32, a: u8) -> Px {
    [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), a]
}

/// `PercentageToX` / `PercentageToY`: a percentage of the last pixel index.
pub fn percentage_to(length: u32, percentage: f32) -> f32 {
    percentage.clamp(0.0, 100.0) / 100.0 * length.saturating_sub(1) as f32
}

/// `WrapAngle`: radians into [0, 2pi).
pub fn wrap_angle(radians: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    let r = radians % two_pi;
    if r < 0.0 { r + two_pi } else { r }
}

/// The source pixels as a flat slice, for the per-pixel effects.
pub struct Src<'a> {
    pub px: &'a [Px],
    pub w: usize,
    pub h: usize,
}

impl<'a> Src<'a> {
    pub fn new(image: &'a RgbaImage) -> Self {
        Self { px: image.as_raw().as_chunks().0, w: image.width() as usize, h: image.height() as usize }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> Px {
        self.px[y * self.w + x]
    }

    /// `BilinearSample` (and `SampleClamped`): coordinates clamped to the image, straight channels interpolated.
    pub fn bilinear(&self, x: f32, y: f32) -> Px {
        self.bilinear_of(x, y, |c| c)
    }

    /// [`Src::bilinear`] of the pixels as `read` gives them.
    #[inline]
    pub fn bilinear_of(&self, x: f32, y: f32, read: impl Fn(Px) -> Px) -> Px {
        let right = (self.w - 1) as f32;
        let bottom = (self.h - 1) as f32;
        let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, right) };
        let y = if y.is_nan() { 0.0 } else { y.clamp(0.0, bottom) };
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = x - x0 as f32;
        let ty = y - y0 as f32;
        let c00 = read(self.at(x0, y0));
        let c10 = read(self.at(x1, y0));
        let c01 = read(self.at(x0, y1));
        let c11 = read(self.at(x1, y1));
        let mut out = [0u8; 4];
        for i in 0..4 {
            let top = lerp(c00[i] as f32, c10[i] as f32, tx);
            let bot = lerp(c01[i] as f32, c11[i] as f32, tx);
            out[i] = to_byte(lerp(top, bot, ty));
        }
        out
    }

    /// `SampleTransparent`: transparent outside the image, else bilinear.
    pub fn bilinear_or_transparent(&self, x: f32, y: f32) -> Px {
        if !(x >= 0.0 && x <= (self.w - 1) as f32 && y >= 0.0 && y <= (self.h - 1) as f32) {
            return TRANSPARENT;
        }
        self.bilinear(x, y)
    }
}

/// `MultiplyRgb`: scales the color channels, keeps alpha.
pub fn multiply_rgb(c: Px, factor: f32) -> Px {
    let f = factor.max(0.0);
    [to_byte(c[0] as f32 * f), to_byte(c[1] as f32 * f), to_byte(c[2] as f32 * f), c[3]]
}

/// `DistortionEffectHelper.Blend` and `AnalogEffectHelper.LerpColor`: per-channel interpolation, alpha included.
pub fn blend(from: Px, to: Px, amount: f32) -> Px {
    let t = clamp01(amount);
    std::array::from_fn(|i| to_byte(lerp(from[i] as f32, to[i] as f32, t)))
}

/// The largest image an effect makes: 1 GiB of pixels (16384 x 16384), here and in `sharex-image-effects`. Checked
/// before allocating, since a failed allocation aborts the process where a failed check is a panic
/// [`EffectDefinition::apply`](super::EffectDefinition::apply) turns into the unchanged image.
const MAX_IMAGE_BYTES: i64 = 1 << 30;

/// Whether a `w` x `h` RGBA image is within [`MAX_IMAGE_BYTES`].
pub fn fits(w: i64, h: i64) -> bool {
    w >= 0 && h >= 0 && w.saturating_mul(h).saturating_mul(4) <= MAX_IMAGE_BYTES
}

/// Fails the effect (a panic, caught by [`EffectDefinition::apply`](super::EffectDefinition::apply)) when a `w` x `h`
/// image would be negative or too large.
pub fn check_size(w: i64, h: i64) {
    assert!(fits(w, h), "an image of {w} x {h} is too large");
}

/// Builds the output image row by row, rows split over the CPU cores (`Parallel.For` over rows).
pub fn par_rows(w: usize, h: usize, f: impl Fn(usize, &mut [Px]) + Sync) -> RgbaImage {
    from_pixels(w as u32, h as u32, par_rows_px(w, h, f))
}

/// Builds `w` x `h` pixels row by row, rows split over the CPU cores (`Parallel.For` over rows). The worker threads
/// take the calling thread's [`straight_store`].
pub fn par_rows_px(w: usize, h: usize, f: impl Fn(usize, &mut [Px]) + Sync) -> Vec<Px> {
    check_size(w as i64, h as i64);
    let mut out = vec![TRANSPARENT; w * h];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(h.max(1));
    // Below about 64k pixels the threads cost more than they save.
    if threads <= 1 || w * h < 65_536 {
        for (y, row) in out.chunks_mut(w.max(1)).enumerate() {
            f(y, row);
        }
    } else {
        let rows_per = h.div_ceil(threads);
        let straight = straight_store();
        std::thread::scope(|s| {
            for (chunk_index, chunk) in out.chunks_mut(rows_per * w).enumerate() {
                let f = &f;
                s.spawn(move || {
                    with_store(straight, || {
                        for (i, row) in chunk.chunks_mut(w).enumerate() {
                            f(chunk_index * rows_per + i, row);
                        }
                    })
                });
            }
        });
    }
    out
}

/// The border of `border` pixels around a `w` x `h` image, as an image of the grown size: `f(x, y)` gives each pixel
/// of the border, and the inside, where the image goes, is left transparent.
pub fn border_pixels(w: i32, h: i32, border: i32, f: impl Fn(i32, i32) -> Px + Sync) -> RgbaImage {
    par_rows((w + border * 2) as usize, (h + border * 2) as usize, |y, row| {
        let y = y as i32;
        let beside = (border..border + h).contains(&y);
        for (x, out) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !(beside && (border..border + w).contains(&x)) {
                *out = f(x, y);
            }
        }
    })
}

pub fn from_pixels(w: u32, h: u32, px: Vec<Px>) -> RgbaImage {
    RgbaImage::from_raw(w, h, px.into_flattened()).expect("pixel count matches the size")
}

/// A transparent image of `w` x `h` (at least 1 x 1).
pub fn transparent(w: u32, h: u32) -> RgbaImage {
    RgbaImage::new(w.max(1), h.max(1))
}

/// A straight pixel premultiplied, as Skia stores it.
pub fn premultiply(c: Px) -> [u8; 4] {
    let p = ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    [p.red(), p.green(), p.blue(), p.alpha()]
}

/// A premultiplied pixel read back straight, as tiny-skia rounds it.
pub fn demultiply(p: PremultipliedColorU8) -> Px {
    let c = p.demultiply();
    [c.red(), c.green(), c.blue(), c.alpha()]
}

/// A premultiplied copy for drawing with tiny-skia.
pub fn to_pixmap(image: &RgbaImage) -> Pixmap {
    let mut pixmap = Pixmap::new(image.width().max(1), image.height().max(1)).expect("non-empty size");
    for (dst, src) in pixmap.pixels_mut().iter_mut().zip(image.pixels()) {
        let Rgba([r, g, b, a]) = *src;
        *dst = ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    pixmap
}

/// `image` as a premultiplied `SKBitmap` holds it and `SKBitmap.Pixels` reads it back, when it has a translucent
/// pixel (none when every pixel is opaque or transparent, which the round trip leaves alone): each colour premultiplied
/// as Skia rounds it (`SkMulDiv255Round`), then unpremultiplied by the raster pipeline (`unpremul`, `store_8888`).
/// A fully transparent pixel loses its colour.
pub fn premultiplied_round_trip(image: &RgbaImage) -> Option<RgbaImage> {
    if !image.pixels().any(|p| p.0[3] != 0 && p.0[3] != 255) {
        return None;
    }
    let mut out = image.clone();
    for p in out.pixels_mut() {
        p.0 = premultiplied_round_trip_px(p.0);
    }
    Some(out)
}

/// One pixel of [`premultiplied_round_trip`].
pub fn premultiplied_round_trip_px(c: Px) -> Px {
    const INV_255: f32 = 1.0 / 255.0;
    match c[3] {
        0 => TRANSPARENT,
        255 => c,
        a => {
            let scale = 1.0 / (a as f32 * INV_255);
            let ch = |v: u8| {
                let prod = v as u32 * a as u32 + 128;
                let pm = (prod + (prod >> 8)) >> 8;
                ((pm as f32 * INV_255 * scale).clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
            };
            [ch(c[0]), ch(c[1]), ch(c[2]), a]
        }
    }
}

/// A straight pixel stored premultiplied by Skia (`SkMulDiv255Round`) and read back straight, as a `SkiaPixelBuffer`
/// lock sees it; unchanged on an unpremultiplied bitmap ([`straight_store`]).
pub fn skia_round_trip(c: Px) -> Px {
    if straight_store() {
        return c;
    }
    let a = c[3];
    match a {
        0 => TRANSPARENT,
        255 => c,
        _ => {
            let un = |v: u8| {
                let prod = v as u32 * a as u32 + 128;
                let p = (prod + (prod >> 8)) >> 8;
                ((p as f32 * 255.0 / a as f32).round() as u32).min(255) as u8
            };
            [un(c[0]), un(c[1]), un(c[2]), a]
        }
    }
}

/// A straight-alpha copy of a tiny-skia pixmap.
pub fn from_pixmap(pixmap: &Pixmap) -> RgbaImage {
    let px = pixmap.pixels().iter().map(|&p| demultiply(p)).collect();
    from_pixels(pixmap.width(), pixmap.height(), px)
}

/// A transparent canvas for an effect's result (`new SKBitmap(w, h, source.ColorType, source.AlphaType)`): over
/// unpremultiplied pixels when the effect runs on an unpremultiplied bitmap ([`straight_store`]).
pub fn new_canvas(width: u32, height: u32) -> Canvas {
    if straight_store() {
        Canvas::new_unpremul(width, height)
    } else {
        Canvas::new(width, height)
    }
}

/// A canvas over a copy of `image` (`source.Copy()` drawn on with an `SKCanvas`): premultiplied as Skia rounds it, or
/// straight when the effect runs on an unpremultiplied bitmap ([`straight_store`]).
pub fn canvas_from_image(image: &RgbaImage) -> Canvas {
    let (w, h) = (image.width(), image.height());
    if straight_store() {
        let mut canvas = Canvas::new_unpremul(w, h);
        canvas.pixels_mut().copy_from_slice(&skia_pixels(image));
        return canvas;
    }
    let px = image.pixels().map(|p| premultiply(p.0)).collect();
    Canvas::from_pixels(w, h, px)
}

/// A tiny-skia view of a premultiplied canvas's pixels, to draw what the canvas does not (images, shaders, blurred
/// layers) in between its own draws.
pub fn canvas_pixmap(canvas: &mut Canvas) -> PixmapMut<'_> {
    assert!(!canvas.is_unpremul(), "tiny-skia draws premultiplied pixels");
    let (w, h) = (canvas.width(), canvas.height());
    PixmapMut::from_bytes(canvas.pixels_mut().as_flattened_mut(), w, h).expect("non-empty size")
}

/// A straight-alpha copy of a canvas's pixels.
pub fn from_canvas(canvas: &Canvas) -> RgbaImage {
    if canvas.is_unpremul() {
        return from_pixels(canvas.width(), canvas.height(), canvas.pixels().to_vec());
    }
    let px = canvas
        .pixels()
        .iter()
        .map(|&[r, g, b, a]| PremultipliedColorU8::from_rgba(r, g, b, a).map_or(TRANSPARENT, demultiply))
        .collect();
    from_pixels(canvas.width(), canvas.height(), px)
}

/// A pixmap filled with a straight-alpha color (`canvas.Clear(color)`).
pub fn filled_pixmap(w: u32, h: u32, color: Px) -> Pixmap {
    check_size(w as i64, h as i64);
    let mut pixmap = Pixmap::new(w.max(1), h.max(1)).expect("non-empty size");
    pixmap.fill(tiny_skia::Color::from_rgba8(color[0], color[1], color[2], color[3]));
    pixmap
}

/// Draws `src` with `transform` and bilinear filtering, source over.
pub fn draw(target: &mut Pixmap, src: &Pixmap, transform: Transform) {
    let paint = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    target.draw_pixmap(0, 0, src.as_ref(), &paint, transform, None);
}

/// Draws the `src_rect` part of `src` stretched over `dst_rect`, source over (`DrawBitmap(src, srcRect, dstRect)`
/// without a paint): SkiaSharp 3 samples it with `SKSamplingOptions.Default`, the nearest pixel, whatever the scale.
pub fn draw_rect(target: &mut Pixmap, src: &Pixmap, src_rect: Rect, dst_rect: Rect) {
    if src_rect.width() <= 0.0 || src_rect.height() <= 0.0 {
        return;
    }
    // The rectangle is filled without antialiasing: the pixels from its rounded left and top edges to its rounded
    // right and bottom ones (`SkScan::FillRect`). Each takes the source pixel under its centre through the inverse
    // of `SkMatrix::RectToRect(src, dst)`, as Skia's nearest sampler steps it (`SkBitmapProcStateAutoMapper`): the
    // row's first centre mapped in float, then fixed point (32.32 across, 16.16 down) biased one unit toward the
    // top left, so a centre that maps exactly onto a pixel edge takes the pixel before it. SkiaSharp's build maps the
    // row with a fused multiply-add and the first column without one (measured: either other way picks other pixels
    // where a centre lands within a float step of a pixel edge).
    let (tw, th) = (target.width() as i64, target.height() as i64);
    let round = |v: f32| (v + 0.5).floor() as i64;
    let (x0, x1) = (round(dst_rect.left()).max(0), round(dst_rect.right()).min(tw));
    let (y0, y1) = (round(dst_rect.top()).max(0), round(dst_rect.bottom()).min(th));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // `SkBitmapDevice::drawImageRect` first extracts the source rectangle rounded out, and maps into that subset.
    let (sw, sh) = (src.width() as i64, src.height() as i64);
    let (left, top) = (src_rect.left().floor().max(0.0), src_rect.top().floor().max(0.0));
    let (right, bottom) = ((src_rect.right().ceil() as i64).min(sw), (src_rect.bottom().ceil() as i64).min(sh));
    let (ox, oy) = (left as i64, top as i64);
    if ox >= right || oy >= bottom {
        return;
    }
    let (sub_w, sub_h) = (right - ox, bottom - oy);
    let (src_l, src_t) = (src_rect.left() - left, src_rect.top() - top);
    let sx = dst_rect.width() / (src_rect.right() - left - src_l);
    let sy = dst_rect.height() / (src_rect.bottom() - top - src_t);
    let tx = dst_rect.left() - src_l * sx;
    let ty = dst_rect.top() - src_t * sy;
    let (inv_x, inv_y) = (1.0 / sx, 1.0 / sy);
    let (inv_tx, inv_ty) = (-tx * inv_x, -ty * inv_y);
    let dx = (inv_x as f64 * 4_294_967_296.0) as i64;
    let src_px = src.pixels();
    let stride = target.width() as usize;
    let dst_px = target.pixels_mut();
    for y in y0..y1 {
        let fy = ((y as f32 + 0.5).mul_add(inv_y, inv_ty) * 65536.0) as i64 - 1;
        let sy = ((fy >> 16).clamp(0, sub_h - 1) + oy) as usize;
        let fx = (((x0 as f32 + 0.5) * inv_x + inv_tx) as f64 * 4_294_967_296.0) as i64 - 65536;
        for x in x0..x1 {
            let u = (fx + (x - x0) * dx) >> 32;
            let s = src_px[sy * sw as usize + (u.clamp(0, sub_w - 1) + ox) as usize];
            let d = &mut dst_px[y as usize * stride + x as usize];
            *d = src_over_premultiplied(s, *d);
        }
    }
}

/// Draws `src` through the affine matrix `m` (`[sx, kx, tx, ky, sy, ty]`, mapping source to target) with no paint
/// (`DrawBitmap(src, 0, 0)` under a canvas matrix): SkiaSharp 3 samples the nearest pixel and fills the mapped
/// rectangle without antialiasing. The rectangle's edges are walked as Skia's scan converter does (`SkEdge::setLine`
/// in 26.6 fixed point, truncated; x at each row's centre in 16.16, spans from the rounded left to the rounded right), and each
/// pixel takes the source pixel under its centre as `nofilter_affine` steps it (the row's first centre through the
/// inverse matrix, then 32.32 fixed point biased one unit toward the top left).
pub fn draw_affine_nearest(target: &mut Pixmap, src: &Pixmap, m: [f32; 6]) {
    let [sx, kx, tx, ky, sy, ty] = m;
    let (w, h) = (src.width() as f32, src.height() as f32);
    // `Affine_vpts`: (x sx + y kx) + tx.
    let map = |x: f32, y: f32| ((x * sx + y * kx) + tx, (x * ky + y * sy) + ty);
    let corners = [map(0.0, 0.0), map(w, 0.0), map(w, h), map(0.0, h)];
    // `SkMatrix::invert` of an affine matrix, in double.
    let det = sx as f64 * sy as f64 - kx as f64 * ky as f64;
    if det == 0.0 || !det.is_finite() {
        return;
    }
    let inv_det = 1.0 / det;
    let i_sx = (sy as f64 * inv_det) as f32;
    let i_kx = (-(kx as f64) * inv_det) as f32;
    let i_tx = ((kx as f64 * ty as f64 - sy as f64 * tx as f64) * inv_det) as f32;
    let i_ky = (-(ky as f64) * inv_det) as f32;
    let i_sy = (sx as f64 * inv_det) as f32;
    let i_ty = ((ky as f64 * tx as f64 - sx as f64 * ty as f64) * inv_det) as f32;
    let frac = |v: f32| (v as f64 * 4_294_967_296.0) as i64;
    let (dx, dy) = (frac(i_sx), frac(i_ky));

    // The edges in 26.6, as `SkEdge::setLine` keeps them: first and last row, x at the first row's centre, slope.
    struct Edge {
        first: i32,
        last: i32,
        x: i64,
        dx: i64,
    }
    // `int(p.fX * 64)`, truncated (Skia is built without `SK_RASTERIZE_EVEN_ROUNDING`).
    let fdot6 = |v: f32| (v * 64.0) as i32 as i64;
    let mut edges = Vec::new();
    for i in 0..4 {
        let (p0, p1) = (corners[i], corners[(i + 1) % 4]);
        let (mut x0, mut y0, mut x1, mut y1) = (fdot6(p0.0), fdot6(p0.1), fdot6(p1.0), fdot6(p1.1));
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        let (top, bot) = ((y0 + 32) >> 6, (y1 + 32) >> 6);
        if top == bot {
            continue;
        }
        let (ddx, ddy) = (x1 - x0, y1 - y0);
        // `SkFDot6Div`.
        let slope = if ddx == (ddx as i16) as i64 { (ddx << 16) / ddy } else { ((ddx << 16) / ddy).clamp(i32::MIN as i64, i32::MAX as i64) };
        let d = ((top << 6) + 32) - y0;
        let x = (x0 + ((slope * d) >> 16)) << 10;
        edges.push(Edge { first: top as i32, last: bot as i32 - 1, x, dx: slope });
    }
    let (tw, th) = (target.width() as i64, target.height() as i64);
    let (max_x, max_y) = (src.width() as i64 - 1, src.height() as i64 - 1);
    let src_px = src.pixels();
    let sw = src.width() as usize;
    let stride = target.width() as usize;
    let dst_px = target.pixels_mut();
    let first = edges.iter().map(|e| e.first).min().unwrap_or(0).max(0);
    let last = edges.iter().map(|e| e.last).max().unwrap_or(-1).min(th as i32 - 1);
    let mut xs = Vec::with_capacity(4);
    for y in first..=last {
        xs.clear();
        for e in &edges {
            if (e.first..=e.last).contains(&y) {
                xs.push((e.x + e.dx * (y - e.first) as i64 + 0x8000) >> 16);
            }
        }
        xs.sort_unstable();
        for span in xs.chunks_exact(2) {
            let (l, r) = (span[0].max(0), span[1].min(tw));
            if l >= r {
                continue;
            }
            let (px, py) = (l as f32 + 0.5, y as f32 + 0.5);
            // A skew close to singular makes the inverse huge; the fixed-point steps wrap as Skia's do instead of
            // overflowing, and the clamp picks an edge texel.
            let mut fx = frac(px * i_sx + (py * i_kx + i_tx)).wrapping_sub(65536);
            let mut fy = frac(px * i_ky + (py * i_sy + i_ty)).wrapping_sub(65536);
            for x in l..r {
                let (u, v) = ((fx >> 32).clamp(0, max_x) as usize, (fy >> 32).clamp(0, max_y) as usize);
                let d = &mut dst_px[y as usize * stride + x as usize];
                *d = src_over_premultiplied(src_px[v * sw + u], *d);
                fx = fx.wrapping_add(dx);
                fy = fy.wrapping_add(dy);
            }
        }
    }
}

/// Skia's source over of premultiplied 8-bit pixels: `s + d * (255 - sa) / 255`, rounded.
fn src_over_premultiplied(s: PremultipliedColorU8, d: PremultipliedColorU8) -> PremultipliedColorU8 {
    let sa = s.alpha();
    if sa == 255 {
        return s;
    }
    let inv = 255 - sa as u32;
    let m = |sc: u8, dc: u8| {
        let p = dc as u32 * inv + 128;
        (sc as u32 + ((p + (p >> 8)) >> 8)).min(255) as u8
    };
    PremultipliedColorU8::from_rgba(m(s.red(), d.red()), m(s.green(), d.green()), m(s.blue(), d.blue()), m(sa, d.alpha())).unwrap_or(s)
}

/// Source-over of a straight-alpha pixel onto another, both straight alpha.
pub fn over(dst: Px, src: Px) -> Px {
    let sa = src[3] as f32 / 255.0;
    if sa >= 1.0 {
        return src;
    }
    if sa <= 0.0 {
        return dst;
    }
    let da = dst[3] as f32 / 255.0;
    let oa = sa + da * (1.0 - sa);
    let mut out = [0u8; 4];
    for i in 0..3 {
        let c = (src[i] as f32 * sa + dst[i] as f32 * da * (1.0 - sa)) / oa;
        out[i] = c.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (oa * 255.0).round() as u8;
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// `ProceduralEffectHelper` and `AnalogEffectHelper`

/// `source.Pixels` of a premultiplied `SKBitmap`: the straight colors, with no color under zero alpha.
pub fn skia_pixels(image: &RgbaImage) -> Vec<Px> {
    if straight_store() {
        return Src::new(image).px.to_vec();
    }
    Src::new(image).px.iter().map(|&c| if c[3] == 0 { TRANSPARENT } else { c }).collect()
}

/// `MathF.Sqrt(w * w + h * h)` with the image's `int` width and height: the sum is exact (wrapping as C#'s does),
/// then made a float once.
pub fn diagonal_of(image: &RgbaImage) -> f32 {
    let (w, h) = (image.width() as i32, image.height() as i32);
    (w.wrapping_mul(w).wrapping_add(h.wrapping_mul(h)) as f32).sqrt()
}

/// The Sobel gradient magnitude of each value divided by `divisor`, edges clamped, in 0..1 (`PencilSketchImageEffect`
/// and `RemoveBackgroundImageEffect`).
pub fn sobel(gray: &[f32], w: usize, h: usize, divisor: f32) -> Vec<f32> {
    let mut edges = vec![0f32; gray.len()];
    for y in 0..h {
        let y0 = y.saturating_sub(1);
        let y2 = (y + 1).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(1);
            let x2 = (x + 1).min(w - 1);
            let g = |xx: usize, yy: usize| gray[yy * w + xx];
            let (tl, tc, tr) = (g(x0, y0), g(x, y0), g(x2, y0));
            let (ml, mr) = (g(x0, y), g(x2, y));
            let (bl, bc, br) = (g(x0, y2), g(x, y2), g(x2, y2));
            let gx = (-tl + tr) + (-2.0 * ml + 2.0 * mr) + (-bl + br);
            let gy = (-tl - 2.0 * tc - tr) + (bl + 2.0 * bc + br);
            edges[y * w + x] = ((gx * gx + gy * gy).sqrt() / divisor).clamp(0.0, 1.0);
        }
    }
    edges
}

/// `ProceduralEffectHelper.Hash01`.
pub fn hash01(x: i32, y: i32, seed: i32) -> f32 {
    let mut h: u32 = 2_166_136_261;
    h = (h ^ x as u32).wrapping_mul(16_777_619);
    h = (h ^ y as u32).wrapping_mul(16_777_619);
    h = (h ^ seed as u32).wrapping_mul(16_777_619);
    h ^= h >> 13;
    h = h.wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

pub fn fade(t: f32) -> f32 {
    t * t * t * ((t * ((t * 6.0) - 15.0)) + 10.0)
}

/// `ProceduralEffectHelper.ValueNoise`.
pub fn value_noise(x: f32, y: f32, seed: i32) -> f32 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = x0.wrapping_add(1);
    let y1 = y0.wrapping_add(1);
    let tx = fade(x - x0 as f32);
    let ty = fade(y - y0 as f32);
    let v00 = hash01(x0, y0, seed);
    let v10 = hash01(x1, y0, seed);
    let v01 = hash01(x0, y1, seed);
    let v11 = hash01(x1, y1, seed);
    let vx0 = lerp(v00, v10, tx);
    let vx1 = lerp(v01, v11, tx);
    lerp(vx0, vx1, ty)
}

/// `ProceduralEffectHelper.FractalNoise`.
pub fn fractal_noise(x: f32, y: f32, octaves: i32, lacunarity: f32, gain: f32, seed: i32) -> f32 {
    let mut value = 0.0;
    let mut amplitude = 1.0;
    let mut frequency = 1.0;
    let mut normalization = 0.0;
    for i in 0..octaves {
        value += value_noise(x * frequency, y * frequency, seed.wrapping_add(i.wrapping_mul(1619))) * amplitude;
        normalization += amplitude;
        frequency *= lacunarity;
        amplitude *= gain;
    }
    if normalization > 0.0 { value / normalization } else { 0.0 }
}

/// `AnalogEffectHelper.Luminance` (0..255).
pub fn luminance(c: Px) -> f32 {
    (0.2126 * c[0] as f32) + (0.7152 * c[1] as f32) + (0.0722 * c[2] as f32)
}

/// `AnalogEffectHelper.Luminance01`.
pub fn luminance01(c: Px) -> f32 {
    luminance(c) / 255.0
}

/// `AnalogEffectHelper.ApplyContrast`.
pub fn apply_contrast(value: f32, contrast: f32) -> f32 {
    clamp01((value - 0.5) * contrast + 0.5)
}

/// `AnalogEffectHelper.Screen`.
pub fn screen(base: f32, blend: f32) -> f32 {
    let (b, s) = (clamp01(base), clamp01(blend));
    1.0 - (1.0 - b) * (1.0 - s)
}

/// The xorshift step several effects draw their pseudo-random numbers with (C# `int` shifts: arithmetic right shift,
/// bits shifted out on the left dropped).
pub fn xorshift(state: &mut i32) {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
}

/// The next number of an [`xorshift`] generator, from 0 to 1.
pub fn next_float(state: &mut i32) -> f32 {
    xorshift(state);
    (*state & 0x7FFF_FFFF) as f32 / i32::MAX as f32
}

/// `Environment.ExpandEnvironmentVariables`: each `%NAME%` of a variable that exists is replaced by its value; other
/// text, and `%NAME%` of a variable that does not exist, is kept as it is (the closing `%` may open the next name).
pub fn expand_environment(text: &str) -> String {
    expand_environment_with(text, |name| if name.is_empty() || name.contains(['=', '\0']) { None } else { std::env::var(name).ok() })
}

pub fn expand_environment_with(text: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    while last < text.len() {
        let from = last + text[last..].chars().next().map_or(1, char::len_utf8);
        let Some(pos) = text[from..].find('%').map(|p| p + from) else { break };
        if text.as_bytes()[last] == b'%'
            && let Some(value) = lookup(&text[last + 1..pos])
        {
            result.push_str(&value);
            last = pos + 1;
            continue;
        }
        result.push_str(&text[last..pos]);
        last = pos;
    }
    result.push_str(&text[last.min(text.len())..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_variables_expand_like_dotnet() {
        let lookup = |name: &str| match name {
            "A" => Some("x".to_string()),
            "PATHY" => Some(r"C:\p".to_string()),
            _ => None,
        };
        let e = |s: &str| expand_environment_with(s, lookup);
        assert_eq!(e("%A%"), "x");
        assert_eq!(e("a%A%b%A%c"), "axbxc");
        assert_eq!(e(r"%PATHY%\f.png"), r"C:\p\f.png");
        assert_eq!(e("%NOPE%"), "%NOPE%");
        assert_eq!(e("%NOPE%A%"), "%NOPEx", "the closing % of a missing name opens the next one");
        assert_eq!(e("100%"), "100%");
        assert_eq!(e("%%A%"), "%x", "checked against .NET");
        assert_eq!(e("ü%A%ö"), "üxö");
        assert_eq!(e("%width"), "%width");
    }

    #[test]
    fn translucent_colours_read_back_as_skia_holds_them() {
        // Measured: SkiaSharp decodes these PNG colours premultiplied and `SKBitmap.Pixels` reads them back so.
        assert_eq!(premultiplied_round_trip_px([234, 215, 69, 128]), [233, 215, 70, 128]);
        assert_eq!(premultiplied_round_trip_px([240, 253, 65, 128]), [239, 253, 66, 128]);
        assert_eq!(premultiplied_round_trip_px([1, 2, 3, 0]), TRANSPARENT);
        assert_eq!(premultiplied_round_trip_px([1, 2, 3, 255]), [1, 2, 3, 255]);
        let opaque = RgbaImage::from_pixel(2, 2, image::Rgba([9, 8, 7, 255]));
        assert!(premultiplied_round_trip(&opaque).is_none(), "an opaque image is left as it is");
        let image = RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [234, 215, 69, 128] } else { [9, 8, 7, 255] }));
        let held = premultiplied_round_trip(&image).expect("a translucent pixel");
        assert_eq!((held.get_pixel(0, 0).0, held.get_pixel(1, 0).0), ([233, 215, 70, 128], [9, 8, 7, 255]));
    }

    #[test]
    fn hash_and_noise_match_the_csharp_helper() {
        // ProceduralEffectHelper.Hash01, computed with the C# integer math.
        assert_eq!(hash01(0, 0, 0), 10_206_123.0 / 16_777_215.0);
        assert_eq!(hash01(3, 4, 5), 2_456_268.0 / 16_777_215.0);
        assert_eq!(hash01(-7, 12, 6006), 2_914_861.0 / 16_777_215.0);
        assert!((value_noise(2.0, 3.0, 7) - hash01(2, 3, 7)).abs() < 1e-6, "noise at a lattice point is the hash");
        let f = fractal_noise(1.3, 2.7, 4, 2.0, 0.5, 42);
        assert!((0.0..=1.0).contains(&f));
    }

    #[test]
    fn rounding_matches_dotnet() {
        assert_eq!(to_byte(2.5), 2);
        assert_eq!(to_byte(3.5), 4);
        assert_eq!(to_byte(3.49), 3);
        assert_eq!(to_byte(-1.0), 0);
        assert_eq!(to_byte(300.0), 255);
    }

    #[test]
    fn bilinear_interpolates_and_clamps() {
        let img = from_pixels(2, 1, vec![[0, 0, 0, 255], [200, 100, 50, 255]]);
        let s = Src::new(&img);
        assert_eq!(s.bilinear(0.5, 0.0), [100, 50, 25, 255]);
        assert_eq!(s.bilinear(-5.0, 9.0), [0, 0, 0, 255]);
        assert_eq!(s.bilinear_or_transparent(-0.1, 0.0), TRANSPARENT);
    }

    #[test]
    fn par_rows_fills_every_row_in_order() {
        let img = par_rows(300, 300, |y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                *p = [x as u8, y as u8, 0, 255];
            }
        });
        assert_eq!(img.get_pixel(299, 299).0, [43, 43, 0, 255]);
        assert_eq!(img.get_pixel(5, 200).0, [5, 200, 0, 255]);
    }

    #[test]
    fn pixmap_round_trip_keeps_opaque_pixels() {
        let img = from_pixels(2, 1, vec![[10, 20, 30, 255], [0, 0, 0, 0]]);
        assert_eq!(from_pixmap(&to_pixmap(&img)), img);
    }

    #[test]
    fn over_blends_straight_alpha() {
        assert_eq!(over([0, 0, 255, 255], [255, 0, 0, 255]), [255, 0, 0, 255]);
        assert_eq!(over([0, 0, 255, 255], [255, 0, 0, 0]), [0, 0, 255, 255]);
        assert_eq!(over([0, 0, 0, 0], [255, 0, 0, 128]), [255, 0, 0, 128]);
    }
}
