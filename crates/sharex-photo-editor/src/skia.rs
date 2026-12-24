//! Skia's bitmap draws as the C# compositor makes them: an unscaled premultiplied bitmap drawn onto another at a
//! whole-pixel offset with a blend mode and a paint alpha.
//!
//! Skia (SkiaSharp 3.119 on x64) draws Source Over with its sprite blitter (`SkBlitRow`: `S32A_Opaque_BlitRow32`
//! and `S32A_Blend_BlitRow32`) and every other mode with its raster pipeline. These are those formulas, from
//! `SkBlitRow_D32.cpp`, `SkColorPriv.h` and `SkRasterPipeline_opts.h`. Which modes run in 8 bits ("lowp") and
//! which in floats ("highp"), and which 8-bit division each uses, was measured against the C# output: Multiply,
//! Darken, Lighten, Difference, Exclusion, Overlay and Hard Light divide by 255 as `(v + 255) >> 8`; Screen and
//! Destination Over, In and Out divide exactly, rounding; the paint alpha scales the source with the first;
//! Color Burn, Color Dodge, Soft Light and the four non-separable modes run in floats. The 8-bit modes give the
//! same bytes as Skia. The float ones can differ by 1 where Skia uses fused multiply-adds and its approximate
//! reciprocal (`_mm256_rcp_ps`).

use tiny_skia::Pixmap;

/// The blend modes the compositor draws with Skia (`SKBlendMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkBlend {
    SrcOver,
    DstOver,
    DstIn,
    DstOut,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

/// Draws `source` onto `target` with its top-left at (`dx`, `dy`) (`SKCanvas.DrawBitmap(bitmap, x, y, paint)` with
/// the blend mode and the paint alpha byte).
pub fn draw(target: &mut Pixmap, source: &Pixmap, dx: i32, dy: i32, mode: SkBlend, alpha: u8) {
    let (tw, th) = (target.width() as i32, target.height() as i32);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (x0, x1) = (dx.max(0), (dx + sw).min(tw));
    let (y0, y1) = (dy.max(0), (dy + sh).min(th));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // `SkPaint::nothingToDraw`: these modes with a zero paint alpha leave the target as it is.
    if alpha == 0 && matches!(mode, SkBlend::SrcOver | SkBlend::DstOver | SkBlend::DstOut) {
        return;
    }
    let src = source.data();
    let pixel: fn([u8; 4], [u8; 4], SkBlend, u8) -> [u8; 4] = match mode {
        SkBlend::SrcOver => sprite_src_over,
        m if is_lowp(m) => lowp,
        _ => highp,
    };
    // Source Over of a transparent pixel leaves the target as it is (at any paint alpha the destination scale is
    // 256), so those are skipped: an empty layer costs a read of it.
    let skip_clear = mode == SkBlend::SrcOver;
    // Every pixel is blended on its own, so the rows are split over the CPU's threads with the same results.
    let row = tw as usize * 4;
    let rows = &mut target.data_mut()[y0 as usize * row..y1 as usize * row];
    let work = (x1 - x0) as usize * (y1 - y0) as usize;
    crate::imaging::par_chunks_mut_with_work(rows, row * 16, work, |start, chunk| {
        let first = y0 + (start / row) as i32;
        for (k, line) in chunk.chunks_exact_mut(row).enumerate() {
            let y = first + k as i32;
            let srow = &src[((y - dy) * sw) as usize * 4..];
            for x in x0..x1 {
                let si = (x - dx) as usize * 4;
                let s: [u8; 4] = srow[si..si + 4].try_into().expect("pixel");
                if skip_clear && s == [0; 4] {
                    continue;
                }
                let di = x as usize * 4;
                let d: [u8; 4] = line[di..di + 4].try_into().expect("pixel");
                line[di..di + 4].copy_from_slice(&pixel(s, d, mode, alpha));
            }
        }
    });
}

fn is_lowp(mode: SkBlend) -> bool {
    matches!(
        mode,
        SkBlend::Multiply
            | SkBlend::Darken
            | SkBlend::Lighten
            | SkBlend::Difference
            | SkBlend::Exclusion
            | SkBlend::HardLight
            | SkBlend::Overlay
            | SkBlend::Screen
            | SkBlend::DstOver
            | SkBlend::DstIn
            | SkBlend::DstOut
    )
}

/// `SkBlitRow`'s Source Over for premultiplied 32-bit pixels: `s + (d * (256 - sa)) >> 8` at full alpha
/// (`SkPMSrcOver`), `SkBlendARGB32` with a paint alpha.
pub(crate) fn sprite_src_over(s: [u8; 4], d: [u8; 4], _: SkBlend, alpha: u8) -> [u8; 4] {
    let sa = s[3] as u32;
    let mut out = [0u8; 4];
    if alpha == 255 {
        let k = 256 - sa;
        for c in 0..4 {
            out[c] = (s[c] as u32 + ((d[c] as u32 * k) >> 8)) as u8;
        }
    } else {
        let src_scale = alpha as u32 + 1;
        let prod = 0xFFFF - sa * src_scale;
        let dst_scale = (prod + (prod >> 8)) >> 8;
        for c in 0..4 {
            out[c] = (((s[c] as u32 * src_scale + d[c] as u32 * dst_scale) >> 8) & 0xFF) as u8;
        }
    }
    out
}

/// The 8-bit pipeline's division by 255 on x86: `(v + 255) >> 8`.
#[inline]
pub(crate) fn div255(v: u32) -> u32 {
    (v + 255) >> 8
}

/// The exact, rounding division by 255 the Porter-Duff modes and Screen use.
#[inline]
pub(crate) fn div255_accurate(v: u32) -> u32 {
    (v + 127) / 255
}

fn lowp(s: [u8; 4], d: [u8; 4], mode: SkBlend, alpha: u8) -> [u8; 4] {
    let mut s = s.map(|c| c as u32);
    if alpha != 255 {
        // scale_1_float: the paint alpha as 8 bits, `(f * 255 + 0.5)`.
        let c = ((alpha as f32 / 255.0) * 255.0 + 0.5) as u32;
        s = s.map(|v| div255(v * c));
    }
    let d = d.map(|c| c as u32);
    let (sa, da) = (s[3], d[3]);
    let inv = |v: u32| 255 - v;
    // Modes that apply the same formula to alpha.
    let all = |f: &dyn Fn(u32, u32) -> u32| [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2]), f(sa, da)];
    // Modes that blend the color and take alpha from Source Over.
    let color = |f: &dyn Fn(u32, u32) -> u32| [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2]), sa + div255(da * inv(sa))];
    // Hard Light and Overlay: twice the product in the dark half, else `sa * da - 2 * (sa - s) * (da - d)`. That is
    // multiplied out, so that a color above its alpha, as resampling can leave one, does not go below zero on the way.
    let hard = |s: u32, d: u32, dark: bool| {
        let v = s * inv(da) + d * inv(sa);
        div255(if dark { v + 2 * s * d } else { v + 2 * (sa * d + s * da) - 2 * s * d - sa * da })
    };
    let out = match mode {
        SkBlend::DstOver => all(&|s, d| d + div255_accurate(s * inv(da))),
        SkBlend::DstIn => all(&|_, d| div255_accurate(d * sa)),
        SkBlend::DstOut => all(&|_, d| div255_accurate(d * inv(sa))),
        SkBlend::Screen => all(&|s, d| s + d - div255_accurate(s * d)),
        SkBlend::Multiply => all(&|s, d| div255(s * inv(da) + d * inv(sa) + s * d)),
        SkBlend::Darken => color(&|s, d| s + d - div255((s * da).max(d * sa))),
        SkBlend::Lighten => color(&|s, d| s + d - div255((s * da).min(d * sa))),
        SkBlend::Difference => color(&|s, d| s + d - 2 * div255((s * da).min(d * sa))),
        SkBlend::Exclusion => color(&|s, d| s + d - 2 * div255(s * d)),
        SkBlend::HardLight => color(&|s, d| hard(s, d, 2 * s <= sa)),
        SkBlend::Overlay => color(&|s, d| hard(s, d, 2 * d <= da)),
        _ => unreachable!("not an 8-bit mode"),
    };
    out.map(|v| v.min(255) as u8)
}

fn highp(s: [u8; 4], d: [u8; 4], mode: SkBlend, alpha: u8) -> [u8; 4] {
    let mut s = s.map(|c| c as f32 * (1.0 / 255.0));
    if alpha != 255 {
        // The paint alpha as SkColor4f holds it: the byte times 1/255.
        let f = alpha as f32 * (1.0 / 255.0);
        s = s.map(|v| v * f);
    }
    let d = d.map(|c| c as f32 * (1.0 / 255.0));
    let (sa, da) = (s[3], d[3]);
    let inv = |v: f32| 1.0 - v;
    let src_over_alpha = da * inv(sa) + sa;
    let color = |f: &dyn Fn(f32, f32) -> f32| [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2]), src_over_alpha];
    let out = match mode {
        SkBlend::ColorBurn => color(&|s, d| {
            if d == da {
                d + s * inv(da)
            } else if s == 0.0 {
                d * inv(sa)
            } else {
                sa * (da - da.min((da - d) * sa / s)) + s * inv(da) + d * inv(sa)
            }
        }),
        SkBlend::ColorDodge => color(&|s, d| {
            if d == 0.0 {
                s * inv(da)
            } else if s == sa {
                s + d * inv(sa)
            } else {
                sa * da.min((d * sa) / (sa - s)) + s * inv(da) + d * inv(sa)
            }
        }),
        SkBlend::SoftLight => color(&|s, d| {
            let m = if da > 0.0 { d / da } else { 0.0 };
            let s2 = 2.0 * s;
            let m4 = 4.0 * m;
            let dark_src = d * (sa + (s2 - sa) * (1.0 - m));
            let dark_dst = (m4 * m4 + m4) * (m - 1.0) + 7.0 * m;
            let lite_dst = m.sqrt() - m;
            let lite_src = d * sa + da * (s2 - sa) * if 4.0 * d <= da { dark_dst } else { lite_dst };
            s * inv(da) + d * inv(sa) + if s2 <= sa { dark_src } else { lite_src }
        }),
        SkBlend::Hue | SkBlend::Saturation | SkBlend::Color | SkBlend::Luminosity => non_separable(mode, s, d),
        _ => unreachable!("not a float mode"),
    };
    out.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8)
}

fn lum(r: f32, g: f32, b: f32) -> f32 {
    r * 0.30 + (g * 0.59 + b * 0.11)
}

fn sat(r: f32, g: f32, b: f32) -> f32 {
    r.max(g.max(b)) - r.min(g.min(b))
}

fn set_sat(c: &mut [f32; 3], s: f32) {
    let mn = c[0].min(c[1].min(c[2]));
    let mx = c[0].max(c[1].max(c[2]));
    let range = mx - mn;
    for v in c.iter_mut() {
        *v = if range == 0.0 { 0.0 } else { (*v - mn) * s / range };
    }
}

fn set_lum(c: &mut [f32; 3], l: f32) {
    let diff = l - lum(c[0], c[1], c[2]);
    for v in c.iter_mut() {
        *v += diff;
    }
}

fn clip_color(c: &mut [f32; 3], a: f32) {
    let mn = c[0].min(c[1].min(c[2]));
    let mx = c[0].max(c[1].max(c[2]));
    let l = lum(c[0], c[1], c[2]);
    let mn_scale = l * (1.0 / (l - mn));
    let mx_scale = (a - l) * (1.0 / (mx - l));
    let clip_low = mn < 0.0 && l != mn;
    let clip_high = mx > a && l != mx;
    for v in c.iter_mut() {
        if clip_low {
            *v = mn_scale * (*v - l) + l;
        }
        if clip_high {
            *v = mx_scale * (*v - l) + l;
        }
        *v = v.max(0.0);
    }
}

/// Skia's `hue`, `saturation`, `color` and `luminosity` stages, on premultiplied color.
fn non_separable(mode: SkBlend, s: [f32; 4], d: [f32; 4]) -> [f32; 4] {
    let (sa, da) = (s[3], d[3]);
    let (r, g, b) = (s[0], s[1], s[2]);
    let (dr, dg, db) = (d[0], d[1], d[2]);
    let mut c = match mode {
        SkBlend::Hue => {
            let mut c = [r * sa, g * sa, b * sa];
            set_sat(&mut c, sat(dr, dg, db) * sa);
            set_lum(&mut c, lum(dr, dg, db) * sa);
            c
        }
        SkBlend::Saturation => {
            let mut c = [dr * sa, dg * sa, db * sa];
            set_sat(&mut c, sat(r, g, b) * da);
            set_lum(&mut c, lum(dr, dg, db) * sa);
            c
        }
        SkBlend::Color => {
            let mut c = [r * da, g * da, b * da];
            set_lum(&mut c, lum(dr, dg, db) * sa);
            c
        }
        _ => {
            let mut c = [dr * sa, dg * sa, db * sa];
            set_lum(&mut c, lum(r, g, b) * da);
            c
        }
    };
    clip_color(&mut c, sa * da);
    let inv = |v: f32| 1.0 - v;
    [
        r * inv(da) + dr * inv(sa) + c[0],
        g * inv(da) + dg * inv(sa) + c[1],
        b * inv(da) + db * inv(sa) + c[2],
        sa + da - sa * da,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_draw_on_threads_blends_every_pixel_as_one_by_one() {
        // Over the threshold for threads, with transparent, translucent and opaque source pixels, offset and clipped.
        let premul = |w: u32, h: u32, seed: u32| {
            let mut p = Pixmap::new(w, h).unwrap();
            for (i, px) in p.data_mut().chunks_exact_mut(4).enumerate() {
                let i = (i as u32).wrapping_mul(2_654_435_761u32.wrapping_add(seed));
                let a = [0u32, 0, 37, 128, 255, 255][(i >> 7) as usize % 6];
                let c = |k: u32| (((i >> k) & 255) * a / 255) as u8;
                px.copy_from_slice(&[c(3), c(11), c(19), a as u8]);
            }
            p
        };
        let (target, source) = (premul(640, 420, 1), premul(600, 400, 7));
        let modes = [SkBlend::SrcOver, SkBlend::DstIn, SkBlend::DstOut, SkBlend::Multiply, SkBlend::Screen, SkBlend::Overlay, SkBlend::SoftLight, SkBlend::Hue];
        for mode in modes {
            for alpha in [255u8, 200, 1] {
                let (dx, dy) = (70, -15);
                let mut drawn = target.clone();
                draw(&mut drawn, &source, dx, dy, mode, alpha);
                let pixel: fn([u8; 4], [u8; 4], SkBlend, u8) -> [u8; 4] = match mode {
                    SkBlend::SrcOver => sprite_src_over,
                    m if is_lowp(m) => lowp,
                    _ => highp,
                };
                let mut expected = target.clone();
                let tw = target.width() as i32;
                for y in 0..target.height() as i32 {
                    for x in 0..tw {
                        let (sx, sy) = (x - dx, y - dy);
                        if sx < 0 || sy < 0 || sx >= source.width() as i32 || sy >= source.height() as i32 {
                            continue;
                        }
                        let si = (sy as usize * source.width() as usize + sx as usize) * 4;
                        let di = (y as usize * tw as usize + x as usize) * 4;
                        let s: [u8; 4] = source.data()[si..si + 4].try_into().unwrap();
                        let d: [u8; 4] = expected.data()[di..di + 4].try_into().unwrap();
                        expected.data_mut()[di..di + 4].copy_from_slice(&pixel(s, d, mode, alpha));
                    }
                }
                assert!(drawn.data() == expected.data(), "{mode:?} alpha {alpha}");
            }
        }
    }

    fn one(rgba: [u8; 4]) -> Pixmap {
        let mut p = Pixmap::new(1, 1).unwrap();
        p.data_mut().copy_from_slice(&rgba);
        p
    }

    #[test]
    fn zero_alpha_source_over_draws_nothing() {
        let mut target = one([255, 255, 255, 255]);
        draw(&mut target, &one([0, 0, 0, 255]), 0, 0, SkBlend::SrcOver, 0);
        assert_eq!(target.data(), &[255, 255, 255, 255]);
    }

    /// Resampling can leave a color above its alpha: every mode takes one.
    #[test]
    fn a_color_above_its_alpha_blends() {
        let values = [0u8, 1, 2, 100, 128, 254, 255];
        let modes = [SkBlend::Darken, SkBlend::Lighten, SkBlend::Difference, SkBlend::Exclusion, SkBlend::HardLight, SkBlend::Overlay, SkBlend::Screen, SkBlend::Multiply];
        for (s, sa) in values.iter().flat_map(|s| values.map(|sa| (*s, sa))) {
            for (d, da) in values.iter().flat_map(|d| values.map(|da| (*d, da))) {
                for mode in modes {
                    for alpha in [255, 90] {
                        lowp([s, s, s, sa], [d, d, d, da], mode, alpha);
                    }
                }
            }
        }
    }

    #[test]
    fn rounding_division_rounds_half_up() {
        // Measured with SkiaSharp: alpha 253 kept by 191 (189.5) is 190.
        assert_eq!(div255_accurate(253 * 191), 190);
        let mut target = one([253, 253, 253, 253]);
        draw(&mut target, &one([0, 0, 0, 191]), 0, 0, SkBlend::DstIn, 255);
        assert_eq!(target.data()[3], 190);
    }
}
