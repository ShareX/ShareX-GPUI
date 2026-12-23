//! Pixel effects for the effect annotations (blur, pixelate, highlight, magnify) and drop shadows.
//! All functions work on premultiplied tiny-skia pixmaps.

use sharex_annotate::{IntRect, Rgba8};
use tiny_skia::{IntSize, Pixmap, PremultipliedColorU8};

/// Gaussian blur with standard deviation `sigma`, approximated by three box blurs (as Skia does for large
/// sigmas). Edges are clamped, like `SKShaderTileMode.Clamp` padding in `BlurAnnotation`. The channels stay bytes
/// between the passes, as each pass rounds to whole values of at most 255, and the passes run in 16-bit lanes; each
/// channel is a rounded average of premultiplied pixels and rounding keeps their order, so no color passes its alpha.
pub fn gaussian_blur(src: &Pixmap, sigma: f32) -> Pixmap {
    if sigma <= 0.0 {
        return src.clone();
    }
    let radii: Vec<usize> = box_sizes(sigma, 3).into_iter().map(|b| (b - 1) / 2).filter(|&r| r > 0).collect();
    let Some(divides) = radii.iter().map(|&r| Divide::new((2 * r + 1) as u32)).collect::<Option<Vec<_>>>() else {
        return wide_gaussian_blur(src, sigma);
    };
    let (w, h) = (src.width() as usize, src.height() as usize);
    let mut buf = src.data().to_vec();
    let mut tmp = vec![0u8; buf.len()];
    for (&r, &d) in radii.iter().zip(&divides) {
        blur_h::<4>(&buf, &mut tmp, w, h, r, d);
        blur_v(&tmp, &mut buf, w * 4, h, w * h, r, d);
    }
    IntSize::from_wh(src.width(), src.height()).and_then(|size| Pixmap::from_vec(buf, size)).unwrap_or_else(|| src.clone())
}

/// [`gaussian_blur`] in 32-bit sums, for boxes too wide for [`Divide`] (a sigma over about 100).
fn wide_gaussian_blur(src: &Pixmap, sigma: f32) -> Pixmap {
    let mut out = src.clone();
    let boxes = box_sizes(sigma, 3);
    let (w, h) = (src.width() as usize, src.height() as usize);
    let pixels = src.pixels();
    let mut buf = vec![[0u32; 4]; w * h];
    par_rows(&mut buf, w, h, |y0, rows| {
        for (d, p) in rows.iter_mut().zip(&pixels[y0 * w..]) {
            *d = [p.red() as u32, p.green() as u32, p.blue() as u32, p.alpha() as u32];
        }
    });
    let mut tmp = buf.clone();
    for r in boxes {
        let r = (r - 1) / 2;
        box_blur_h(&buf, &mut tmp, w, h, r);
        box_blur_v(&tmp, &mut buf, w, h, r);
    }
    par_rows(out.pixels_mut(), w, h, |y0, rows| {
        for (dst, p) in rows.iter_mut().zip(&buf[y0 * w..]) {
            let a = p[3].min(255) as u8;
            *dst = PremultipliedColorU8::from_rgba(p[0].min(a as u32) as u8, p[1].min(a as u32) as u8, p[2].min(a as u32) as u8, a)
                .unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    });
    out
}

/// Runs `f(first_row, rows)` over bands of whole rows of a `w` x `h` buffer on the render thread pool, or on this
/// thread for buffers under 256K pixels, where waking the pool costs more than it saves. The bands are disjoint, so
/// each call writes only its own rows.
pub fn par_rows<T: Send>(data: &mut [T], w: usize, h: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    par_bands(data, w, h, w * h, f);
}

/// The fewest pixels of work [`par_bands`] hands to the thread pool; less runs on the calling thread.
pub const POOLED_PIXELS: usize = 256 * 1024;

/// [`par_rows`] over rows of `w` items each that hold `pixels` pixels of work in all. Bands of at least 32K pixels,
/// two per thread, so a thread that finishes early takes another.
pub fn par_bands<T: Send>(data: &mut [T], w: usize, h: usize, pixels: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    use rayon::prelude::*;
    let pool = if pixels < POOLED_PIXELS { None } else { pool() };
    let bands = pool.map_or(1, |pool| (pixels / (32 * 1024)).min(pool.current_num_threads() * 2).min(h));
    match pool {
        Some(pool) if bands > 1 => {
            let band = h.div_ceil(bands);
            pool.install(|| data.par_chunks_mut(band * w).enumerate().for_each(|(i, rows)| f(i * band, rows)));
        }
        _ => f(0, data),
    }
}

/// The threads that blur and composite, started on first use and asleep while idle; `None` if they couldn't be
/// started, and the work runs on the calling thread. At most six: these passes are bound by memory, and on a
/// 32-thread desktop a 1600 x 900 shadow took 1.25 ms on 6 threads, 1.37 ms on 8, 1.41 ms on 12 and 1.48 ms on all 32
/// (measured, `examples/bench_shadow.rs`).
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(6);
        rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("sharex-render-{i}")).build().ok()
    })
    .as_ref()
}

/// How far, in pixels, [`gaussian_blur`] reaches: the sum of its box radii.
pub fn blur_reach(sigma: f32) -> u32 {
    if sigma <= 0.0 {
        return 0;
    }
    box_sizes(sigma, 3).iter().map(|b| ((b - 1) / 2) as u32).sum()
}

/// Box sizes whose three passes approximate a Gaussian of `sigma` (Kovesi).
fn box_sizes(sigma: f32, n: usize) -> Vec<usize> {
    let w_ideal = ((12.0 * sigma * sigma / n as f32) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - (n as f32) * (wl * wl) as f32 - 4.0 * n as f32 * wl as f32 - 3.0 * n as f32) / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as usize;
    (0..n).map(|i| if i < m { wl.max(1) as usize } else { wu.max(1) as usize }).collect()
}

fn box_blur_h(src: &[[u32; 4]], dst: &mut [[u32; 4]], w: usize, h: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let div = (2 * r + 1) as u32;
    par_rows(dst, w, h, |y0, rows| {
        for (k, out) in rows.chunks_exact_mut(w).enumerate() {
            let y = y0 + k;
            let row = &src[y * w..(y + 1) * w];
            let mut acc = [0u32; 4];
            let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize];
            for i in -(r as isize)..=(r as isize) {
                let p = at(i);
                for c in 0..4 {
                    acc[c] += p[c];
                }
            }
            for (x, o) in out.iter_mut().enumerate() {
                *o = [(acc[0] + div / 2) / div, (acc[1] + div / 2) / div, (acc[2] + div / 2) / div, (acc[3] + div / 2) / div];
                let add = at(x as isize + r as isize + 1);
                let sub = at(x as isize - r as isize);
                for c in 0..4 {
                    acc[c] = acc[c] + add[c] - sub[c];
                }
            }
        }
    });
}

fn box_blur_v(src: &[[u32; 4]], dst: &mut [[u32; 4]], w: usize, h: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let div = (2 * r + 1) as u32;
    // Each band of rows keeps one running sum per column and slides it down, reading whole rows.
    par_rows(dst, w, h, |y0, rows| {
        let row = |i: isize| &src[i.clamp(0, h as isize - 1) as usize * w..][..w];
        let mut acc = vec![[0u32; 4]; w];
        for i in y0 as isize - r as isize..=y0 as isize + r as isize {
            for (a, p) in acc.iter_mut().zip(row(i)) {
                for c in 0..4 {
                    a[c] += p[c];
                }
            }
        }
        for (k, out) in rows.chunks_exact_mut(w).enumerate() {
            let y = (y0 + k) as isize;
            for (o, a) in out.iter_mut().zip(&acc) {
                *o = [(a[0] + div / 2) / div, (a[1] + div / 2) / div, (a[2] + div / 2) / div, (a[3] + div / 2) / div];
            }
            let (add, sub) = (row(y + r as isize + 1), row(y - r as isize));
            for ((a, p), q) in acc.iter_mut().zip(add).zip(sub) {
                for c in 0..4 {
                    a[c] = a[c] + p[c] - q[c];
                }
            }
        }
    });
}

/// The alpha channel of `src` blurred exactly as [`gaussian_blur`] blurs it, one byte per pixel. A drop shadow only
/// needs the coverage, so this moves a sixteenth of the memory. Each pass rounds to whole values of at most 255, so
/// bytes hold them without loss, and rows that are empty stay empty without being summed.
pub fn blur_alpha(src: &Pixmap, sigma: f32) -> Vec<u8> {
    let mut buf = Vec::new();
    alpha_into(src, &mut buf);
    blur_alpha_in_place(&mut buf, src.width() as usize, src.height() as usize, sigma, &mut Vec::new());
    buf
}

/// The alpha channel of `src` into `buf`, one byte per pixel.
pub fn alpha_into(src: &Pixmap, buf: &mut Vec<u8>) {
    let (w, h) = (src.width() as usize, src.height() as usize);
    buf.resize(w * h, 0);
    let pixels = src.pixels();
    par_rows(buf, w, h, |y0, rows| {
        for (b, p) in rows.iter_mut().zip(&pixels[y0 * w..]) {
            *b = p.alpha();
        }
    });
}

/// Blurs the `w` x `h` coverage in `buf` as [`blur_alpha`] does, with `tmp` for the passes in between: buffers kept
/// from an earlier call are reused, so a shadow redrawn every frame doesn't fault in fresh memory each time.
pub fn blur_alpha_in_place(buf: &mut [u8], w: usize, h: usize, sigma: f32, tmp: &mut Vec<u8>) {
    if sigma <= 0.0 {
        return;
    }
    tmp.resize(w * h, 0);
    let (buf, tmp) = (&mut buf[..w * h], &mut tmp[..w * h]);
    for r in box_sizes(sigma, 3) {
        let r = (r - 1) / 2;
        if r == 0 {
            continue;
        }
        match Divide::new((2 * r + 1) as u32) {
            Some(d) => {
                blur_h::<1>(buf, tmp, w, h, r, d);
                blur_v(tmp, buf, w, h, w * h, r, d);
            }
            None => {
                wide_alpha_blur_h(buf, tmp, w, h, r);
                wide_alpha_blur_v(tmp, buf, w, h, r);
            }
        }
    }
}

/// The rounded average `(sum + div / 2) / div` of a window of `div` bytes in 16-bit lanes, as the high half of a
/// multiply and a shift, which SSE2 and NEON do eight lanes at a time in the vertical pass, where they can't look up
/// a table. With
/// `n = sum + div / 2` and `m = ceil(2^(16 + s) / div)`, `n * m >> (16 + s)` is `n / div` whenever
/// `n * (m * div - 2^(16 + s)) < 2^(16 + s)`; `new` finds a shift for which that holds for every sum the window can
/// hold (up to `255 * div`). Every window up to 201 bytes has one (a blur of about 170 pixels); for some wider ones,
/// and all over 257 bytes, whose sums don't fit 16 bits, it gives `None` and the passes look the average up instead.
#[derive(Clone, Copy)]
struct Divide {
    half: u16,
    m: u16,
    s: u32,
}

impl Divide {
    fn new(div: u32) -> Option<Self> {
        let (div, max) = (div as u64, 255 * div as u64 + div as u64 / 2);
        if max > u16::MAX as u64 {
            return None;
        }
        (0..16).rev().find_map(|s| {
            let m = (1u64 << (16 + s)).div_ceil(div);
            let error = m * div - (1u64 << (16 + s));
            (m <= u16::MAX as u64 && max * error < 1 << (16 + s)).then_some(Self { half: (div / 2) as u16, m: m as u16, s })
        })
    }

    #[inline(always)]
    fn apply(self, sum: u16) -> u8 {
        ((((sum + self.half) as u32 * self.m as u32) >> 16) as u16 >> self.s) as u8
    }
}

/// The horizontal pass over rows of `w` pixels of `N` channels each.
fn blur_h<const N: usize>(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, d: Divide) {
    par_bands(dst, w * N, h, w * h, |y0, rows| {
        // The row with its first pixel repeated `r` times before it and its last `r + 1` times after, so the window
        // slides over it without clamping.
        let mut padded = vec![[0u8; N]; w + 2 * r + 1];
        for (row, out) in src[y0 * w * N..].chunks_exact(w * N).zip(rows.chunks_exact_mut(w * N)) {
            if row.iter().all(|&v| v == 0) {
                out.fill(0);
                continue;
            }
            let (row, out) = (row.as_chunks::<N>().0, out.as_chunks_mut::<N>().0);
            padded[..r].fill(row[0]);
            padded[r..r + w].copy_from_slice(row);
            padded[r + w..].fill(row[w - 1]);
            slide_pixels(&padded, out, r, d);
        }
    });
}

/// One padded row of the horizontal pass: the window sums of each channel, averaged into `out`.
#[inline(never)]
fn slide_pixels<const N: usize>(padded: &[[u8; N]], out: &mut [[u8; N]], r: usize, d: Divide) {
    let mut acc = [0u16; N];
    for p in &padded[..=2 * r] {
        for (a, &v) in acc.iter_mut().zip(p) {
            *a += v as u16;
        }
    }
    for ((o, add), sub) in out.iter_mut().zip(&padded[2 * r + 1..]).zip(padded) {
        for (((o, a), &p), &q) in o.iter_mut().zip(acc.iter_mut()).zip(add).zip(sub) {
            *o = d.apply(*a);
            *a = *a + p as u16 - q as u16;
        }
    }
}

/// The vertical pass over `h` rows of `row` bytes, holding `pixels` pixels in all.
fn blur_v(src: &[u8], dst: &mut [u8], row: usize, h: usize, pixels: usize, r: usize, d: Divide) {
    par_bands(dst, row, h, pixels, |y0, rows| {
        let line = |i: isize| &src[i.clamp(0, h as isize - 1) as usize * row..][..row];
        let mut acc = vec![0u16; row];
        for i in y0 as isize - r as isize..=y0 as isize + r as isize {
            for (a, &p) in acc.iter_mut().zip(line(i)) {
                *a += p as u16;
            }
        }
        for (k, out) in rows.chunks_exact_mut(row).enumerate() {
            let y = (y0 + k) as isize;
            slide_row(out, &mut acc, line(y + r as isize + 1), line(y - r as isize), d);
        }
    });
}

/// One row of the vertical pass: the column sums averaged into `out`, then moved down a row. A function of its own so
/// the compiler knows the slices don't overlap, and vectorizes it.
#[inline(never)]
fn slide_row(out: &mut [u8], acc: &mut [u16], add: &[u8], sub: &[u8], d: Divide) {
    for (((o, a), &p), &q) in out.iter_mut().zip(acc).zip(add).zip(sub) {
        *o = d.apply(*a);
        *a = *a + p as u16 - q as u16;
    }
}

/// The rounded average of a window of `2r + 1` bytes for every possible sum, for windows too wide for [`Divide`].
fn averages(r: usize) -> Vec<u8> {
    let div = (2 * r + 1) as u32;
    (0..=255 * div).map(|sum| ((sum + div / 2) / div) as u8).collect()
}

fn wide_alpha_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let avg = averages(r);
    par_rows(dst, w, h, |y0, rows| {
        for (k, out) in rows.chunks_exact_mut(w).enumerate() {
            let row = &src[(y0 + k) * w..][..w];
            if row.iter().all(|&v| v == 0) {
                out.fill(0);
                continue;
            }
            let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize] as u32;
            let mut acc: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for (x, o) in out.iter_mut().enumerate() {
                *o = avg[acc as usize];
                acc = acc + at(x as isize + r as isize + 1) - at(x as isize - r as isize);
            }
        }
    });
}

fn wide_alpha_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let avg = averages(r);
    par_rows(dst, w, h, |y0, rows| {
        let row = |i: isize| &src[i.clamp(0, h as isize - 1) as usize * w..][..w];
        let mut acc = vec![0u32; w];
        for i in y0 as isize - r as isize..=y0 as isize + r as isize {
            for (a, &p) in acc.iter_mut().zip(row(i)) {
                *a += p as u32;
            }
        }
        for (k, out) in rows.chunks_exact_mut(w).enumerate() {
            let y = (y0 + k) as isize;
            for (o, &a) in out.iter_mut().zip(&acc) {
                *o = avg[a as usize];
            }
            let (add, sub) = (row(y + r as isize + 1), row(y - r as isize));
            for ((a, &p), &q) in acc.iter_mut().zip(add).zip(sub) {
                *a = *a + p as u32 - q as u32;
            }
        }
    });
}

/// Copies `rect` (clamped to the pixmap) out of `src`.
pub fn crop(src: &Pixmap, rect: IntRect) -> Option<(Pixmap, IntRect)> {
    let bounds = IntRect { x: 0, y: 0, width: src.width(), height: src.height() };
    let r = rect.intersect(&bounds)?;
    let mut out = Pixmap::new(r.width, r.height)?;
    let sw = src.width() as usize;
    let src_px = src.pixels();
    let dst_px = out.pixels_mut();
    for y in 0..r.height as usize {
        let s = (r.y as usize + y) * sw + r.x as usize;
        dst_px[y * r.width as usize..(y + 1) * r.width as usize].copy_from_slice(&src_px[s..s + r.width as usize]);
    }
    Some((out, r))
}

fn bilinear(src: &Pixmap, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (src.width() as i32, src.height() as i32);
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let px = src.pixels();
    let get = |xx: i32, yy: i32| {
        let p = px[(yy.clamp(0, h - 1) * w + xx.clamp(0, w - 1)) as usize];
        [p.red() as f32, p.green() as f32, p.blue() as f32, p.alpha() as f32]
    };
    let (a, b, c, d) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
    let mut out = [0.0; 4];
    for i in 0..4 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        out[i] = top + (bottom - top) * fy;
    }
    out
}

/// The whole pixels of a pixelate's cell edge for `pixel_size`.
fn pixel_cell(pixel_size: f32) -> u32 {
    pixel_size.max(1.0) as u32
}

/// `bounds` grown out to whole pixelate cells of `pixel_size`, which start at image pixel (0, 0). Pixelating that area
/// of the image gives the same cells, pixel for pixel, as pixelating the whole image, so a pixelate shows the same
/// blocks at rest as while it is dragged over the whole-image copy.
pub fn pixelate_bounds(bounds: IntRect, pixel_size: f32) -> IntRect {
    let size = pixel_cell(pixel_size) as i64;
    let down = |v: i32| (v as i64).div_euclid(size) * size;
    let up = |v: i32| -(-(v as i64)).div_euclid(size) * size;
    let pin = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64);
    let (x, y) = (pin(down(bounds.x)), pin(down(bounds.y)));
    let (r, b) = (pin(up(bounds.right())), pin(up(bounds.bottom())));
    IntRect { x: x as i32, y: y as i32, width: (r - x).min(u32::MAX as i64) as u32, height: (b - y).min(u32::MAX as i64) as u32 }
}

/// `PixelateAnnotation.UpdateEffect`: each cell of `pixel_size` pixels, from the pixmap's top left corner, filled with
/// the color at its centre (a linear downscale, then a nearest upscale). A cell cut by the right or bottom edge is
/// sampled at the centre of what is left of it. A cell's color reads only its own pixels, so a crop on cell edges
/// ([`pixelate_bounds`]) pixelates to the same cells as the whole image.
pub fn pixelate(src: &Pixmap, pixel_size: f32) -> Pixmap {
    let size = pixel_cell(pixel_size);
    let (w, h) = (src.width(), src.height());
    let sw = w.div_ceil(size);
    let sh = h.div_ceil(size);
    // The centre of cell `i` of `n` pixels' worth of cells: the middle of its pixels, the last one cut to the edge.
    let centre = |i: u32, n: u32| {
        let start = i * size;
        let end = (start + size).min(n);
        (start + end) as f32 / 2.0 - 0.5
    };
    let mut small = Vec::with_capacity((sw * sh) as usize);
    for y in 0..sh {
        for x in 0..sw {
            let c = bilinear(src, centre(x, w), centre(y, h));
            let a = c[3].round().clamp(0.0, 255.0) as u8;
            let ch = |v: f32| (v.round().clamp(0.0, 255.0) as u8).min(a);
            small.push(PremultipliedColorU8::from_rgba(ch(c[0]), ch(c[1]), ch(c[2]), a).unwrap_or(PremultipliedColorU8::TRANSPARENT));
        }
    }
    let mut out = Pixmap::new(w, h).unwrap();
    // The block column of each pixel column, worked out once rather than for every row.
    let columns: Vec<u32> = (0..w).map(|x| x / size).collect();
    par_rows(out.pixels_mut(), w as usize, h as usize, |y0, rows| {
        for (k, row) in rows.chunks_exact_mut(w as usize).enumerate() {
            let y = (y0 + k) as u32;
            let ty = y / size;
            let blocks = &small[(ty * sw) as usize..][..sw as usize];
            for (p, &tx) in row.iter_mut().zip(&columns) {
                *p = blocks[tx as usize];
            }
        }
    });
    out
}

/// `HighlightAnnotation.ApplyHighlightToBitmap`: each channel limited to the highlight color, blended by its alpha.
pub fn highlight(src: &Pixmap, color: Rgba8) -> Pixmap {
    let mut out = src.clone();
    if color.a == 0 {
        return out;
    }
    let alpha = color.a as i32;
    let limit = |v: u8, l: u8| -> u8 {
        let h = v.min(l);
        if alpha >= 255 {
            return h;
        }
        (v as i32 - (((v as i32 - h as i32) * alpha) + 127) / 255) as u8
    };
    let (w, h) = (out.width() as usize, out.height() as usize);
    par_rows(out.pixels_mut(), w, h, |_, rows| {
        for p in rows {
            // The source is premultiplied; ShareX works on straight colors of (mostly opaque) screenshots.
            let c = p.demultiply();
            let r = limit(c.red(), color.r);
            let g = limit(c.green(), color.g);
            let b = limit(c.blue(), color.b);
            *p = tiny_skia::ColorU8::from_rgba(r, g, b, c.alpha()).premultiply();
        }
    });
    out
}

/// A straight-alpha RGBA buffer into a premultiplied pixmap.
pub fn pixmap_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)?;
    let w = width as usize;
    par_rows(pixmap.pixels_mut(), w, height as usize, |y0, rows| {
        for (dst, &[r, g, b, a]) in rows.iter_mut().zip(rgba.get(y0 * w * 4..).unwrap_or_default().as_chunks::<4>().0) {
            *dst = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
        }
    });
    Some(pixmap)
}

/// [`pixmap_from_rgba`] of an image, a transparent pixel for one without a size.
pub fn pixmap_from_image(image: &image::RgbaImage) -> Option<Pixmap> {
    pixmap_from_rgba(image.width().max(1), image.height().max(1), image.as_raw())
}

/// A premultiplied pixmap into straight-alpha RGBA bytes.
pub fn rgba_from_pixmap(pixmap: &Pixmap) -> Vec<u8> {
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let mut out = vec![0u8; pixmap.data().len()];
    let pixels = pixmap.pixels();
    par_bands(&mut out, w * 4, h, w * h, |y0, rows| {
        for (o, p) in rows.as_chunks_mut::<4>().0.iter_mut().zip(&pixels[y0 * w..]) {
            let c = p.demultiply();
            *o = [c.red(), c.green(), c.blue(), c.alpha()];
        }
    });
    out
}

/// Skia's conversion from a blur radius to a Gaussian sigma (`SkBlurMask::ConvertRadiusToSigma`).
pub fn radius_to_sigma(radius: f32) -> f32 {
    if radius > 0.0 { 0.577_35 * radius + 0.5 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_uniform_color() {
        let mut p = Pixmap::new(20, 20).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(100, 150, 200, 255));
        let b = gaussian_blur(&p, 5.0);
        let c = b.pixel(10, 10).unwrap();
        assert_eq!((c.red(), c.green(), c.blue(), c.alpha()), (100, 150, 200, 255));
    }

    #[test]
    fn pixelate_makes_blocks() {
        let mut p = Pixmap::new(8, 8).unwrap();
        for (i, px) in p.pixels_mut().iter_mut().enumerate() {
            let v = (i * 4) as u8;
            *px = PremultipliedColorU8::from_rgba(v, v, v, 255).unwrap();
        }
        let out = pixelate(&p, 4.0);
        assert_eq!(out.pixel(0, 0), out.pixel(3, 3));
        assert_ne!(out.pixel(0, 0), out.pixel(4, 4));
    }

    #[test]
    fn highlight_limits_channels() {
        let mut p = Pixmap::new(1, 1).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(200, 200, 200, 255));
        let out = highlight(&p, Rgba8::rgb(0xFFFF00));
        let c = out.pixel(0, 0).unwrap();
        assert_eq!((c.red(), c.green(), c.blue()), (200, 200, 0));
    }
}

#[cfg(test)]
mod reach_tests {
    use super::*;

    #[test]
    fn region_blur_matches_whole_image_blur() {
        // A noisy image; blurring a padded crop gives the same pixels inside as blurring everything.
        let (w, h) = (120u32, 90u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| { let v = ((i * 7919) % 251) as u8; [v, v / 2, 255 - v, 255] }).collect();
        let src = pixmap_from_rgba(w, h, &rgba).unwrap();
        let sigma = 4.0;
        let full = gaussian_blur(&src, sigma);
        let inner = IntRect { x: 40, y: 30, width: 20, height: 15 };
        let reach = blur_reach(sigma) as i32;
        let padded = IntRect { x: inner.x - reach, y: inner.y - reach, width: inner.width + 2 * reach as u32, height: inner.height + 2 * reach as u32 };
        let (crop_px, at) = crop(&src, padded).unwrap();
        let part = gaussian_blur(&crop_px, sigma);
        for y in inner.y..inner.bottom() {
            for x in inner.x..inner.right() {
                let a = full.pixel(x as u32, y as u32).unwrap();
                let b = part.pixel((x - at.x) as u32, (y - at.y) as u32).unwrap();
                assert_eq!(a, b, "pixel {x},{y}");
            }
        }
    }
}

#[cfg(test)]
mod parallel_blur_tests {
    use super::*;

    /// The blur one row and one column at a time, as it was before it ran in bands.
    fn serial_blur(src: &Pixmap, sigma: f32) -> Vec<[u32; 4]> {
        let (w, h) = (src.width() as usize, src.height() as usize);
        let mut buf: Vec<[u32; 4]> = src.pixels().iter().map(|p| [p.red() as u32, p.green() as u32, p.blue() as u32, p.alpha() as u32]).collect();
        let mut tmp = buf.clone();
        for b in box_sizes(sigma, 3) {
            let r = (b - 1) / 2;
            let div = (2 * r + 1) as u32;
            for y in 0..h {
                let at = |i: isize| buf[y * w + i.clamp(0, w as isize - 1) as usize];
                for x in 0..w {
                    let mut acc = [0u32; 4];
                    for i in x as isize - r as isize..=x as isize + r as isize {
                        for c in 0..4 {
                            acc[c] += at(i)[c];
                        }
                    }
                    tmp[y * w + x] = acc.map(|v| (v + div / 2) / div);
                }
            }
            for x in 0..w {
                let at = |i: isize| tmp[i.clamp(0, h as isize - 1) as usize * w + x];
                for y in 0..h {
                    let mut acc = [0u32; 4];
                    for i in y as isize - r as isize..=y as isize + r as isize {
                        for c in 0..4 {
                            acc[c] += at(i)[c];
                        }
                    }
                    buf[y * w + x] = acc.map(|v| (v + div / 2) / div);
                }
            }
        }
        buf
    }

    #[test]
    fn banded_blur_matches_the_serial_blur() {
        // Large enough to run in bands on several threads.
        let (w, h) = (700u32, 500u32);
        let raw: Vec<u8> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x ^ y) % 256) as u8, 255]
        }).collect();
        let src = pixmap_from_rgba(w, h, &raw).unwrap();
        let expected = serial_blur(&src, 6.0);
        let got = gaussian_blur(&src, 6.0);
        for (g, e) in got.pixels().iter().zip(&expected) {
            assert_eq!([g.red() as u32, g.green() as u32, g.blue() as u32, g.alpha() as u32], *e);
        }
    }

    /// A pixmap whose alpha varies, with empty rows and runs (premultiplied, so the color follows the alpha).
    fn coverage_pattern(w: u32, h: u32) -> Pixmap {
        let raw: Vec<u8> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let a = if y % 9 == 4 || (x / 5) % 4 == 1 { 0 } else { ((x * 37 + y * 101 + (x * y) % 13) % 256) as u8 };
            [0, 0, 0, a]
        }).collect();
        pixmap_from_rgba(w, h, &raw).unwrap()
    }

    #[test]
    fn alpha_blur_matches_the_serial_blur() {
        // Tiny images, an odd width that leaves a ragged end, one large enough to run on the thread pool, and a sigma
        // whose boxes are too wide for 16-bit sums.
        let cases = [(1, 1, 3.0), (5, 3, 2.0), (3, 40, 6.0), (37, 29, 0.6), (37, 29, 4.0), (61, 23, 25.0), (37, 29, 160.0), (700, 500, 6.0)];
        for (w, h, sigma) in cases {
            let src = coverage_pattern(w, h);
            let expected: Vec<u8> = serial_blur(&src, sigma).iter().map(|p| p[3] as u8).collect();
            assert_eq!(blur_alpha(&src, sigma), expected, "{w} x {h}, sigma {sigma}");
        }
    }

    #[test]
    fn color_blur_matches_the_serial_blur() {
        // Colors over varying alpha, with transparent rows and runs, at the sizes `alpha_blur_matches_the_serial_blur`
        // tries, the last one with boxes too wide for 16-bit sums.
        let cases = [(1, 1, 3.0), (5, 3, 2.0), (3, 40, 6.0), (37, 29, 0.6), (61, 23, 25.0), (300, 200, 9.0), (37, 29, 160.0)];
        for (w, h, sigma) in cases {
            let raw: Vec<u8> = (0..w * h).flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let a = if y % 7 == 3 || (x / 4) % 5 == 2 { 0 } else { ((x * 53 + y * 29) % 256) as u8 };
                [(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x ^ y) % 256) as u8, a]
            }).collect();
            let src = pixmap_from_rgba(w, h, &raw).unwrap();
            let expected = serial_blur(&src, sigma);
            let got = gaussian_blur(&src, sigma);
            for (i, (g, e)) in got.pixels().iter().zip(&expected).enumerate() {
                assert_eq!([g.red() as u32, g.green() as u32, g.blue() as u32, g.alpha() as u32], *e, "{w} x {h}, sigma {sigma}, pixel {i}");
            }
        }
    }

    #[test]
    fn alpha_blur_reuses_dirty_buffers() {
        let src = coverage_pattern(61, 23);
        let (mut buf, mut tmp) = (vec![77u8; 10_000], vec![200u8; 3]);
        alpha_into(&src, &mut buf);
        blur_alpha_in_place(&mut buf, 61, 23, 5.0, &mut tmp);
        assert_eq!(buf, blur_alpha(&src, 5.0));
    }

    #[test]
    fn divide_matches_rounded_division() {
        for div in (3..=515u32).step_by(2) {
            let Some(d) = Divide::new(div) else {
                assert!(div > 201, "no 16-bit divide for {div}");
                continue;
            };
            for sum in 0..=255 * div {
                assert_eq!(d.apply(sum as u16) as u32, (sum + div / 2) / div, "{sum} / {div}");
            }
        }
    }
}
