//! A raster canvas that fills paths with a solid colour as SkiaSharp's does on a premultiplied 32-bit bitmap
//! (Skia m119, `SKCanvas.DrawPath` with a fill paint, `ClipPath` with antialiasing), so effects drawn with it match
//! the C# editor's pixel for pixel.
//!
//! The coverage comes from the port of Skia's scan converters ([`crate::scan`]), which logs each write with the
//! blitter call that made it. A solid colour on a 32-bit device takes the legacy blitters (`SkBlitter::Choose`:
//! `SkARGB32_Black_Blitter`, `SkARGB32_Opaque_Blitter`, `SkARGB32_Blitter`), and each of their calls rounds its own
//! way: runs through `SkBlitRow::Color32`, pairs through `SkBlendARGB32` or `SkFastFourByteInterp`, `blitV` through
//! `SkAlphaMulQ`, and masks through `SkBlitMask`'s `blit_mask_d32_a8` (`SkBlitter_ARGB32.cpp`, `SkBlitRow_opts.h`,
//! `SkBlitMask_opts.h`, `SkColorData.h`). An antialiased clip wraps the blitter in an `SkAAClipBlitter`, which
//! multiplies each coverage by the clip's (`SkMulDiv255Round`), turns pairs into runs, and makes the fill force
//! run-length blitting.
//!
//! On an unpremultiplied bitmap Skia draws through its raster pipeline instead, in floats: the destination made
//! premultiplied, the colour over it, the coverage as a linear blend, and back (`SkBlitter::UseLegacyBlitter`).
//! There every call rounds alike.
//!
//! It also draws what those effects draw besides paths: rectangles (`SkScan::AntiFillRect`, `SkScan::FillRect`),
//! stroked rectangles (`SkScan::AntiFrameRect`), blurred rectangles (Skia's analytic nine-patch blur), and bitmaps at
//! whole-pixel offsets through the clip.
//!
//! Paths, rectangles, strokes and masks can also be drawn with a gradient ([`crate::sk_shader::Shader`]) in a few
//! blend modes ([`BlendMode`]). A shader always takes the raster pipeline: in 16-bit lanes (`lowp`) on a premultiplied
//! bitmap, in floats on an unpremultiplied one ([`Canvas::apply_shader`]).
//!
//! Not covered yet: blend modes other than Source Over for solid colours, non-antialiased clips that aren't
//! whole-pixel rectangles, and bitmaps wider or taller than 8191 pixels (Skia draws those in tiles).

use crate::scan::{
    self,
    target::{Op, Write},
};
use crate::sk_path::SkPath;
use crate::sk_shader::Shader;
use tiny_skia::{FillRule, IntRect};

/// A blend mode a shader is drawn with (`SKBlendMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    SrcOver,
    Screen,
    Overlay,
    DstIn,
}

impl BlendMode {
    /// `SkBlendMode_SupportsCoverageAsAlpha`.
    fn coverage_as_alpha(self) -> bool {
        self == BlendMode::SrcOver
    }
}

/// The blend a shader draw runs: Source Over of an opaque shader at full paint alpha becomes Source
/// (`SkRasterPipelineBlitter::Create`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Src,
    Mode(BlendMode),
}

/// A premultiplied pixel, red, green, blue, alpha.
pub type Pm = [u8; 4];

/// The clip a draw goes through (`SkRasterClip`).
#[derive(Clone, Debug)]
enum Clip {
    /// A whole-pixel rectangle (`isBW`), the device at first.
    Rect(IntRect),
    /// An antialiased clip (`SkAAClip`): its bounds, and a coverage for every device pixel (0 outside the bounds).
    Aa { bounds: IntRect, alpha: Vec<u8> },
}

/// A premultiplied RGBA bitmap with a clip stack (`SKCanvas` on an `SKBitmap`).
#[derive(Clone, Debug)]
pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<Pm>,
    clip: Clip,
    saved: Vec<(Clip, bool)>,
    /// Whether the clip covers nothing.
    empty: bool,
    /// Whether the pixels are unpremultiplied (`SKAlphaType.Unpremul`).
    unpremul: bool,
}

/// `SkMulDiv255Round`.
fn mul_div255_round(a: u32, b: u32) -> u32 {
    let prod = a * b + 128;
    (prod + (prod >> 8)) >> 8
}

/// `SkAlphaMulQ`: each channel times `scale` (0 to 256), shifted down by 8.
fn alpha_mul_q(c: Pm, scale: u32) -> Pm {
    c.map(|v| ((v as u32 * scale) >> 8) as u8)
}

fn add(a: Pm, b: Pm) -> Pm {
    [0, 1, 2, 3].map(|i| a[i].wrapping_add(b[i]))
}

/// `SkBlitRow::Color32`: `color` over each pixel, `(d * invA + (c << 8) + 128) >> 8` with `invA` scaled to 256.
fn color32(d: Pm, c: Pm) -> Pm {
    match c[3] {
        0 => d,
        255 => c,
        a => {
            let mut inv = 255 - a as u32;
            inv += inv >> 7;
            [0, 1, 2, 3].map(|i| ((d[i] as u32 * inv + ((c[i] as u32) << 8) + 128) >> 8) as u8)
        }
    }
}

/// `SkAlphaMulInv256`.
fn alpha_mul_inv256(value: u32, alpha256: u32) -> u32 {
    let prod = 0xFFFF - value * alpha256;
    (prod + (prod >> 8)) >> 8
}

/// `SkBlendARGB32`.
fn blend_argb32(src: Pm, dst: Pm, aa: u32) -> Pm {
    let src_scale = aa + 1;
    let dst_scale = alpha_mul_inv256(src[3] as u32, src_scale);
    [0, 1, 2, 3].map(|i| ((src[i] as u32 * src_scale + dst[i] as u32 * dst_scale) >> 8) as u8)
}

/// `SkFastFourByteInterp`.
fn fast_four_byte_interp(src: Pm, dst: Pm, weight: u32) -> Pm {
    let scale = weight + (weight >> 7);
    [0, 1, 2, 3].map(|i| ((src[i] as u32 * scale + (256 - scale) * dst[i] as u32) >> 8) as u8)
}

/// `Sk4px::approxMulDiv255`: `(x * y + x) >> 8`.
fn approx_mul_div255(x: u8, y: u8) -> u8 {
    ((x as u32 * y as u32 + x as u32) >> 8) as u8
}

/// Which legacy blitter a solid colour takes, and its two premultiplied forms: the blitter's own (`SkAlphaMul` by
/// `a + 1`) and the mask blitter's (`SkPreMultiplyColor`, rounded).
#[derive(Clone, Copy)]
struct Solid {
    kind: Kind,
    pm: Pm,
    pm_round: Pm,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Black,
    Opaque,
    General,
}

impl Solid {
    /// `color` as an `SKColor`: straight red, green, blue, alpha.
    fn new(color: [u8; 4]) -> Self {
        let a = color[3] as u32;
        let scale = a + 1;
        let pm = [((color[0] as u32 * scale) >> 8) as u8, ((color[1] as u32 * scale) >> 8) as u8, ((color[2] as u32 * scale) >> 8) as u8, color[3]];
        let pm_round = if a == 255 {
            color
        } else {
            [mul_div255_round(color[0] as u32, a) as u8, mul_div255_round(color[1] as u32, a) as u8, mul_div255_round(color[2] as u32, a) as u8, color[3]]
        };
        let kind = if color == [0, 0, 0, 255] {
            Kind::Black
        } else if a == 255 {
            Kind::Opaque
        } else {
            Kind::General
        };
        Solid { kind, pm, pm_round }
    }

    /// One write onto `d`.
    fn blit(&self, d: Pm, aa: u8, op: Op) -> Pm {
        let a = aa as u32;
        match op {
            Op::Run => match self.kind {
                Kind::Black if aa == 255 => [0, 0, 0, 255],
                Kind::Black => add([0, 0, 0, aa], alpha_mul_q(d, 256 - a)),
                Kind::Opaque if aa == 255 => self.pm,
                _ => color32(d, alpha_mul_q(self.pm, a + 1)),
            },
            Op::Pair => match self.kind {
                Kind::Black => add([0, 0, 0, aa], alpha_mul_q(d, 256 - a)),
                Kind::Opaque => fast_four_byte_interp(self.pm, d, a),
                Kind::General => blend_argb32(self.pm, d, a),
            },
            Op::V => {
                let c = if aa == 255 { self.pm } else { alpha_mul_q(self.pm, a + 1) };
                add(c, alpha_mul_q(d, 256 - c[3] as u32))
            }
            Op::Mask => match self.kind {
                Kind::Black => {
                    let inv = 255 - aa;
                    let mut out = d.map(|v| approx_mul_div255(v, inv));
                    out[3] = out[3].wrapping_add(aa);
                    out
                }
                Kind::Opaque => {
                    let s = self.pm_round;
                    [0, 1, 2, 3].map(|i| approx_mul_div255(s[i], aa).wrapping_add(approx_mul_div255(d[i], 255 - aa)))
                }
                Kind::General => {
                    let s = self.pm_round;
                    let left = s.map(|v| approx_mul_div255(v, aa));
                    let inv = 255 - left[3];
                    [0, 1, 2, 3].map(|i| left[i].wrapping_add(approx_mul_div255(d[i], inv)))
                }
            },
        }
    }
}

/// The raster pipeline's Source Over of a solid `color` (straight) onto an unpremultiplied pixel at coverage `aa`,
/// in floats: `load_8888_dst`, `premul_dst`, `srcover`, `lerp_1_float` or `lerp_u8` (both scale the coverage by
/// 1/255), `unpremul` and `store_8888`, with the fused multiply-adds of its AVX2 code.
fn pipeline_over(d: Pm, color: [u8; 4], aa: u8) -> Pm {
    pipeline_over_alpha(d, color, aa, 255)
}

/// [`pipeline_over`] with a paint alpha below 255, which `scale_1_float` multiplies the premultiplied source by.
fn pipeline_over_alpha(d: Pm, color: [u8; 4], aa: u8, paint_alpha: u8) -> Pm {
    let byte = |v: u8| v as f32 * (1.0 / 255.0);
    let sa = byte(color[3]);
    let mut s = [byte(color[0]) * sa, byte(color[1]) * sa, byte(color[2]) * sa, sa];
    if paint_alpha != 255 {
        let pa = byte(paint_alpha);
        s = s.map(|v| v * pa);
    }
    let sa = s[3];
    let da = byte(d[3]);
    let dst = [byte(d[0]) * da, byte(d[1]) * da, byte(d[2]) * da, da];
    let inv = 1.0 - sa;
    let mut r = [0, 1, 2, 3].map(|i| dst[i].mul_add(inv, s[i]));
    if aa != 255 {
        let c = byte(aa);
        r = [0, 1, 2, 3].map(|i| (r[i] - dst[i]).mul_add(c, dst[i]));
    }
    let scale = if r[3] > 0.0 { 1.0 / r[3] } else { 0.0 };
    let out = [r[0] * scale, r[1] * scale, r[2] * scale, r[3]];
    out.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8)
}

/// The coverage, per pixel of a `width` x `height` device, of `path` stroked with an antialiased `stroke` as Skia
/// draws it, for drawing a shader or a blend mode the canvas doesn't through it (as a mask that scales the paint).
/// `coverage_as_alpha` is whether the paint's blend mode takes coverage as alpha
/// (`SkBlendMode_SupportsCoverageAsAlpha`: Source Over, Dst Over, Plus and a few more; not Screen).
/// - A stroke of width 0 or 1 (device pixels) is a hairline.
/// - A thinner one is a hairline only with `coverage_as_alpha`, its paint alpha scaled by the width
///   (`SkDrawBase::drawPath`); that scale is folded into the coverage here, and a pixel the hairline writes twice is
///   covered by both. Otherwise it is stroked as it is.
/// - A wider stroke is the outline Skia's stroker builds ([`crate::sk_stroke`]), filled.
pub fn stroke_coverage(path: &SkPath, stroke: &tiny_skia::Stroke, coverage_as_alpha: bool, width: u32, height: u32) -> Vec<u8> {
    if stroke.width.is_nan() || stroke.width < 0.0 || !path.is_finite() {
        return vec![0; (width * height) as usize];
    }
    if stroke.width == 0.0 || stroke.width == 1.0 || (coverage_as_alpha && stroke.width < 1.0) {
        let scale = if stroke.width == 0.0 || stroke.width == 1.0 { 256 } else { (stroke.width * 256.0) as u32 };
        let alpha = (255 * scale) >> 8;
        let device = IntRect::from_xywh(0, 0, width.max(1), height.max(1)).expect("size");
        let (writes, _) = scan::hairline_writes(path, stroke.line_cap, true, width, height, device, None);
        let mut out = vec![0u8; (width * height) as usize];
        for wr in writes {
            if wr.x < 0 || wr.y < 0 || wr.x >= width as i32 || wr.y >= height as i32 {
                continue;
            }
            let i = (wr.y as u32 * width + wr.x as u32) as usize;
            let a = mul_div255_round(wr.alpha as u32, alpha);
            out[i] = (255 - mul_div255_round(255 - out[i] as u32, 255 - a)) as u8;
        }
        return out;
    }
    let outline = crate::sk_stroke::stroke_path(path, stroke, 1.0);
    if !outline.is_finite() {
        return vec![0; (width * height) as usize];
    }
    scan::fill_sk_path_mask(&outline, FillRule::Winding, false, true, width, height)
}

/// `blitV(x, y, h, alpha)`: the column's pixels on a `dw` x `dh` device.
#[allow(clippy::too_many_arguments)]
fn push_v(out: &mut Vec<Write>, x: i32, y: i32, h: i32, alpha: u8, dw: i32, dh: i32) {
    if x >= 0 && x < dw {
        for yy in y.max(0)..(y + h).min(dh) {
            out.push(Write { x, y: yy, alpha, op: Op::V });
        }
    }
}

/// A run of `w` pixels at one coverage (`blitH`, `blitAntiH`, a row of `blitRect`) on a `dw` x `dh` device.
#[allow(clippy::too_many_arguments)]
fn push_run(out: &mut Vec<Write>, x: i32, y: i32, w: i32, alpha: u8, dw: i32, dh: i32) {
    if y >= 0 && y < dh {
        for xx in x.max(0)..(x + w).min(dw) {
            out.push(Write { x: xx, y, alpha, op: Op::Run });
        }
    }
}

/// `antifilldot8` (`SkScan_Antihair.cpp`): the writes for the rectangle `l`, `t`, `r`, `b` in 24.8 fixed point, its
/// inside only with `fill_inner`.
#[allow(clippy::too_many_arguments)]
fn antifilldot8(l: i32, t: i32, r: i32, b: i32, fill_inner: bool, dw: i32, dh: i32, out: &mut Vec<Write>) {
    // `SkAlphaMul`.
    let alpha_mul = |a: i32, b: i32| ((a * b) >> 8) as u8;
    let do_scanline = |out: &mut Vec<Write>, l: i32, top: i32, r: i32, alpha: i32| {
        if (l >> 8) == ((r - 1) >> 8) {
            push_v(out, l >> 8, top, 1, alpha_mul(alpha, r - l), dw, dh);
            return;
        }
        let mut left = l >> 8;
        if l & 0xFF != 0 {
            push_v(out, left, top, 1, alpha_mul(alpha, 256 - (l & 0xFF)), dw, dh);
            left += 1;
        }
        let rite = r >> 8;
        if rite > left {
            push_run(out, left, top, rite - left, alpha as u8, dw, dh);
        }
        if r & 0xFF != 0 {
            push_v(out, rite, top, 1, alpha_mul(alpha, r & 0xFF), dw, dh);
        }
    };
    if l >= r || t >= b {
        return;
    }
    let mut top = t >> 8;
    if top == ((b - 1) >> 8) {
        do_scanline(out, l, top, r, b - t - 1);
        return;
    }
    if t & 0xFF != 0 {
        do_scanline(out, l, top, r, 256 - (t & 0xFF));
        top += 1;
    }
    let bot = b >> 8;
    let height = bot - top;
    if height > 0 {
        let mut left = l >> 8;
        if left == ((r - 1) >> 8) {
            push_v(out, left, top, height, (r - l - 1) as u8, dw, dh);
        } else {
            if l & 0xFF != 0 {
                push_v(out, left, top, height, (256 - (l & 0xFF)) as u8, dw, dh);
                left += 1;
            }
            let rite = r >> 8;
            if rite > left && fill_inner {
                for y in top..top + height {
                    push_run(out, left, y, rite - left, 255, dw, dh);
                }
            }
            if r & 0xFF != 0 {
                push_v(out, rite, top, height, (r & 0xFF) as u8, dw, dh);
            }
        }
    }
    if b & 0xFF != 0 {
        do_scanline(out, l, bot, r, b & 0xFF);
    }
}

/// The writes of `SkScan::AntiFillRect` (antialiased) or `SkScan::FillRect` for the rectangle `l`, `t`, `r`, `b`
/// clipped to `clip` (the clip's rectangle, or an antialiased clip's bounds) on a `dw` x `dh` device.
#[allow(clippy::too_many_arguments)]
fn fill_rect_writes(l: f32, t: f32, r: f32, b: f32, anti_alias: bool, clip: IntRect, dw: i32, dh: i32) -> Vec<Write> {
    let mut out = Vec::new();
    if !anti_alias {
        // `SkRect::round`, then the whole pixels within the clip.
        let round = |v: f32| (v + 0.5).floor() as i32;
        let (l, t) = (round(l).max(clip.left()), round(t).max(clip.top()));
        let (r, b) = (round(r).min(clip.right()), round(b).min(clip.bottom()));
        for y in t..b {
            push_run(&mut out, l, y, r - l, 255, dw, dh);
        }
        return out;
    }
    // `SkRect::intersect` with the clip's bounds, then `XRect_set` (`SkScalarToFixed`, truncated) and
    // `SkFixedToFDot8` (rounded).
    let max = |a: f32, b: f32| if a < b { b } else { a };
    let min = |a: f32, b: f32| if b < a { b } else { a };
    let (l, t) = (max(l, clip.left() as f32), max(t, clip.top() as f32));
    let (r, b) = (min(r, clip.right() as f32), min(b, clip.bottom() as f32));
    if !(l < r && t < b) {
        return out;
    }
    let fdot8 = |v: f32| (((v * 65536.0) as i32).saturating_add(0x80)) >> 8;
    antifilldot8(fdot8(l), fdot8(t), fdot8(r), fdot8(b), true, dw, dh, &mut out);
    out
}

/// The writes of `SkScan::AntiFrameRect` for the rectangle `l`, `t`, `r`, `b` stroked `width` wide, in the order
/// Skia makes them (`antifilldot8` without the inside, `fillcheckrect`, `innerstrokedot8`), only those on a
/// `dw` x `dh` device.
#[allow(clippy::too_many_arguments)]
fn frame_rect_writes(l: f32, t: f32, r: f32, b: f32, width: f32, dw: i32, dh: i32) -> Vec<Write> {
    type FDot8 = i32;
    let to_fdot8 = |x: f32| (x * 256.0) as FDot8;
    let floor = |x: FDot8| x >> 8;
    let ceil = |x: FDot8| (x + 0xFF) >> 8;
    // `InvAlphaMul`: 1 - (1 - a) * (1 - b) with `SkMulDiv255Round`.
    let inv_alpha_mul = |a: i32, b: i32| (a + b - mul_div255_round(a as u32, b as u32) as i32) as u8;
    let mut out = Vec::new();
    let v = |out: &mut Vec<Write>, x, y, h, alpha| push_v(out, x, y, h, alpha, dw, dh);
    let run = |out: &mut Vec<Write>, x, y, w, alpha| push_run(out, x, y, w, alpha, dw, dh);
    let rect = |out: &mut Vec<Write>, l: i32, t: i32, r: i32, b: i32| {
        if l < r && t < b {
            for y in t.max(0)..b.min(dh) {
                for x in l.max(0)..r.min(dw) {
                    out.push(Write { x, y, alpha: 255, op: Op::Run });
                }
            }
        }
    };
    let rx = width / 2.0;
    let (mut outer_l, mut outer_t, mut outer_r, mut outer_b) = (to_fdot8(l - rx), to_fdot8(t - rx), to_fdot8(r + rx), to_fdot8(b + rx));
    let rx = width - rx;
    let (mut inner_l, mut inner_t, mut inner_r, mut inner_b) = (to_fdot8(l + rx), to_fdot8(t + rx), to_fdot8(r - rx), to_fdot8(b - rx));
    if width < 1.0 {
        let align = |e1: &mut FDot8, e2: &mut FDot8| {
            if floor(*e1) == floor(*e2) {
                *e2 -= *e1 & 0xFF;
                *e1 &= !0xFF;
            }
        };
        align(&mut outer_l, &mut inner_l);
        align(&mut outer_t, &mut inner_t);
        align(&mut inner_r, &mut outer_r);
        align(&mut inner_b, &mut outer_b);
    }
    antifilldot8(outer_l, outer_t, outer_r, outer_b, false, dw, dh, &mut out);
    let (ol, ot, or, ob) = (ceil(outer_l), ceil(outer_t), floor(outer_r), floor(outer_b));
    if inner_l >= inner_r || inner_t >= inner_b {
        rect(&mut out, ol, ot, or, ob);
        return out;
    }
    let (il, it, ir, ib) = (floor(inner_l), floor(inner_t), ceil(inner_r), ceil(inner_b));
    rect(&mut out, ol, ot, or, it);
    rect(&mut out, ol, it, il, ib);
    rect(&mut out, ir, it, or, ib);
    rect(&mut out, ol, ib, or, ob);
    // `innerstrokedot8`.
    let inner_scanline = |out: &mut Vec<Write>, l: FDot8, top: i32, r: FDot8, alpha: i32| {
        if (l >> 8) == ((r - 1) >> 8) {
            let wid = r - l;
            v(out, l >> 8, top, 1, inv_alpha_mul(alpha, wid - (wid >> 8)));
            return;
        }
        let mut left = l >> 8;
        if l & 0xFF != 0 {
            v(out, left, top, 1, inv_alpha_mul(alpha, l & 0xFF));
            left += 1;
        }
        let rite = r >> 8;
        if rite > left {
            run(out, left, top, rite - left, alpha as u8);
        }
        if r & 0xFF != 0 {
            v(out, rite, top, 1, inv_alpha_mul(alpha, !r & 0xFF));
        }
    };
    let (l, t, r, b) = (inner_l, inner_t, inner_r, inner_b);
    let mut top = t >> 8;
    if top == ((b - 1) >> 8) {
        let alpha = 256 - (b - t);
        if alpha != 0 {
            inner_scanline(&mut out, l, top, r, alpha);
        }
        return out;
    }
    if t & 0xFF != 0 {
        inner_scanline(&mut out, l, top, r, t & 0xFF);
        top += 1;
    }
    let bot = b >> 8;
    let height = bot - top;
    if height > 0 {
        if l & 0xFF != 0 {
            v(&mut out, l >> 8, top, height, (l & 0xFF) as u8);
        }
        if r & 0xFF != 0 {
            v(&mut out, r >> 8, top, height, (!r & 0xFF) as u8);
        }
    }
    if b & 0xFF != 0 {
        inner_scanline(&mut out, l, bot, r, !b & 0xFF);
    }
    out
}

/// `gaussianIntegral` (`SkBlurMask.cpp`): the piecewise cubic integral of the blur's kernel, falling from 1 to 0.
fn gaussian_integral(x: f32) -> f32 {
    if x > 1.5 {
        return 0.0;
    }
    if x < -1.5 {
        return 1.0;
    }
    let x2 = x * x;
    let x3 = x2 * x;
    if x > 0.5 {
        return 0.5625 - (x3 / 6.0 - 3.0 * x2 * 0.25 + 1.125 * x);
    }
    if x > -0.5 {
        return 0.5 - (0.75 * x - x3 / 3.0);
    }
    0.4375 + (-x3 / 6.0 - 3.0 * x2 * 0.25 - 1.125 * x)
}

/// `SkScalarRoundToInt`.
fn round_to_int(x: f32) -> i32 {
    (x + 0.5).floor() as i32
}

/// The bounds of [`blur_rect`]'s mask (`SkBlurMask::BlurRect` with `kJustComputeBounds_CreateMode`).
fn blur_rect_bounds(sigma: f32, l: f32, t: f32, r: f32, b: f32) -> Option<IntRect> {
    let profile_size = (6.0 * sigma).ceil() as i32;
    if profile_size <= 0 {
        return None;
    }
    let pad = (profile_size / 2) as f32;
    IntRect::from_ltrb(round_to_int(l - pad), round_to_int(t - pad), round_to_int(r + pad), round_to_int(b + pad))
}

/// `SkBlurMask::BlurRect` with the normal style: the analytic blur of the rectangle `l`, `t`, `r`, `b`, as its mask's
/// bounds and an A8 image of them, or nothing when the blur is empty.
fn blur_rect(sigma: f32, l: f32, t: f32, r: f32, b: f32) -> Option<(IntRect, Vec<u8>)> {
    let bounds = blur_rect_bounds(sigma, l, t, r, b)?;
    let profile_size = (6.0 * sigma).ceil() as i32;
    // `ComputeBlurProfile`, pre-inverted.
    let center = profile_size >> 1;
    let invr = 1.0 / (2.0 * sigma);
    let profile: Vec<u8> =
        (0..profile_size).map(|x| if x == 0 { 255 } else { 255 - (255.0 * gaussian_integral(((center - x) as f32 - 0.5) * invr)) as u8 }).collect();
    // `ComputeBlurredScanline`, in its unsigned arithmetic.
    let scanline = |width: u32| -> Vec<u8> {
        let ps = profile_size as u32;
        let sw = width.wrapping_sub(ps);
        let center = (profile_size & !1) - 1;
        let w = (sw as i32).wrapping_sub(center);
        (0..width)
            .map(|x| {
                if ps <= sw {
                    let dx = ((x as i32) * 2 + 1 - width as i32).abs() - w;
                    profile[(dx >> 1).max(0) as usize]
                } else {
                    let span = sw as f32 / (2.0 * sigma);
                    let gi_x = 1.5 - (x as f32 + 0.5) / (2.0 * sigma);
                    (255.0 * (gaussian_integral(gi_x) - gaussian_integral(gi_x + span))) as u8
                }
            })
            .collect()
    };
    let (hs, vs) = (scanline(bounds.width()), scanline(bounds.height()));
    let mut out = Vec::with_capacity(hs.len() * vs.len());
    for &v in &vs {
        out.extend(hs.iter().map(|&h| mul_div255_round(h as u32, v as u32) as u8));
    }
    Some((bounds, out))
}

/// The 16-bit pipeline's blend of a shader's premultiplied colour `s` onto pixel `d` at coverage `aa`. The coverage
/// stages (`scale_1_float`, `scale_u8` before Source Over; `lerp_1_float`, `lerp_u8` after the other blends) divide
/// by 255 as `div255` does, `(v + 255) >> 8`, and so does `srcover_rgba_8888`, the stage a full-coverage run of
/// Source Over takes (`blitRect`). The blend stages themselves divide exactly (`div255_accurate`: SkiaSharp builds
/// Skia without `SK_USE_INACCURATE_DIV255_IN_BLEND`), except Overlay's, which always uses `div255`. The arithmetic is
/// in 16-bit lanes, so it wraps as they do. `run` is whether the write is a run rather than a mask.
fn lowp_blend(d: Pm, s: [u16; 4], aa: u8, run: bool, stage: Stage) -> Pm {
    let div255 = |v: u32| (((v & 0xFFFF) + 255) & 0xFFFF) >> 8;
    let div255_accurate = |v: u32| {
        let v = ((v & 0xFFFF) + 128) & 0xFFFF;
        ((v + (v >> 8)) & 0xFFFF) >> 8
    };
    let d = d.map(|v| v as u32);
    let s = s.map(|v| v as u32);
    let aa = aa as u32;
    let lerp = |from: [u32; 4], to: [u32; 4]| -> [u32; 4] { [0, 1, 2, 3].map(|i| div255(from[i] * (255 - aa) + to[i] * aa)) };
    let out = match stage {
        Stage::Mode(BlendMode::SrcOver) if aa == 255 && run => [0, 1, 2, 3].map(|i| s[i] + div255(d[i] * (255 - s[3]))),
        Stage::Mode(BlendMode::SrcOver) => {
            let s = if aa == 255 { s } else { s.map(|v| div255(v * aa)) };
            [0, 1, 2, 3].map(|i| s[i] + div255_accurate(d[i] * (255 - s[3])))
        }
        Stage::Src if aa == 255 => s,
        Stage::Src => lerp(d, s),
        Stage::Mode(mode) => {
            let (sa, da) = (s[3] as i64, d[3] as i64);
            let blended = [0, 1, 2, 3].map(|i| match mode {
                BlendMode::Screen => (s[i] + d[i] - div255_accurate(s[i] * d[i])) & 0xFFFF,
                BlendMode::DstIn => div255_accurate(d[i] * s[3]),
                BlendMode::Overlay if i == 3 => s[3] + div255(d[3] * (255 - s[3])),
                _ => {
                    let (sc, dc) = (s[i] as i64, d[i] as i64);
                    let tail = if 2 * dc <= da { 2 * sc * dc } else { sa * da - 2 * (sa - sc) * (da - dc) };
                    div255((sc * (255 - da) + dc * (255 - sa) + tail).rem_euclid(65536) as u32)
                }
            });
            if aa == 255 {
                blended
            } else {
                lerp(d, blended)
            }
        }
    };
    out.map(|v| v.min(255) as u8)
}

/// The float pipeline's blend of a shader's premultiplied colour `s` onto an unpremultiplied pixel `d` at coverage
/// `aa`: `load_8888_dst`, `premul_dst`, the blend (after `scale_1_float` for Source Over, else followed by
/// `lerp_1_float` or `lerp_u8`, which a run at full coverage skips: `blitRect` has no coverage stage), `unpremul`
/// and `store_8888`, with the AVX2 build's fused `mad`s. Screen's and Overlay's sums of products are left unfused:
/// the effects' straight runs match either way, so whether clang contracts them there is unknown. `run` is whether
/// the write is a run (`blitH`, `blitAntiH`, `blitRect`) rather than a mask (`blitV`, `blitAntiH2`, `blitMask`).
fn highp_blend(d: Pm, s: [f32; 4], aa: u8, run: bool, stage: Stage) -> Pm {
    let byte = |v: u8| v as f32 * (1.0 / 255.0);
    let da = byte(d[3]);
    let dst = [byte(d[0]) * da, byte(d[1]) * da, byte(d[2]) * da, da];
    let c = byte(aa);
    let full = aa == 255 && run;
    let lerp = |to: [f32; 4]| -> [f32; 4] {
        if full {
            to
        } else {
            [0, 1, 2, 3].map(|i| (to[i] - dst[i]).mul_add(c, dst[i]))
        }
    };
    let r = match stage {
        Stage::Mode(BlendMode::SrcOver) => {
            let s = if aa == 255 { s } else { s.map(|v| v * c) };
            [0, 1, 2, 3].map(|i| dst[i].mul_add(1.0 - s[3], s[i]))
        }
        Stage::Src => lerp(s),
        Stage::Mode(mode) => {
            let (sa, da) = (s[3], dst[3]);
            let blended = [0, 1, 2, 3].map(|i| {
                let (sc, dc) = (s[i], dst[i]);
                match mode {
                    BlendMode::Screen => sc + dc - sc * dc,
                    BlendMode::DstIn => dc * sa,
                    BlendMode::Overlay if i == 3 => da.mul_add(1.0 - sa, sa),
                    _ => {
                        let two = |x: f32| x + x;
                        let tail = if two(dc) <= da { two(sc * dc) } else { sa * da - two((da - dc) * (sa - sc)) };
                        sc * (1.0 - da) + dc * (1.0 - sa) + tail
                    }
                }
            });
            lerp(blended)
        }
    };
    store_unpremul(r)
}

/// `unpremul` and `store_8888` of the float pipeline: divided by alpha (0 when that isn't finite), clamped and
/// rounded to the nearest byte, ties to even.
fn store_unpremul(r: [f32; 4]) -> Pm {
    let scale = if (1.0 / r[3]).is_finite() { 1.0 / r[3] } else { 0.0 };
    let out = [r[0] * scale, r[1] * scale, r[2] * scale, r[3]];
    out.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8)
}

impl Canvas {
    /// `SKCanvas.DrawRect(rect, paint)` with a fill paint whose mask filter is `SKMaskFilter.CreateBlur(Normal,
    /// sigma)`, the rectangle `l`, `t`, `r`, `b` in device space: Skia's analytic rectangle blur drawn as a nine-patch
    /// (`SkBlurMaskFilterImpl::filterRectsToNine`, `SkBlurMask::BlurRect`, `draw_nine`). False, with nothing drawn,
    /// where Skia leaves the nine-patch for the general blur of the rectangle's mask (a rectangle too small for its
    /// blur, or too far out), which the caller draws.
    pub fn fill_rect_blurred(&mut self, l: f32, t: f32, r: f32, b: f32, sigma: f32, color: [u8; 4]) -> bool {
        let sigma = sigma.min(128.0);
        let exceeds = |v: f32| l < -v || t < -v || r > v || b > v || r - l > v || b - t > v;
        if exceeds(32767.0) {
            return false;
        }
        let Some(src) = IntRect::from_ltrb(l.floor() as i32, t.floor() as i32, r.ceil() as i32, b.ceil() as i32) else { return true };
        let Some(outer) = blur_rect_bounds(sigma, l, t, r, b) else { return true };
        let small_w = outer.width() as i32 - src.width() as i32 + 2;
        let small_h = outer.height() as i32 - src.height() as i32 + 2;
        let (cx, cy) = (small_w, small_h);
        let dx = (src.width() as i32 - (small_w + 1)) as f32;
        let dy = (src.height() as i32 - (small_h + 1)) as f32;
        if dx < 0.0 || dy < 0.0 {
            return false;
        }
        let (sr, sb) = (r - dx, b - dy);
        if sr - l < 2.0 || sb - t < 2.0 {
            return false;
        }
        let Some((small, mask)) = blur_rect(sigma, l, t, sr, sb) else { return false };
        if color[3] == 0 || self.clipped_out() {
            return true;
        }
        let (mw, mh) = (small.width() as i32, small.height() as i32);
        let at = |x: i32, y: i32| mask[(y * mw + x) as usize];
        let (clip_rect, through_aa_clip) = match &self.clip {
            Clip::Rect(r) => (*r, false),
            Clip::Aa { bounds, .. } => (*bounds, true),
        };
        let Some(cr) = clip_rect.intersect(&outer) else { return true };
        let (cl, ct, crr, cb) = (cr.left(), cr.top(), cr.right(), cr.bottom());
        let mut writes = Vec::new();
        let mut put = |x: i32, y: i32, alpha: u8, op: Op| {
            if x >= cl && x < crr && y >= ct && y < cb {
                writes.push(Write { x, y, alpha, op });
            }
        };
        // The corners: parts of the mask (in its own coordinates, from 0) placed at the outer rectangle's corners.
        let (ol, ot, or, ob) = (outer.left(), outer.top(), outer.right(), outer.bottom());
        let corners = [(0, 0, cx, cy, ol, ot), (cx + 1, 0, mw, cy, or - (mw - cx - 1), ot), (0, cy + 1, cx, mh, ol, ob - (mh - cy - 1)), (cx + 1, cy + 1, mw, mh, or - (mw - cx - 1), ob - (mh - cy - 1))];
        for (x0, y0, x1, y1, nx, ny) in corners {
            for y in y0..y1 {
                for x in x0..x1 {
                    put(nx + x - x0, ny + y - y0, at(x, y), Op::Mask);
                }
            }
        }
        let (il, it, ir, ib) = (ol + cx, ot + cy, or + (cx + 1 - mw), ob + (cy + 1 - mh));
        for y in it..ib {
            for x in il..ir {
                put(x, y, 255, Op::Run);
            }
        }
        for y in 0..(it - ot).max(0) {
            for x in il..ir {
                put(x, ot + y, at(cx, y), Op::Run);
            }
        }
        for y in 0..(ob - ib).max(0) {
            for x in il..ir {
                put(x, ob - y - 1, at(cx, mh - y - 1), Op::Run);
            }
        }
        for y in it..ib {
            for x in ol..il {
                put(x, y, at(x - ol, cy), Op::Mask);
            }
            for x in ir..or {
                put(x, y, at(mw - (or - x), cy), Op::Mask);
            }
        }
        self.apply(&writes, color, through_aa_clip);
        true
    }

    /// A transparent `width` x `height` canvas (`new SKBitmap` and `canvas.Clear()`).
    pub fn new(width: u32, height: u32) -> Self {
        Self::from_pixels(width, height, vec![[0; 4]; width as usize * height as usize])
    }

    /// A canvas over premultiplied pixels, rows top to bottom.
    pub fn from_pixels(width: u32, height: u32, pixels: Vec<Pm>) -> Self {
        assert_eq!(pixels.len(), width as usize * height as usize, "one pixel each");
        let device = IntRect::from_xywh(0, 0, width.max(1), height.max(1)).expect("size");
        Canvas { width, height, pixels, clip: Clip::Rect(device), saved: Vec::new(), empty: false, unpremul: false }
    }

    /// A transparent canvas over an unpremultiplied bitmap: its pixels are straight red, green, blue, alpha.
    pub fn new_unpremul(width: u32, height: u32) -> Self {
        Canvas { unpremul: true, ..Self::new(width, height) }
    }

    /// Whether [`Canvas::pixels`] are straight rather than premultiplied.
    pub fn is_unpremul(&self) -> bool {
        self.unpremul
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[Pm] {
        &self.pixels
    }

    /// The pixels to draw on by other means (an image, a blurred layer) between the canvas's own draws: premultiplied,
    /// or straight on an unpremultiplied canvas ([`Canvas::is_unpremul`]).
    pub fn pixels_mut(&mut self) -> &mut [Pm] {
        &mut self.pixels
    }

    pub fn into_pixels(self) -> Vec<Pm> {
        self.pixels
    }

    /// `SKCanvas.DrawPath(path, paint)` with a stroke paint.
    ///
    /// - A stroke of width 0, or an antialiased one no wider than a pixel, is a hairline (`SkDrawTreatAsHairline`),
    ///   the latter with the paint's alpha scaled by the width as `SkDraw::drawPath` scales it. It is drawn as Skia
    ///   draws it, by the port of its hairline rasterizers ([`crate::scan`]), with the stroke's cap.
    /// - A wider stroke is the outline Skia's stroker builds (`SkStroke::strokePath`, ported in
    ///   [`crate::sk_stroke`], conics and all), filled as Skia fills it (non-zero winding). Nothing is drawn when the
    ///   path or the outline has a coordinate that isn't finite (`SkCanvas::onDrawPath`,
    ///   `skpathutils::FillPathWithPaint`). tiny-skia's `MiterClip` join, which Skia doesn't have, still goes
    ///   through tiny-skia's stroker.
    pub fn stroke_path(&mut self, path: &SkPath, stroke: &tiny_skia::Stroke, color: [u8; 4], anti_alias: bool) {
        if stroke.width.is_nan() || stroke.width < 0.0 || self.clipped_out() {
            return;
        }
        if stroke.width == 0.0 || (anti_alias && stroke.width <= 1.0) {
            let alpha = if stroke.width == 0.0 || stroke.width == 1.0 {
                color[3]
            } else {
                ((color[3] as i32 * (stroke.width * 256.0) as i32) >> 8) as u8
            };
            if alpha == 0 {
                return;
            }
            let (writes, through_aa_clip) = self.hairline_writes(path, stroke.line_cap, anti_alias);
            self.apply(&writes, [color[0], color[1], color[2], alpha], through_aa_clip);
            return;
        }
        if !path.is_finite() {
            return;
        }
        if !crate::sk_stroke::supports(stroke) {
            let Some(flat) = path.to_path() else { return };
            let Some(outline) = flat.stroke(stroke, 1.0) else { return };
            self.fill_path(&SkPath::from_path(&outline), FillRule::Winding, color, anti_alias);
            return;
        }
        let outline = crate::sk_stroke::stroke_path(path, stroke, 1.0);
        if outline.is_finite() {
            self.fill_path(&outline, FillRule::Winding, color, anti_alias);
        }
    }

    /// A hairline's writes, and whether they go through the antialiased clip's blitter.
    fn hairline_writes(&self, path: &SkPath, cap: tiny_skia::LineCap, anti_alias: bool) -> (Vec<Write>, bool) {
        // `SkCanvas::onDrawPath` draws nothing for a path with a coordinate that isn't finite (`SkPath::isFinite`,
        // each coordinate on its own: tiny-skia's `Point::is_finite` tests their product, which can overflow).
        if !path.is_finite() {
            return (Vec::new(), false);
        }
        let w = self.width;
        match &self.clip {
            Clip::Rect(r) => scan::hairline_writes(path, cap, anti_alias, self.width, self.height, *r, None),
            Clip::Aa { bounds, alpha } => {
                let bounds = *bounds;
                let at = |x: i32, y: i32| alpha[(y as u32 * w + x as u32) as usize];
                // `SkAAClip::quickContains`: the rectangle lies within the bounds, its top row is opaque across it,
                // and the clip stores that row for every row down to the one below the rectangle (identical rows are
                // stored once).
                let contains = |r: IntRect| {
                    if r.left() < bounds.left() || r.top() < bounds.top() || r.right() > bounds.right() || r.bottom() >= bounds.bottom() {
                        return false;
                    }
                    let same = (r.top() + 1..=r.bottom()).all(|y| (bounds.left()..bounds.right()).all(|x| at(x, y) == at(x, r.top())));
                    same && (r.left()..r.right()).all(|x| at(x, r.top()) == 255)
                };
                scan::hairline_writes(path, cap, anti_alias, self.width, self.height, bounds, Some(&contains))
            }
        }
    }

    /// `SKCanvas.Save`.
    pub fn save(&mut self) {
        self.saved.push((self.clip.clone(), self.empty));
    }

    /// `SKCanvas.Restore`: back to the clip at the matching save (nothing without one).
    pub fn restore(&mut self) {
        if let Some((c, empty)) = self.saved.pop() {
            self.clip = c;
            self.empty = empty;
        }
    }

    /// `SKCanvas.ClipPath(path, SKClipOperation.Intersect, antialias: true)` (and `ClipRoundRect`, which clips to
    /// the same path). The first antialiased clip is the path's coverage (`SkAAClip::setPath`); a later one is
    /// multiplied into it (`SkAAClip::op`, `SkMulDiv255Round`).
    pub fn clip_path(&mut self, path: &SkPath, rule: FillRule) {
        let (w, h) = (self.width, self.height);
        if w == 0 || h == 0 {
            return;
        }
        let within = match &self.clip {
            Clip::Rect(r) => *r,
            Clip::Aa { bounds, .. } => *bounds,
        };
        let mask = scan::clip_sk_path_mask_within(path, rule, false, w, h, within);
        let (alpha, bounds) = match &self.clip {
            Clip::Rect(r) => {
                let mut alpha = mask;
                let device = IntRect::from_xywh(0, 0, w.max(1), h.max(1)).expect("size");
                if *r != device {
                    for y in 0..h as i32 {
                        for x in 0..w as i32 {
                            if !(x >= r.left() && x < r.right() && y >= r.top() && y < r.bottom()) {
                                alpha[(y as u32 * w + x as u32) as usize] = 0;
                            }
                        }
                    }
                }
                (alpha, *r)
            }
            Clip::Aa { alpha: old, bounds } => (old.iter().zip(&mask).map(|(&a, &b)| mul_div255_round(a as u32, b as u32) as u8).collect(), *bounds),
        };
        // `SkAAClip` keeps the bounds of what it covers.
        let (mut l, mut t, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in bounds.top()..bounds.bottom() {
            for x in bounds.left()..bounds.right() {
                if alpha[(y as u32 * w + x as u32) as usize] != 0 {
                    (l, t, r, b) = (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1));
                }
            }
        }
        self.clip = match IntRect::from_ltrb(l, t, r, b) {
            // A clip covering all of its bounds is a rectangle again (`SkRasterClip::updateCacheAndReturnNonEmpty`
            // with `SkAAClip::isRect`): no `SkAAClipBlitter` after that.
            Some(bounds)
                if (bounds.top()..bounds.bottom())
                    .all(|y| (bounds.left()..bounds.right()).all(|x| alpha[(y as u32 * w + x as u32) as usize] == 255)) =>
            {
                Clip::Rect(bounds)
            }
            Some(bounds) => Clip::Aa { bounds, alpha },
            None => Clip::Aa { bounds: IntRect::from_xywh(0, 0, 1, 1).expect("size"), alpha: vec![0; alpha.len()] },
        };
        self.empty = matches!(&self.clip, Clip::Aa { alpha, .. } if alpha.iter().all(|&a| a == 0));
    }

    /// Whether nothing can be drawn: an empty bitmap, or everything clipped away.
    fn clipped_out(&self) -> bool {
        self.width == 0 || self.height == 0 || self.empty
    }

    /// `SKCanvas.DrawPath(path, paint)` with a fill paint of `color` (straight red, green, blue, alpha), Source Over.
    pub fn fill_path(&mut self, path: &SkPath, rule: FillRule, color: [u8; 4], anti_alias: bool) {
        if color[3] == 0 || self.clipped_out() {
            return;
        }
        let (clip_rect, through_aa_clip) = match &self.clip {
            Clip::Rect(r) => (*r, false),
            Clip::Aa { bounds, .. } => (*bounds, true),
        };
        let writes = scan::fill_sk_path_writes(path, rule, false, anti_alias, self.width, self.height, clip_rect, through_aa_clip);
        self.apply(&writes, color, through_aa_clip);
    }

    /// `color` drawn through an A8 coverage mask of `mask_w` columns whose top-left pixel is at (`left`, `top`), as a
    /// draw with a mask filter ends (`SkMaskFilterBase::filterPath`: the filtered mask through the blitter's
    /// `blitMask`), Source Over through the clip.
    pub fn fill_mask(&mut self, left: i32, top: i32, mask_w: u32, mask: &[u8], color: [u8; 4]) {
        if color[3] == 0 || mask_w == 0 || self.clipped_out() {
            return;
        }
        let through_aa_clip = matches!(self.clip, Clip::Aa { .. });
        let (w, h) = (self.width as i32, self.height as i32);
        let writes: Vec<Write> = mask
            .iter()
            .enumerate()
            .filter(|&(_, &a)| a != 0)
            .map(|(i, &alpha)| Write { x: left + (i as u32 % mask_w) as i32, y: top + (i as u32 / mask_w) as i32, alpha, op: Op::Mask })
            .filter(|wr| wr.x >= 0 && wr.y >= 0 && wr.x < w && wr.y < h)
            .collect();
        self.apply(&writes, color, through_aa_clip);
    }

    /// `SKCanvas.Clear(color)`: the pixels inside the clip set to `color` (straight). Skia draws it through the
    /// raster pipeline's uniform colour with Source blending: premultiplied in floats and stored as `(v * 255 + 0.5)`
    /// truncated, or the colour itself on an unpremultiplied bitmap. A partly covering antialiased clip blends it
    /// by the coverage, in floats; that case isn't checked against Skia, as no effect clears through one.
    pub fn clear(&mut self, color: [u8; 4]) {
        let px = if self.unpremul {
            color
        } else {
            let a = color[3] as f32 * (1.0 / 255.0);
            let pm = |c: u8| ((c as f32 * (1.0 / 255.0)) * a * 255.0 + 0.5) as u8;
            [pm(color[0]), pm(color[1]), pm(color[2]), color[3]]
        };
        if self.empty {
            return;
        }
        let w = self.width as usize;
        match &self.clip {
            Clip::Rect(r) => {
                for y in r.top().max(0)..r.bottom().min(self.height as i32) {
                    let row = y as usize * w;
                    self.pixels[row + r.left().max(0) as usize..row + r.right().min(w as i32) as usize].fill(px);
                }
            }
            Clip::Aa { alpha, .. } => {
                for (d, &c) in self.pixels.iter_mut().zip(alpha.iter()) {
                    match c {
                        0 => {}
                        255 => *d = px,
                        c => {
                            let t = c as f32 * (1.0 / 255.0);
                            *d = [0, 1, 2, 3].map(|k| (d[k] as f32 + (px[k] as f32 - d[k] as f32) * t + 0.5) as u8);
                        }
                    }
                }
            }
        }
    }

    /// `SKCanvas.DrawRect(rect, paint)` with an antialiased stroke paint of `width` (more than 0) and miter joins,
    /// under a matrix that keeps rectangles rectangles: `SkScan::AntiFrameRect` (`SkScan_Antihair.cpp`), the outer
    /// hull's partial pixels, the frame's whole ones and the inner hull's, in 24.8 fixed point.
    pub fn frame_rect(&mut self, l: f32, t: f32, r: f32, b: f32, width: f32, color: [u8; 4]) {
        if color[3] == 0 || self.clipped_out() || width.is_nan() || width <= 0.0 {
            return;
        }
        let writes = frame_rect_writes(l, t, r, b, width, self.width as i32, self.height as i32);
        let through_aa_clip = matches!(self.clip, Clip::Aa { .. });
        self.apply(&writes, color, through_aa_clip);
    }

    /// The clip's coverage of every device pixel, row by row (0 outside it), to draw what the canvas does not (text,
    /// shaders) through the same clip.
    pub fn clip_coverage(&self) -> Vec<u8> {
        let (w, h) = (self.width, self.height);
        if self.empty {
            return vec![0; (w * h) as usize];
        }
        match &self.clip {
            Clip::Aa { alpha, .. } => alpha.clone(),
            Clip::Rect(r) => {
                let mut out = vec![0; (w * h) as usize];
                for y in r.top().max(0)..r.bottom().min(h as i32) {
                    for x in r.left().max(0)..r.right().min(w as i32) {
                        out[(y as u32 * w + x as u32) as usize] = 255;
                    }
                }
                out
            }
        }
    }

    /// `SKCanvas.DrawBitmap(bitmap, left, top)` at a whole-pixel offset with no paint, Source Over through the clip.
    /// `pixels` are the bitmap's colours, straight, `width` to a row; `unpremul` is whether the bitmap is
    /// `SKAlphaType.Unpremul`.
    ///
    /// - A premultiplied bitmap takes the legacy blitters: the sprite blitter where the clip holds it whole
    ///   (`SkSpriteBlitter_ARGB32`, `S32A_Opaque_BlitRow32`), else the bitmap shader's (`SkARGB32_Shader_Blitter`)
    ///   behind the antialiased clip's, which blends a partly covered pixel with `S32A_Blend_BlitRow32`
    ///   (`SkBlendARGB32`). Its colours are premultiplied as `SkPreMultiplyARGB` rounds.
    /// - An unpremultiplied one has no legacy blitter, so it is drawn through the raster pipeline in 16-bit lanes
    ///   (`lowp`): `premul`, which divides by 255 exactly (`div255_accurate`), then, at full coverage, the compound
    ///   `srcover_rgba_8888`, which divides as `(v + 255) >> 8` (`div255`); under partial coverage `scale_1_float`
    ///   (inexact) and the `srcover` blend (exact). On an unpremultiplied canvas the pipeline works in floats
    ///   ([`pipeline_over`]).
    pub fn draw_image(&mut self, left: i32, top: i32, width: u32, pixels: &[[u8; 4]], unpremul: bool) {
        self.draw_image_alpha(left, top, width, pixels, unpremul, 255);
    }

    /// [`Canvas::draw_image`] with a paint of `alpha` (`DrawBitmap(bitmap, left, top, paint)`).
    ///
    /// - A premultiplied bitmap takes the sprite blitter's `S32A_Blend_BlitRow32` (`SkBlendARGB32` with the paint's
    ///   alpha). Under an antialiased clip the paint's alpha and the clip's coverage are merged into that blend's
    ///   scale, which is not exact (Skia shades it through the bitmap shader there).
    /// - An unpremultiplied one takes the raster pipeline's `scale_1_float` by the alpha after `premul`, in 16-bit
    ///   lanes (`div255`), or in floats on an unpremultiplied canvas.
    pub fn draw_image_alpha(&mut self, left: i32, top: i32, width: u32, pixels: &[[u8; 4]], unpremul: bool, alpha: u8) {
        if width == 0 || alpha == 0 || self.clipped_out() {
            return;
        }
        let coverage = self.clip_coverage();
        let (w, h) = (self.width as i32, self.height as i32);
        let lowp_div255 = |v: u32| ((v + 255) >> 8) as u8;
        let lowp_div255_accurate = |v: u32| {
            let v = v + 128;
            ((v + (v >> 8)) >> 8) as u8
        };
        for (i, &c) in pixels.iter().enumerate() {
            let (x, y) = (left + (i as u32 % width) as i32, top + (i as u32 / width) as i32);
            if x < 0 || y < 0 || x >= w || y >= h || c[3] == 0 {
                continue;
            }
            let d = (y * w + x) as usize;
            let aa = coverage[d];
            if aa == 0 {
                continue;
            }
            let dst = self.pixels[d];
            self.pixels[d] = if self.unpremul {
                pipeline_over_alpha(dst, c, aa, alpha)
            } else if unpremul {
                let a = c[3] as u32;
                let mut s = [lowp_div255_accurate(c[0] as u32 * a), lowp_div255_accurate(c[1] as u32 * a), lowp_div255_accurate(c[2] as u32 * a), c[3]];
                if alpha != 255 {
                    s = s.map(|v| lowp_div255(v as u32 * alpha as u32));
                }
                if aa != 255 {
                    s = s.map(|v| lowp_div255(v as u32 * aa as u32));
                }
                let inv = 255 - s[3] as u32;
                // A run at full coverage takes the compound `srcover_rgba_8888`, which divides inexactly; a partly
                // covered pixel goes through `scale_1_float` and the `srcover` blend, which divides exactly.
                let div = if aa == 255 { lowp_div255 } else { lowp_div255_accurate };
                [0, 1, 2, 3].map(|k| s[k].saturating_add(div(dst[k] as u32 * inv)))
            } else {
                let a = c[3] as u32;
                let s = [mul_div255_round(c[0] as u32, a) as u8, mul_div255_round(c[1] as u32, a) as u8, mul_div255_round(c[2] as u32, a) as u8, c[3]];
                if aa == 255 && alpha == 255 {
                    add(s, alpha_mul_q(dst, 256 - a))
                } else {
                    blend_argb32(s, dst, mul_div255_round(aa as u32, alpha as u32))
                }
            };
        }
    }

    /// The pixel index, coverage and call of each of `writes` that the clip lets through: through an antialiased
    /// clip's blitter (`SkAAClipBlitter`) when `through_aa_clip`, which multiplies each coverage by the clip's
    /// (`SkMulDiv255Round`), skips a coverage that becomes 0 and turns pairs into runs; else as they are (the writes
    /// lie where the clip is opaque).
    fn clipped(&self, writes: &[Write], through_aa_clip: bool) -> Vec<(usize, u8, Op)> {
        let w = self.width;
        let (clip_rect, aa_clip) = match &self.clip {
            Clip::Rect(r) => (*r, None),
            Clip::Aa { bounds, alpha } => (*bounds, through_aa_clip.then_some(alpha)),
        };
        let mut out = Vec::with_capacity(writes.len());
        for &wr in writes {
            if wr.x < clip_rect.left() || wr.y < clip_rect.top() || wr.x >= clip_rect.right() || wr.y >= clip_rect.bottom() {
                continue;
            }
            let i = (wr.y as u32 * w + wr.x as u32) as usize;
            let (alpha, op) = match aa_clip {
                None => (wr.alpha, wr.op),
                Some(clip) => {
                    let merged = mul_div255_round(wr.alpha as u32, clip[i] as u32) as u8;
                    if merged == 0 {
                        continue;
                    }
                    (merged, if wr.op == Op::Pair { Op::Run } else { wr.op })
                }
            };
            if alpha == 0 && op != Op::Pair {
                continue;
            }
            out.push((i, alpha, op));
        }
        out
    }

    /// Blends `writes` of `color` onto the pixels, through the clip ([`Canvas::clipped`]).
    fn apply(&mut self, writes: &[Write], color: [u8; 4], through_aa_clip: bool) {
        let solid = Solid::new(color);
        for (i, alpha, op) in self.clipped(writes, through_aa_clip) {
            self.pixels[i] = if self.unpremul { pipeline_over(self.pixels[i], color, alpha) } else { solid.blit(self.pixels[i], alpha, op) };
        }
    }

    /// Blends `writes` of `shader` with `blend` and the paint's `alpha` onto the pixels, through the clip, as Skia's
    /// raster pipeline blitter does ([`lowp_blend`] on premultiplied pixels, [`highp_blend`] on unpremultiplied
    /// ones). Every blitter call shades and blends alike there, so only the coverage counts (and, in floats, whether
    /// a full-coverage write was a run). A write with no coverage leaves the pixel as it is.
    fn apply_shader(&mut self, writes: &[Write], through_aa_clip: bool, shader: &Shader, blend: BlendMode, alpha: u8) {
        if alpha == 0 {
            return;
        }
        let stage = if blend == BlendMode::SrcOver && shader.is_opaque() && alpha == 255 { Stage::Src } else { Stage::Mode(blend) };
        let w = self.width as usize;
        for (i, aa, op) in self.clipped(writes, through_aa_clip) {
            if aa == 0 {
                continue;
            }
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            self.pixels[i] = if self.unpremul {
                highp_blend(self.pixels[i], shader.highp(x, y, alpha), aa, op == Op::Run, stage)
            } else {
                lowp_blend(self.pixels[i], shader.lowp(x, y, alpha), aa, op == Op::Run, stage)
            };
        }
    }

    /// `SKCanvas.DrawPath(path, paint)` with a fill paint whose shader is `shader`, blended with `blend`.
    pub fn fill_path_shader(&mut self, path: &SkPath, rule: FillRule, shader: &Shader, blend: BlendMode, anti_alias: bool) {
        if self.clipped_out() {
            return;
        }
        let (clip_rect, through_aa_clip) = match &self.clip {
            Clip::Rect(r) => (*r, false),
            Clip::Aa { bounds, .. } => (*bounds, true),
        };
        let writes = scan::fill_sk_path_writes(path, rule, false, anti_alias, self.width, self.height, clip_rect, through_aa_clip);
        self.apply_shader(&writes, through_aa_clip, shader, blend, 255);
    }

    /// The writes of `SKCanvas.DrawRect(rect, paint)` with a fill paint, and whether they go through the antialiased
    /// clip's blitter.
    fn rect_writes(&self, l: f32, t: f32, r: f32, b: f32, anti_alias: bool) -> (Vec<Write>, bool) {
        // `SkCanvas::onDrawRect` sorts the rectangle; `SkDraw::drawRect` draws nothing for one that isn't finite.
        let (l, r) = if r < l { (r, l) } else { (l, r) };
        let (t, b) = if b < t { (b, t) } else { (t, b) };
        if ![l, t, r, b].iter().all(|v| v.is_finite()) {
            return (Vec::new(), false);
        }
        let (clip_rect, through_aa_clip) = match &self.clip {
            Clip::Rect(r) => (*r, false),
            Clip::Aa { bounds, .. } => (*bounds, true),
        };
        (fill_rect_writes(l, t, r, b, anti_alias, clip_rect, self.width as i32, self.height as i32), through_aa_clip)
    }

    /// `SKCanvas.DrawRect(rect, paint)` with a fill paint of `color` (straight), Source Over, the rectangle `l`, `t`,
    /// `r`, `b` in device space: `SkScan::AntiFillRect` (its edges in 24.8 fixed point), or `SkScan::FillRect` (its
    /// edges rounded) when not antialiased.
    pub fn fill_rect(&mut self, l: f32, t: f32, r: f32, b: f32, color: [u8; 4], anti_alias: bool) {
        if color[3] == 0 || self.clipped_out() {
            return;
        }
        let (writes, through_aa_clip) = self.rect_writes(l, t, r, b, anti_alias);
        self.apply(&writes, color, through_aa_clip);
    }

    /// [`Canvas::fill_rect`] with a paint whose shader is `shader`, blended with `blend`.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rect_shader(&mut self, l: f32, t: f32, r: f32, b: f32, shader: &Shader, blend: BlendMode, anti_alias: bool) {
        if self.clipped_out() {
            return;
        }
        let (writes, through_aa_clip) = self.rect_writes(l, t, r, b, anti_alias);
        self.apply_shader(&writes, through_aa_clip, shader, blend, 255);
    }

    /// `SKCanvas.DrawPath(path, paint)` (and `DrawLine`) with a stroke paint whose shader is `shader`, blended with
    /// `blend`, as [`Canvas::stroke_path`] strokes. A stroke no wider than a pixel is a hairline only where the blend
    /// takes coverage as alpha (`SkDrawTreatAsHairline` in `SkDraw::drawPath`), the paint's alpha then scaled by the
    /// width; otherwise it is stroked as it is.
    pub fn stroke_path_shader(&mut self, path: &SkPath, stroke: &tiny_skia::Stroke, shader: &Shader, blend: BlendMode, anti_alias: bool) {
        if stroke.width.is_nan() || stroke.width < 0.0 || self.clipped_out() {
            return;
        }
        let hairline = stroke.width == 0.0 || (anti_alias && (stroke.width == 1.0 || (stroke.width < 1.0 && blend.coverage_as_alpha())));
        if hairline {
            let alpha = if stroke.width == 0.0 || stroke.width == 1.0 { 255 } else { ((255 * (stroke.width * 256.0) as i32) >> 8) as u8 };
            let (writes, through_aa_clip) = self.hairline_writes(path, stroke.line_cap, anti_alias);
            self.apply_shader(&writes, through_aa_clip, shader, blend, alpha);
            return;
        }
        if !path.is_finite() {
            return;
        }
        let outline = if crate::sk_stroke::supports(stroke) {
            crate::sk_stroke::stroke_path(path, stroke, 1.0)
        } else {
            let Some(flat) = path.to_path() else { return };
            let Some(outline) = flat.stroke(stroke, 1.0) else { return };
            SkPath::from_path(&outline)
        };
        if outline.is_finite() {
            self.fill_path_shader(&outline, FillRule::Winding, shader, blend, anti_alias);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hairlines_with_huge_points_draw_as_skia_does() {
        let hair = tiny_skia::Stroke { width: 0.0, ..Default::default() };
        // Finite points whose product overflows are still drawn.
        let mut c = Canvas::new(40, 40);
        let mut p = SkPath::new();
        p.move_to(1e20, 1e20);
        p.line_to(10.0, 10.0);
        c.stroke_path(&p, &hair, [0, 0, 0, 255], true);
        assert!(c.pixels().iter().any(|px| px[3] != 0));
        // A curve that subdivides into NaN points draws nothing, as on x64.
        let mut c = Canvas::new(40, 40);
        let mut p = SkPath::new();
        p.move_to(-3e38, 0.0);
        p.quad_to(3e38, 0.0, -3e38, 40.0);
        c.stroke_path(&p, &hair, [0, 0, 0, 255], true);
        assert!(c.pixels().iter().all(|px| px[3] == 0));
    }

    #[test]
    fn an_empty_canvas_draws_nothing() {
        let mut rect = SkPath::new();
        rect.add_rect(0.0, 0.0, 10.0, 10.0, 0);
        for (w, h) in [(0, 10), (10, 0)] {
            let mut c = Canvas::new(w, h);
            c.clip_path(&rect, FillRule::Winding);
            c.fill_path(&rect, FillRule::Winding, [200, 100, 50, 255], true);
            c.stroke_path(&rect, &tiny_skia::Stroke { width: 3.0, ..Default::default() }, [0, 0, 0, 255], true);
            assert!(c.pixels().is_empty());
        }
    }

    #[test]
    fn a_whole_pixel_rectangle_clip_is_a_rectangle() {
        let mut c = Canvas::new(40, 40);
        let mut rect = SkPath::new();
        rect.add_rect(10.0, 10.0, 30.0, 30.0, 0);
        c.clip_path(&rect, FillRule::Winding);
        assert!(matches!(c.clip, Clip::Rect(r) if r == IntRect::from_ltrb(10, 10, 30, 30).unwrap()));
        let mut circle = SkPath::new();
        circle.add_circle(20.0, 20.0, 8.0);
        c.clip_path(&circle, FillRule::Winding);
        assert!(matches!(c.clip, Clip::Aa { .. }));
    }

    #[test]
    fn a_frame_rect_on_whole_pixels_halves_its_edges() {
        // A 1 px stroke centred on whole-pixel edges covers half of the pixel on each side, its corners included.
        let mut c = Canvas::new(12, 12);
        c.frame_rect(2.0, 2.0, 10.0, 10.0, 1.0, [0, 0, 0, 255]);
        let a = |x: u32, y: u32| c.pixels()[(y * 12 + x) as usize][3];
        assert_eq!(a(1, 1), 64);
        assert_eq!((a(5, 1), a(5, 2), a(1, 5), a(2, 5)), (128, 128, 128, 128));
        assert_eq!((a(5, 5), a(5, 3), a(0, 0)), (0, 0, 0));
        // A 2 px stroke on whole pixels is solid.
        let mut c = Canvas::new(12, 12);
        c.frame_rect(2.0, 2.0, 10.0, 10.0, 2.0, [0, 0, 0, 255]);
        let a = |x: u32, y: u32| c.pixels()[(y * 12 + x) as usize][3];
        assert_eq!((a(1, 1), a(2, 2), a(5, 1), a(3, 3)), (255, 255, 255, 0));
    }

    #[test]
    fn the_analytic_rect_blur_is_symmetric_and_falls_back_when_small() {
        assert_eq!(gaussian_integral(-2.0), 1.0);
        assert_eq!(gaussian_integral(2.0), 0.0);
        assert!((gaussian_integral(0.0) - 0.5).abs() < 1e-6);
        let mut c = Canvas::new(80, 80);
        assert!(c.fill_rect_blurred(20.0, 20.0, 60.0, 60.0, 3.0, [0, 0, 0, 255]));
        let a = |x: u32, y: u32| c.pixels()[(y * 80 + x) as usize][3];
        assert_eq!(a(40, 40), 255);
        assert_eq!((a(20, 40), a(59, 40), a(40, 20), a(40, 59)), (a(20, 40), a(20, 40), a(20, 40), a(20, 40)));
        assert!(a(20, 40) > 64 && a(20, 40) < 192);
        assert_eq!(a(5, 5), 0);
        // Too small for its blur: Skia blurs the rectangle's mask instead, which the caller draws.
        assert!(!Canvas::new(80, 80).fill_rect_blurred(30.0, 30.0, 36.0, 36.0, 6.0, [0, 0, 0, 255]));
    }

    #[test]
    fn images_blend_as_skia_blits_them() {
        // Premultiplied: `S32A_Opaque_BlitRow32` over the pixel.
        let mut c = Canvas::new(1, 1);
        c.pixels_mut()[0] = [250, 249, 245, 255];
        c.draw_image(0, 0, 1, &[[131, 0, 191, 64]], false);
        assert_eq!(c.pixels()[0], [220, 186, 231, 255]);
        // Unpremultiplied: the lowp pipeline, `premul` exact and `srcover` with the inexact division.
        let mut c = Canvas::new(1, 1);
        c.pixels_mut()[0] = [250, 249, 245, 255];
        c.draw_image(0, 0, 1, &[[131, 0, 191, 64]], true);
        assert_eq!(c.pixels()[0], [220, 186, 231, 255]);
        // Through an antialiased clip, a pixel the clip leaves out is left alone.
        let mut c = Canvas::new(8, 8);
        let mut circle = SkPath::new();
        circle.add_circle(4.0, 4.0, 3.0);
        c.clip_path(&circle, FillRule::Winding);
        c.draw_image(0, 0, 8, &[[255, 0, 0, 255]; 64], false);
        assert_eq!(c.pixels()[0], [0, 0, 0, 0]);
        assert_eq!(c.pixels()[4 * 8 + 4], [255, 0, 0, 255]);
    }

    #[test]
    fn bitmaps_draw_with_a_paints_alpha() {
        // Premultiplied: `SkBlendARGB32` with the alpha, `(c * (alpha + 1)) >> 8` over a transparent pixel.
        let mut c = Canvas::new(1, 1);
        c.draw_image_alpha(0, 0, 1, &[[200, 100, 50, 255]], false, 51);
        assert_eq!(c.pixels()[0], [40, 20, 10, 51]);
        // Unpremultiplied: `scale_1_float` after `premul`, dividing as `(v + 255) >> 8`.
        let mut c = Canvas::new(1, 1);
        c.draw_image_alpha(0, 0, 1, &[[200, 100, 50, 255]], true, 51);
        assert_eq!(c.pixels()[0], [40, 20, 10, 51]);
        // No alpha, no change.
        c.draw_image_alpha(0, 0, 1, &[[0, 0, 0, 255]], false, 0);
        assert_eq!(c.pixels()[0], [40, 20, 10, 51]);
    }

    #[test]
    fn thin_strokes_are_hairlines_only_where_coverage_is_alpha() {
        let mut line = SkPath::new();
        line.move_to(2.0, 5.5);
        line.line_to(18.0, 5.5);
        let thin = tiny_skia::Stroke { width: 0.5, ..Default::default() };
        // A hairline: its row at the width's share of full coverage (128 of 256, so 127).
        let hair = stroke_coverage(&line, &thin, true, 20, 10);
        assert_eq!(hair[5 * 20 + 10], 127);
        // Stroked as it is: half a pixel of a row.
        let stroked = stroke_coverage(&line, &thin, false, 20, 10);
        assert!((120..=136).contains(&stroked[5 * 20 + 10]), "{}", stroked[5 * 20 + 10]);
        assert_eq!((hair[0], stroked[0]), (0, 0));
        // Wide: the full row.
        let wide = tiny_skia::Stroke { width: 3.0, ..Default::default() };
        assert_eq!(stroke_coverage(&line, &wide, true, 20, 10)[5 * 20 + 10], 255);
    }

    #[test]
    fn clear_keeps_to_the_clip() {
        let mut c = Canvas::new(4, 4);
        c.clear([255, 0, 0, 128]);
        assert_eq!(c.pixels()[0], [128, 0, 0, 128]);
        let mut rect = SkPath::new();
        rect.add_rect(1.0, 1.0, 3.0, 3.0, 0);
        c.save();
        c.clip_path(&rect, FillRule::Winding);
        c.clear([0, 0, 255, 255]);
        c.restore();
        assert_eq!((c.pixels()[0], c.pixels()[5]), ([128, 0, 0, 128], [0, 0, 255, 255]));
    }

    #[test]
    fn antialiased_rectangles_cover_their_fractions() {
        // `SkScan::AntiFillRect`: a half pixel on the left, the rest whole. A one-row rectangle's coverage is
        // `SkAlphaMul(255, 128)`. Not antialiased, the edges round.
        let mut c = Canvas::new(6, 2);
        c.fill_rect(1.5, 0.0, 4.0, 1.0, [0, 0, 0, 255], true);
        let a = |c: &Canvas, x: usize| c.pixels()[x][3];
        assert_eq!((a(&c, 0), a(&c, 1), a(&c, 2), a(&c, 3), a(&c, 4)), (0, 127, 255, 255, 0));
        let mut c = Canvas::new(6, 4);
        c.fill_rect(1.5, 0.0, 4.0, 3.0, [0, 0, 0, 255], true);
        assert_eq!((c.pixels()[6 + 1][3], c.pixels()[6 + 2][3]), (128, 255));
        let mut c = Canvas::new(6, 2);
        c.fill_rect(1.5, 0.0, 3.4, 1.0, [0, 0, 0, 255], false);
        assert_eq!((a(&c, 1), a(&c, 2), a(&c, 3)), (0, 255, 0));
    }

    #[test]
    fn shader_blends_divide_as_the_16_bit_pipeline_does() {
        let s = [1, 0, 0, 1];
        // Screen divides exactly (`div255_accurate`): 1 + 6 - round(6 / 255) = 7.
        assert_eq!(lowp_blend([6, 0, 0, 255], s, 255, true, Stage::Mode(BlendMode::Screen))[0], 7);
        // A full-coverage run of Source Over takes `srcover_rgba_8888`, which divides as `(v + 255) >> 8`; a mask
        // write takes the exact `srcover` stage.
        // 27 * (255 - 236) = 513: 3 by `div255`, 2 exactly.
        let s = [0, 0, 0, 236];
        assert_eq!(lowp_blend([27, 0, 0, 255], s, 255, true, Stage::Mode(BlendMode::SrcOver)), [3, 0, 0, 255]);
        assert_eq!(lowp_blend([27, 0, 0, 255], s, 255, false, Stage::Mode(BlendMode::SrcOver)), [2, 0, 0, 255]);
        // Source of an opaque colour replaces the pixel at full coverage and mixes by the coverage otherwise.
        assert_eq!(lowp_blend([0, 0, 0, 255], [255, 255, 255, 255], 255, false, Stage::Src), [255, 255, 255, 255]);
        assert_eq!(lowp_blend([0, 0, 0, 255], [255, 255, 255, 255], 128, true, Stage::Src), [128, 128, 128, 255]);
        // DstIn keeps the pixel by the shader's alpha.
        assert_eq!(lowp_blend([200, 100, 50, 255], [255, 255, 255, 128], 255, true, Stage::Mode(BlendMode::DstIn)), [100, 50, 25, 128]);
    }

    #[test]
    fn a_gradient_fills_a_rectangle_through_the_clip() {
        let shader = Shader::linear((0.0, 0.0), (10.0, 0.0), &[[0, 0, 0, 255], [255, 255, 255, 255]], None, crate::sk_shader::TileMode::Clamp).unwrap();
        let mut c = Canvas::new(10, 4);
        let mut clip = SkPath::new();
        clip.add_rect(0.0, 0.0, 5.0, 4.0, 0);
        c.clip_path(&clip, FillRule::Winding);
        c.fill_rect_shader(0.0, 0.0, 10.0, 4.0, &shader, BlendMode::SrcOver, true);
        // Pixel 2's centre is at t = 0.25: 63.75 + 0.5 -> 64, opaque.
        assert_eq!(c.pixels()[2], [64, 64, 64, 255]);
        assert_eq!(c.pixels()[7], [0, 0, 0, 0]);
        // On an unpremultiplied canvas the float pipeline rounds 63.75 to 64 too.
        let mut c = Canvas::new_unpremul(10, 1);
        c.fill_rect_shader(0.0, 0.0, 10.0, 1.0, &shader, BlendMode::SrcOver, true);
        assert_eq!(c.pixels()[2], [64, 64, 64, 255]);
    }

    #[test]
    fn blitter_formulas_keep_full_and_empty_coverage() {
        let d = [10, 20, 30, 200];
        for color in [[0, 0, 0, 255], [200, 100, 50, 255], [200, 100, 50, 128]] {
            let s = Solid::new(color);
            // Full coverage of an opaque colour replaces the pixel, whatever the call.
            if color[3] == 255 {
                for op in [Op::Run, Op::V] {
                    assert_eq!(s.blit(d, 255, op), s.pm);
                }
            }
            // No coverage leaves a run, a column and a mask pixel alone.
            assert_eq!(s.blit(d, 0, Op::Mask), d);
        }
        assert_eq!(Solid::new([200, 100, 50, 128]).pm, [100, 50, 25, 128]);
        assert_eq!(Solid::new([200, 100, 50, 128]).pm_round, [100, 50, 25, 128]);
        assert_eq!(color32([0, 0, 0, 0], [100, 50, 25, 128]), [100, 50, 25, 128]);
    }
}
