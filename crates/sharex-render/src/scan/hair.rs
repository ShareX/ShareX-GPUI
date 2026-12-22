//! Hairlines as Skia m119 draws them (`SkScan::AntiHairPath`, `SkScan::HairPath` and their square and round cap
//! forms, which `SkDraw::drawPath` picks for a stroke of width 0): the path walked verb by verb (`hair_path`), each
//! end of an open contour moved out for a square or round cap (`extend_pts`), curves cut into lines (`hair_quad`,
//! `hair_cubic`, `SkAutoConicToQuads`), each line clipped in floats (`SkLineClipper::IntersectLine`) and drawn by the
//! antialiased hairline blitters (`do_anti_hairline`) or the aliased line walk (`SkScan::HairLineRgn`).
//!
//! Every blitter call goes to a [`Target`] as the call Skia's blitter gets: `blitAntiH2` and `blitAntiV2` as pairs,
//! `blitV` as a column, `blitH` and `blitAntiH` as runs. Where a line isn't within the clip, Skia wraps the blitter in
//! an `SkRectClipBlitter`, which has no `blitAntiH2` or `blitAntiV2`: its base class sends those through `blitAntiH`,
//! so they arrive as runs.
//!
//! Ported from Skia m119 (BSD-3-Clause, Copyright The Android Open Source Project and Google Inc.):
//! `SkScan_Antihair.cpp`, `SkScan_Hairline.cpp`, `SkLineClipper.cpp` (`IntersectLine`), `SkGeometry.cpp`
//! (`SkQuadCoeff`, `SkCubicCoeff`, `SkChopCubicAtMaxCurvature`), `SkPoint.cpp` (`setLength`) and `SkBlitter.cpp`
//! (`SkRectClipBlitter`), with tiny-skia 0.11.4's port (`scan/hairline.rs`, `scan/hairline_aa.rs`, BSD-3-Clause,
//! Copyright Yevhenii Reizner) as the starting point.

use super::builder::{sect_with_horizontal, sect_with_vertical};
use super::fixed::{FDot6, Fixed, FIXED_HALF, clz, fdot6_round, fdot6_to_fixed, fixed_ceil_to_int, fixed_div, fixed_floor_to_int, left_shift, scalar_to_fdot6};
use super::geometry::{chop_cubic_at_many, pt};
use super::target::Target;
use crate::sk_path::{SkPath, Verb, conic_to_quads};
use tiny_skia::{LineCap, Point};

/// An integer rectangle, left and top inclusive, which may be empty (`SkIRect`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IRect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl IRect {
    fn is_empty(&self) -> bool {
        self.r as i64 - self.l as i64 <= 0 || self.b as i64 - self.t as i64 <= 0
    }

    /// `SkIRect::intersect`: the overlap, `None` when it is empty.
    fn intersect(&self, o: &IRect) -> Option<IRect> {
        let r = IRect { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) };
        (!r.is_empty()).then_some(r)
    }

    /// `SkIRect::contains(const SkIRect&)`.
    fn contains(&self, o: &IRect) -> bool {
        !o.is_empty() && !self.is_empty() && self.l <= o.l && self.t <= o.t && self.r >= o.r && self.b >= o.b
    }
}

/// A float rectangle that may be empty or a line (`SkRect` as the hairline culling uses it).
#[derive(Clone, Copy, Debug)]
struct FRect {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl FRect {
    fn of(r: IRect) -> Self {
        FRect { l: r.l as f32, t: r.t as f32, r: r.r as f32, b: r.b as f32 }
    }

    fn outset(&self, d: f32) -> Self {
        FRect { l: self.l - d, t: self.t - d, r: self.r + d, b: self.b + d }
    }

    /// The bounds of `pts` (`compute_nocheck_quad_bounds`, `compute_nocheck_cubic_bounds`).
    fn bounds(pts: &[Point]) -> Self {
        let mut r = FRect { l: pts[0].x, t: pts[0].y, r: pts[0].x, b: pts[0].y };
        for p in &pts[1..] {
            // `skvx::min` and `max`: `b < a ? b : a` and `a < b ? b : a`.
            r.l = if p.x < r.l { p.x } else { r.l };
            r.t = if p.y < r.t { p.y } else { r.t };
            r.r = if r.r < p.x { p.x } else { r.r };
            r.b = if r.b < p.y { p.y } else { r.b };
        }
        r
    }
}

/// `geometric_overlap`.
fn geometric_overlap(a: &FRect, b: &FRect) -> bool {
    a.l < b.r && b.l < a.r && a.t < b.b && b.t < a.b
}

/// `geometric_contains`.
fn geometric_contains(outer: &FRect, inner: &FRect) -> bool {
    inner.r <= outer.r && inner.l >= outer.l && inner.b <= outer.b && inner.t >= outer.t
}

/// The raster clip a hairline is drawn through (`SkRasterClip`).
pub(crate) enum HairClip<'a> {
    /// A whole-pixel rectangle (`isBW`, `isRect`).
    Rect(IRect),
    /// An antialiased clip: its bounds, and whether it covers a rectangle fully (`SkAAClip::quickContains`).
    Aa { bounds: IRect, quick_contains: &'a dyn Fn(IRect) -> bool },
}

/// The blitter a line draws into: the device's, wrapped in an `SkRectClipBlitter` when `clip` is set.
struct Blit<'a> {
    t: &'a mut Target,
    clip: Option<IRect>,
}

impl Blit<'_> {
    /// The columns of a run from `x`, `n` wide, on row `y` that the clip keeps.
    fn cut_run(&self, x: i32, y: i32, n: i32) -> Option<(i32, i32)> {
        match self.clip {
            None => Some((x, n)),
            Some(c) => {
                if y < c.t || y >= c.b {
                    return None;
                }
                let (l, r) = (x.max(c.l), (x + n).min(c.r));
                (r > l).then_some((l, r - l))
            }
        }
    }

    fn blit_h(&mut self, x: i32, y: i32, n: i32) {
        if let Some((x, n)) = self.cut_run(x, y, n) {
            self.t.blit_h(x, y, n);
        }
    }

    /// `call_hline_blitter`: `blitAntiH` with one run of `n` pixels at `alpha`.
    fn anti_run(&mut self, x: i32, y: i32, n: i32, alpha: u8) {
        if let Some((x, n)) = self.cut_run(x, y, n) {
            self.t.blit_anti_run(x, y, n, alpha);
        }
    }

    fn blit_v(&mut self, x: i32, y: i32, h: i32, alpha: u8) {
        let (mut y0, mut y1) = (y, y + h);
        if let Some(c) = self.clip {
            if x < c.l || x >= c.r {
                return;
            }
            (y0, y1) = (y0.max(c.t), y1.min(c.b));
        }
        if y0 < y1 {
            self.t.blit_v(x, y0, y1 - y0, alpha);
        }
    }

    fn anti_h2(&mut self, x: i32, y: i32, a0: u8, a1: u8) {
        if self.clip.is_none() {
            self.t.blit_anti_h2(x, y, a0, a1);
        } else {
            // `SkBlitter::blitAntiH2`: one `blitAntiH` of two one-pixel runs.
            self.anti_run(x, y, 1, a0);
            self.anti_run(x + 1, y, 1, a1);
        }
    }

    fn anti_v2(&mut self, x: i32, y: i32, a0: u8, a1: u8) {
        if self.clip.is_none() {
            self.t.blit_anti_v2(x, y, a0, a1);
        } else {
            // `SkBlitter::blitAntiV2`: a `blitAntiH` for each pixel.
            self.anti_run(x, y, 1, a0);
            self.anti_run(x, y + 1, 1, a1);
        }
    }
}

// --- SkLineClipper::IntersectLine ----------------------------------------------------------------------------------

/// `nestedLT`.
fn nested_lt(a: f32, b: f32, dim: f32) -> bool {
    a <= b && (a < b || dim > 0.0)
}

/// `SkLineClipper::IntersectLine`: the part of the line within `clip`, `None` when there is none (a line along a
/// side of the clip is kept).
fn intersect_line(src: [Point; 2], clip: &FRect) -> Option<[Point; 2]> {
    let b = FRect::bounds(&src);
    if clip.l <= b.l && clip.t <= b.t && clip.r >= b.r && clip.b >= b.b {
        return Some(src);
    }
    if nested_lt(b.r, clip.l, b.r - b.l) || nested_lt(clip.r, b.l, b.r - b.l) || nested_lt(b.b, clip.t, b.b - b.t) || nested_lt(clip.b, b.t, b.b - b.t) {
        return None;
    }
    let (i0, i1) = if src[0].y < src[1].y { (0, 1) } else { (1, 0) };
    let mut tmp = src;
    if tmp[i0].y < clip.t {
        tmp[i0] = pt(sect_with_horizontal(&src, clip.t), clip.t);
    }
    if tmp[i1].y > clip.b {
        tmp[i1] = pt(sect_with_horizontal(&src, clip.b), clip.b);
    }
    let (i0, i1) = if tmp[0].x < tmp[1].x { (0, 1) } else { (1, 0) };
    if (tmp[i1].x <= clip.l || tmp[i0].x >= clip.r) && (tmp[0].x != tmp[1].x || tmp[0].x < clip.l || tmp[0].x > clip.r) {
        return None;
    }
    if tmp[i0].x < clip.l {
        tmp[i0] = pt(clip.l, sect_with_vertical(&tmp, clip.l));
    }
    if tmp[i1].x > clip.r {
        tmp[i1] = pt(clip.r, sect_with_vertical(&tmp, clip.r));
    }
    Some(tmp)
}

/// The range a hairline's points are cut to first, so they fit in `SkFixed`.
const FIXED_BOUNDS: FRect = FRect { l: -32767.0, t: -32767.0, r: 32767.0, b: 32767.0 };

// --- SkScan_Antihair.cpp -------------------------------------------------------------------------------------------

/// `SmallDot6Scale`.
fn small_dot6_scale(value: i32, dot6: i32) -> u8 {
    ((value * dot6) >> 6) as u8
}

/// Which of Skia's four hairline blitters draws the line.
#[derive(Clone, Copy)]
enum Hair {
    /// `HLine_SkAntiHairBlitter`: horizontal, runs on the two rows it straddles.
    HLine,
    /// `Horish_SkAntiHairBlitter`: mostly horizontal, a `blitAntiV2` a column.
    Horish,
    /// `VLine_SkAntiHairBlitter`: vertical, a `blitV` on each of the two columns it straddles.
    VLine,
    /// `Vertish_SkAntiHairBlitter`: mostly vertical, a `blitAntiH2` a row.
    Vertish,
}

impl Hair {
    /// `drawCap`: the end column (or row) `x`, which the line covers `mod64` 64ths of.
    fn draw_cap(self, b: &mut Blit, x: i32, f: Fixed, slope: Fixed, mod64: i32) -> Fixed {
        let f = f.wrapping_add(FIXED_HALF);
        let i = f >> 16;
        let a = (f >> 8) & 0xFF;
        match self {
            Hair::HLine => {
                let ma = small_dot6_scale(a, mod64);
                if ma != 0 {
                    b.anti_run(x, i, 1, ma);
                }
                let ma = small_dot6_scale(255 - a, mod64);
                if ma != 0 {
                    b.anti_run(x, i - 1, 1, ma);
                }
                f.wrapping_sub(FIXED_HALF)
            }
            Hair::Horish => {
                b.anti_v2(x, i - 1, small_dot6_scale(255 - a, mod64), small_dot6_scale(a, mod64));
                f.wrapping_add(slope).wrapping_sub(FIXED_HALF)
            }
            Hair::VLine => {
                let ma = small_dot6_scale(a, mod64);
                if ma != 0 {
                    b.blit_v(i, x, 1, ma);
                }
                let ma = small_dot6_scale(255 - a, mod64);
                if ma != 0 {
                    b.blit_v(i - 1, x, 1, ma);
                }
                f.wrapping_sub(FIXED_HALF)
            }
            Hair::Vertish => {
                b.anti_h2(i - 1, x, small_dot6_scale(255 - a, mod64), small_dot6_scale(a, mod64));
                f.wrapping_add(slope).wrapping_sub(FIXED_HALF)
            }
        }
    }

    /// `drawLine`: the full columns (or rows) from `x` to `stop`.
    fn draw_line(self, b: &mut Blit, mut x: i32, stop: i32, f: Fixed, slope: Fixed) -> Fixed {
        let mut f = f.wrapping_add(FIXED_HALF);
        match self {
            Hair::HLine | Hair::VLine => {
                let i = f >> 16;
                let a = ((f >> 8) & 0xFF) as u8;
                let horizontal = matches!(self, Hair::HLine);
                if a != 0 {
                    if horizontal { b.anti_run(x, i, stop - x, a) } else { b.blit_v(i, x, stop - x, a) }
                }
                let a = 255 - a;
                if a != 0 {
                    if horizontal { b.anti_run(x, i - 1, stop - x, a) } else { b.blit_v(i - 1, x, stop - x, a) }
                }
            }
            Hair::Horish | Hair::Vertish => loop {
                let i = f >> 16;
                let a = ((f >> 8) & 0xFF) as u8;
                if matches!(self, Hair::Horish) {
                    b.anti_v2(x, i - 1, 255 - a, a);
                } else {
                    b.anti_h2(i - 1, x, 255 - a, a);
                }
                f = f.wrapping_add(slope);
                x += 1;
                if x >= stop {
                    break;
                }
            },
        }
        f.wrapping_sub(FIXED_HALF)
    }
}

/// `fastfixdiv`.
fn fast_fix_div(a: FDot6, b: FDot6) -> Fixed {
    left_shift(a, 16) / b
}

/// `contribution_64`: the fraction of a pixel, 64 for a whole one.
fn contribution_64(ordinate: FDot6) -> i32 {
    ((ordinate - 1) & 63) + 1
}

/// `do_anti_hairline`: one line in 26.6, within `clip` when given.
fn do_anti_hairline(mut x0: FDot6, mut y0: FDot6, mut x1: FDot6, mut y1: FDot6, mut clip: Option<IRect>, t: &mut Target) {
    // `any_bad_ints`: a huge or NaN float came through as 0x80000000.
    if [x0, y0, x1, y1].contains(&i32::MIN) {
        return;
    }
    if (x1 - x0).abs() > 511 * 64 || (y1 - y0).abs() > 511 * 64 {
        let (hx, hy) = ((x0 >> 1) + (x1 >> 1), (y0 >> 1) + (y1 >> 1));
        do_anti_hairline(x0, y0, hx, hy, clip, t);
        do_anti_hairline(hx, hy, x1, y1, clip, t);
        return;
    }
    let (mut scale_start, mut scale_stop, mut istart, mut istop, mut fstart, slope, hair);
    if (x1 - x0).abs() > (y1 - y0).abs() {
        // Mostly horizontal, drawn left to right.
        if x0 > x1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        istart = x0 >> 6;
        istop = (x1 + 63) >> 6;
        fstart = fdot6_to_fixed(y0);
        if y0 == y1 {
            slope = 0;
            hair = Hair::HLine;
        } else {
            slope = fast_fix_div(y1 - y0, x1 - x0);
            fstart = fstart.wrapping_add((slope.wrapping_mul(32 - (x0 & 63)) + 32) >> 6);
            hair = Hair::Horish;
        }
        if istop - istart == 1 {
            scale_start = x1 - x0;
            scale_stop = 0;
        } else {
            scale_start = 64 - (x0 & 63);
            scale_stop = x1 & 63;
        }
        if let Some(c) = clip {
            if istart >= c.r || istop <= c.l {
                return;
            }
            if istart < c.l {
                fstart = fstart.wrapping_add(slope.wrapping_mul(c.l - istart));
                istart = c.l;
                scale_start = 64;
                if istop - istart == 1 {
                    scale_start = contribution_64(x1);
                    scale_stop = 0;
                }
            }
            if istop > c.r {
                istop = c.r;
                scale_stop = 0;
            }
            if istart == istop {
                return;
            }
            // Whether the rows it reaches lie within the clip, a row more each way (`OUTSET_BEFORE_CLIP_TEST`).
            let end = fstart.wrapping_add((istop - istart - 1).wrapping_mul(slope));
            let (top, bottom) = if slope >= 0 {
                (fixed_floor_to_int(fstart.wrapping_sub(FIXED_HALF)), fixed_ceil_to_int(end.wrapping_add(FIXED_HALF)))
            } else {
                (fixed_floor_to_int(end.wrapping_sub(FIXED_HALF)), fixed_ceil_to_int(fstart.wrapping_add(FIXED_HALF)))
            };
            let (top, bottom) = (top - 1, bottom + 1);
            if top >= c.b || bottom <= c.t {
                return;
            }
            if c.t <= top && c.b >= bottom {
                clip = None;
            }
        }
    } else {
        // Mostly vertical, drawn top to bottom.
        if y0 > y1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        istart = y0 >> 6;
        istop = (y1 + 63) >> 6;
        fstart = fdot6_to_fixed(x0);
        if x0 == x1 {
            if y0 == y1 {
                return;
            }
            slope = 0;
            hair = Hair::VLine;
        } else {
            slope = fast_fix_div(x1 - x0, y1 - y0);
            fstart = fstart.wrapping_add((slope.wrapping_mul(32 - (y0 & 63)) + 32) >> 6);
            hair = Hair::Vertish;
        }
        if istop - istart == 1 {
            scale_start = y1 - y0;
            scale_stop = 0;
        } else {
            scale_start = 64 - (y0 & 63);
            scale_stop = y1 & 63;
        }
        if let Some(c) = clip {
            if istart >= c.b || istop <= c.t {
                return;
            }
            if istart < c.t {
                fstart = fstart.wrapping_add(slope.wrapping_mul(c.t - istart));
                istart = c.t;
                scale_start = 64;
                if istop - istart == 1 {
                    scale_start = contribution_64(y1);
                    scale_stop = 0;
                }
            }
            if istop > c.b {
                istop = c.b;
                scale_stop = 0;
            }
            if istart == istop {
                return;
            }
            let end = fstart.wrapping_add((istop - istart - 1).wrapping_mul(slope));
            let (left, right) = if slope >= 0 {
                (fixed_floor_to_int(fstart.wrapping_sub(FIXED_HALF)), fixed_ceil_to_int(end.wrapping_add(FIXED_HALF)))
            } else {
                (fixed_floor_to_int(end.wrapping_sub(FIXED_HALF)), fixed_ceil_to_int(fstart.wrapping_add(FIXED_HALF)))
            };
            let (left, right) = (left - 1, right + 1);
            if left >= c.r || right <= c.l {
                return;
            }
            if c.l <= left && c.r >= right {
                clip = None;
            }
        }
    }
    let mut b = Blit { t, clip };
    fstart = hair.draw_cap(&mut b, istart, fstart, slope, scale_start);
    istart += 1;
    let full = istop - istart - (scale_stop > 0) as i32;
    if full > 0 {
        fstart = hair.draw_line(&mut b, istart, istart + full, fstart, slope);
    }
    if scale_stop > 0 {
        hair.draw_cap(&mut b, istop - 1, fstart, slope, scale_stop);
    }
}

/// `SkScan::AntiHairLineRgn`: the polyline `pts`, within the rectangle `clip` when given.
fn anti_hair_line_rgn(pts: &[Point], clip: Option<IRect>, t: &mut Target) {
    // Antialiased hairlines reach half a pixel past their points, so the float clip is a pixel larger.
    let clip_bounds = clip.map(|c| FRect::of(c).outset(1.0));
    for seg in pts.windows(2) {
        let Some(mut p) = intersect_line([seg[0], seg[1]], &FIXED_BOUNDS) else { continue };
        // Finite but huge curve points can subdivide into NaN, which every comparison lets through. Skia's float to
        // int conversion makes it 0x80000000 on x86, and the bad-int and bounds tests then drop the segment.
        if !p.iter().all(|q| q.x.is_finite() && q.y.is_finite()) {
            continue;
        }
        if let Some(cb) = &clip_bounds {
            match intersect_line(p, cb) {
                Some(q) => p = q,
                None => continue,
            }
        }
        let (x0, y0, x1, y1) = (scalar_to_fdot6(p[0].x), scalar_to_fdot6(p[0].y), scalar_to_fdot6(p[1].x), scalar_to_fdot6(p[1].y));
        if let Some(c) = clip {
            let ir = IRect { l: (x0.min(x1) >> 6) - 1, t: (y0.min(y1) >> 6) - 1, r: ((x0.max(x1) + 63) >> 6) + 1, b: ((y0.max(y1) + 63) >> 6) + 1 };
            // `quickReject`, then `quickContains`; a rectangle region's `Cliperator` gives the overlap.
            let Some(overlap) = c.intersect(&ir) else { continue };
            if !c.contains(&ir) {
                do_anti_hairline(x0, y0, x1, y1, Some(overlap), t);
                continue;
            }
        }
        do_anti_hairline(x0, y0, x1, y1, None, t);
    }
}

// --- SkScan_Hairline.cpp -------------------------------------------------------------------------------------------

/// `SkScan::HairLineRgn`: the aliased polyline `pts`, within the rectangle `clip` when given.
fn hair_line_rgn(pts: &[Point], clip: Option<IRect>, t: &mut Target) {
    let clip_bounds = clip.map(FRect::of);
    for seg in pts.windows(2) {
        let Some(mut p) = intersect_line([seg[0], seg[1]], &FIXED_BOUNDS) else { continue };
        // Finite but huge curve points can subdivide into NaN, which every comparison lets through. Skia's float to
        // int conversion makes it 0x80000000 on x86, and the bad-int and bounds tests then drop the segment.
        if !p.iter().all(|q| q.x.is_finite() && q.y.is_finite()) {
            continue;
        }
        if let Some(cb) = &clip_bounds {
            match intersect_line(p, cb) {
                Some(q) => p = q,
                None => continue,
            }
        }
        let (mut x0, mut y0, mut x1, mut y1) = (scalar_to_fdot6(p[0].x), scalar_to_fdot6(p[0].y), scalar_to_fdot6(p[1].x), scalar_to_fdot6(p[1].y));
        let mut rect_clip = None;
        if let Some(c) = clip {
            // Clipped again in 26.6, as the rounding can wiggle; the points' rectangle reaches a pixel right and down.
            let clip_r = IRect { l: left_shift(c.l, 6), t: left_shift(c.t, 6), r: left_shift(c.r, 6), b: left_shift(c.b, 6) };
            let pts_r = IRect { l: x0.min(x1), t: y0.min(y1), r: x0.max(x1) + 64, b: y0.max(y1) + 64 };
            if clip_r.intersect(&pts_r).is_none() {
                continue;
            }
            if !clip_r.contains(&pts_r) {
                rect_clip = Some(c);
            }
        }
        let mut b = Blit { t: &mut *t, clip: rect_clip };
        let (dx, dy) = (x1 - x0, y1 - y0);
        if dx.abs() > dy.abs() {
            if x0 > x1 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
            }
            let (ix0, ix1) = (fdot6_round(x0), fdot6_round(x1));
            if ix0 == ix1 {
                continue;
            }
            let slope = fixed_div(dy, dx);
            let mut fy = fdot6_to_fixed(y0).wrapping_add(slope.wrapping_mul((32 - x0) & 63) >> 6);
            for x in ix0..ix1 {
                b.blit_h(x, fy >> 16, 1);
                fy = fy.wrapping_add(slope);
            }
        } else {
            if y0 > y1 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
            }
            let (iy0, iy1) = (fdot6_round(y0), fdot6_round(y1));
            if iy0 == iy1 {
                continue;
            }
            let slope = fixed_div(dx, dy);
            let mut fx = fdot6_to_fixed(x0).wrapping_add(slope.wrapping_mul((32 - y0) & 63) >> 6);
            for y in iy0..iy1 {
                b.blit_h(fx >> 16, y, 1);
                fx = fx.wrapping_add(slope);
            }
        }
    }
}

const MAX_CUBIC_SUBDIVIDE_LEVEL: u32 = 9;
const MAX_QUAD_SUBDIVIDE_LEVEL: u32 = 5;

/// The line drawer a hairline goes through: antialiased or not.
#[derive(Clone, Copy)]
struct LineProc(bool);

impl LineProc {
    fn draw(self, pts: &[Point], clip: Option<IRect>, t: &mut Target) {
        if self.0 { anti_hair_line_rgn(pts, clip, t) } else { hair_line_rgn(pts, clip, t) }
    }
}

/// `SkScalarCeilToInt`, saturating.
fn ceil_to_int(x: f32) -> i32 {
    x.ceil() as i32
}

/// `compute_int_quad_dist`: how far the control point is from the chord's middle, in whole pixels.
fn compute_int_quad_dist(pts: &[Point; 3]) -> u32 {
    let dx = ((pts[0].x + pts[2].x) * 0.5 - pts[1].x).abs();
    let dy = ((pts[0].y + pts[2].y) * 0.5 - pts[1].y).abs();
    let (idx, idy) = (ceil_to_int(dx) as u32, ceil_to_int(dy) as u32);
    if idx > idy { idx.wrapping_add(idy >> 1) } else { idy.wrapping_add(idx >> 1) }
}

/// `compute_quad_level`: how many times to halve a quad so its lines lie within a pixel of it.
fn compute_quad_level(pts: &[Point; 3]) -> u32 {
    let d = compute_int_quad_dist(pts);
    ((33 - clz(d) as i32) >> 1).min(MAX_QUAD_SUBDIVIDE_LEVEL as i32) as u32
}

/// `hair_quad`: the quad as `2^level` lines through points evaluated at even steps of t.
fn hair_quad(pts: &[Point; 3], clip: Option<IRect>, level: u32, proc_: LineProc, t: &mut Target) {
    // `SkQuadCoeff`.
    let (c, p1, p2) = (pts[0], pts[1], pts[2]);
    let b = pt((p1.x - c.x) * 2.0, (p1.y - c.y) * 2.0);
    let a = pt(p2.x - p1.x * 2.0 + c.x, p2.y - p1.y * 2.0 + c.y);
    let lines = 1usize << level;
    let dt = 1.0 / lines as f32;
    let mut tmp = Vec::with_capacity(lines + 1);
    tmp.push(pts[0]);
    let mut tt = 0.0f32;
    for _ in 1..lines {
        tt += dt;
        tmp.push(pt((a.x * tt + b.x) * tt + c.x, (a.y * tt + b.y) * tt + c.y));
    }
    tmp.push(pts[2]);
    proc_.draw(&tmp, clip, t);
}

/// `hairquad`: a quad, culled against the clip first when there is one to cull against.
fn hairquad(pts: &[Point; 3], mut clip: Option<IRect>, cull: Option<&Cull>, level: u32, proc_: LineProc, t: &mut Target) {
    if let Some(cull) = cull {
        let bounds = FRect::bounds(pts);
        if !geometric_overlap(&cull.outset, &bounds) {
            return;
        }
        if cull.inset.is_some_and(|inset| geometric_contains(&inset, &bounds)) {
            clip = None;
        }
    }
    hair_quad(pts, clip, level, proc_, t);
}

/// `compute_cubic_segs`: how many lines a cubic becomes, from how far its control points lie from the chord's thirds.
fn compute_cubic_segs(pts: &[Point; 4]) -> usize {
    let (p0, p1, p2, p3) = (pts[0], pts[1], pts[2], pts[3]);
    let (one_third, two_third) = (1.0f32 / 3.0, 2.0f32 / 3.0);
    let p13 = pt(one_third * p3.x + two_third * p0.x, one_third * p3.y + two_third * p0.y);
    let p23 = pt(one_third * p0.x + two_third * p3.x, one_third * p0.y + two_third * p3.y);
    // `skvx::max` lane by lane, then `std::max` of the lanes.
    let vmax = |a: f32, b: f32| if a < b { b } else { a };
    let dx = vmax((p1.x - p13.x).abs(), (p2.x - p23.x).abs());
    let dy = vmax((p1.y - p13.y).abs(), (p2.y - p23.y).abs());
    let diff = if dx < dy { dy } else { dx };
    let mut tol = 1.0f32 / 8.0;
    for i in 0..MAX_CUBIC_SUBDIVIDE_LEVEL {
        if diff < tol {
            return 1 << i;
        }
        tol *= 4.0;
    }
    1 << MAX_CUBIC_SUBDIVIDE_LEVEL
}

/// `lt_90`: whether the angle at `pivot` is at most a right angle.
fn lt_90(p0: Point, pivot: Point, p2: Point) -> bool {
    let (a, b) = (pt(p0.x - pivot.x, p0.y - pivot.y), pt(p2.x - pivot.x, p2.y - pivot.y));
    a.x * b.x + a.y * b.y >= 0.0
}

/// `quick_cubic_niceness_check`: the control points lie within the ends' limits.
fn quick_cubic_niceness_check(pts: &[Point; 4]) -> bool {
    lt_90(pts[1], pts[0], pts[3]) && lt_90(pts[2], pts[0], pts[3]) && lt_90(pts[1], pts[3], pts[0]) && lt_90(pts[2], pts[3], pts[0])
}

/// `hair_cubic`: the cubic as lines through points evaluated at even steps of t, nothing if any is not finite.
fn hair_cubic(pts: &[Point; 4], clip: Option<IRect>, proc_: LineProc, t: &mut Target) {
    let lines = compute_cubic_segs(pts);
    if lines == 1 {
        proc_.draw(&[pts[0], pts[3]], clip, t);
        return;
    }
    // `SkCubicCoeff`.
    let (p0, p1, p2, p3) = (pts[0], pts[1], pts[2], pts[3]);
    let a = pt(p3.x + 3.0 * (p1.x - p2.x) - p0.x, p3.y + 3.0 * (p1.y - p2.y) - p0.y);
    let b = pt(3.0 * (p2.x - p1.x * 2.0 + p0.x), 3.0 * (p2.y - p1.y * 2.0 + p0.y));
    let c = pt(3.0 * (p1.x - p0.x), 3.0 * (p1.y - p0.y));
    let d = p0;
    let dt = 1.0 / lines as f32;
    let mut tmp = Vec::with_capacity(lines + 1);
    tmp.push(pts[0]);
    let mut tt = 0.0f32;
    let mut finite = true;
    for _ in 1..lines {
        tt += dt;
        let p = pt(((a.x * tt + b.x) * tt + c.x) * tt + d.x, ((a.y * tt + b.y) * tt + c.y) * tt + d.y);
        finite &= p.x.is_finite() && p.y.is_finite();
        tmp.push(p);
    }
    if finite {
        tmp.push(pts[3]);
        proc_.draw(&tmp, clip, t);
    }
}

/// `solve_cubic_poly`: the distinct roots of the cubic in 0..1, sorted, pinned to that range.
fn solve_cubic_poly(coeff: [f32; 4], t: &mut [f32; 3]) -> usize {
    if coeff[0].abs() <= 1.0 / 4096.0 {
        let mut roots = [0.0; 2];
        let n = super::geometry::find_unit_quad_roots(coeff[1], coeff[2], coeff[3], &mut roots);
        t[..n].copy_from_slice(&roots[..n]);
        return n;
    }
    let inva = 1.0 / coeff[0];
    let (a, b, c) = (coeff[1] * inva, coeff[2] * inva, coeff[3] * inva);
    let q = (a * a - b * 3.0) / 9.0;
    let r = (2.0 * a * a * a - 9.0 * a * b + 27.0 * c) / 54.0;
    let q3 = q * q * q;
    let r2_minus_q3 = r * r - q3;
    let adiv3 = a / 3.0;
    // `SkTPin`: `std::max(lo, std::min(x, hi))`.
    let tpin = |v: f32, lo: f32, hi: f32| {
        let v = if hi < v { hi } else { v };
        if lo < v { v } else { lo }
    };
    let pin = |v: f32| tpin(v, 0.0, 1.0);
    if r2_minus_q3 < 0.0 {
        let theta = tpin(r / q3.sqrt(), -1.0, 1.0).acos();
        let neg2_root_q = -2.0 * q.sqrt();
        t[0] = pin(neg2_root_q * (theta / 3.0).cos() - adiv3);
        t[1] = pin(neg2_root_q * ((theta + 2.0 * std::f32::consts::PI) / 3.0).cos() - adiv3);
        t[2] = pin(neg2_root_q * ((theta - 2.0 * std::f32::consts::PI) / 3.0).cos() - adiv3);
        // `bubble_sort`, then `collaps_duplicates`.
        for i in (1..3).rev() {
            for j in (1..=i).rev() {
                if t[j] < t[j - 1] {
                    t.swap(j, j - 1);
                }
            }
        }
        let mut count = 3;
        let mut k = 0;
        for n in (2..=3).rev() {
            if t[k] == t[k + 1] {
                for i in 1..n {
                    t[k + i - 1] = t[k + i];
                }
                count -= 1;
            } else {
                k += 1;
            }
        }
        count
    } else {
        let mut big_a = r.abs() + r2_minus_q3.sqrt();
        big_a = big_a.powf(0.333_333_3);
        if r > 0.0 {
            big_a = -big_a;
        }
        if big_a != 0.0 {
            big_a += q / big_a;
        }
        t[0] = pin(big_a - adiv3);
        1
    }
}

/// `formulate_F1DotF2`.
fn f1_dot_f2(s: [f32; 4]) -> [f32; 4] {
    let a = s[1] - s[0];
    let b = s[2] - 2.0 * s[1] + s[0];
    let c = s[3] + 3.0 * (s[1] - s[2]) - s[0];
    [c * c, 3.0 * b * c, 2.0 * b * b + c * a, a * b]
}

/// `SkChopCubicAtMaxCurvature`: the cubic cut where its curvature peaks within 0..1, as consecutive cubics.
fn chop_cubic_at_max_curvature(src: &[Point; 4]) -> Vec<Point> {
    let cx = f1_dot_f2([src[0].x, src[1].x, src[2].x, src[3].x]);
    let cy = f1_dot_f2([src[0].y, src[1].y, src[2].y, src[3].y]);
    let coeff = [cx[0] + cy[0], cx[1] + cy[1], cx[2] + cy[2], cx[3] + cy[3]];
    let mut roots = [0.0; 3];
    let n = solve_cubic_poly(coeff, &mut roots);
    let ts: Vec<f32> = roots[..n].iter().copied().filter(|&r| 0.0 < r && r < 1.0).collect();
    chop_cubic_at_many(src, &ts)
}

/// `haircubic`: a cubic, culled against the clip first when there is one to cull against, cut where its curvature
/// peaks unless its control points lie within its ends.
fn haircubic(pts: &[Point; 4], mut clip: Option<IRect>, cull: Option<&Cull>, proc_: LineProc, t: &mut Target) {
    if let Some(cull) = cull {
        let bounds = FRect::bounds(pts);
        if !geometric_overlap(&cull.outset, &bounds) {
            return;
        }
        if cull.inset.is_some_and(|inset| geometric_contains(&inset, &bounds)) {
            clip = None;
        }
    }
    if quick_cubic_niceness_check(pts) {
        hair_cubic(pts, clip, proc_, t);
    } else {
        let tmp = chop_cubic_at_max_curvature(pts);
        for i in 0..(tmp.len() - 1) / 3 {
            let piece = [tmp[i * 3], tmp[i * 3 + 1], tmp[i * 3 + 2], tmp[i * 3 + 3]];
            hair_cubic(&piece, clip, proc_, t);
        }
    }
}

/// `SkPoint::normalize` (`set_point_length` in doubles): `None` for a vector that can't be normalized.
fn normalize(x: f32, y: f32) -> Option<Point> {
    let (xx, yy) = (x as f64, y as f64);
    let scale = 1.0 / (xx * xx + yy * yy).sqrt();
    let (nx, ny) = ((x as f64 * scale) as f32, (y as f64 * scale) as f32);
    (nx.is_finite() && ny.is_finite() && !(nx == 0.0 && ny == 0.0)).then(|| pt(nx, ny))
}

/// A verb's kind for `extend_pts` (`SkPath::Verb`, with `kDone_Verb` past the end).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Move,
    Line,
    Quad,
    Conic,
    Cubic,
    Close,
    Done,
}

fn kind(v: &Verb) -> Kind {
    match v {
        Verb::Move(_) => Kind::Move,
        Verb::Line(_) => Kind::Line,
        Verb::Quad(..) => Kind::Quad,
        Verb::Conic(..) => Kind::Conic,
        Verb::Cubic(..) => Kind::Cubic,
        Verb::Close => Kind::Close,
    }
}

/// `extend_pts`: a contour's first and last points moved out along their tangents by the cap's reach, half a pixel
/// for a square cap and π/8 for a round one (a round cap's area), with control points on them moved along.
fn extend_pts(cap: LineCap, prev: Kind, next: Kind, pts: &mut [Point]) {
    let outset = if cap == LineCap::Square { 0.5f32 } else { std::f32::consts::PI / 8.0 };
    let n = pts.len();
    if prev == Kind::Move {
        let mut controls = n - 1;
        let mut ctrl = 0;
        let mut tangent;
        loop {
            ctrl += 1;
            tangent = pt(pts[0].x - pts[ctrl].x, pts[0].y - pts[ctrl].y);
            let zero = tangent.x == 0.0 && tangent.y == 0.0;
            if !(zero && {
                controls -= 1;
                controls > 0
            }) {
                break;
            }
        }
        let tangent = if tangent.x == 0.0 && tangent.y == 0.0 {
            controls = n - 1;
            pt(1.0, 0.0)
        } else {
            normalize(tangent.x, tangent.y).unwrap_or(pt(0.0, 0.0))
        };
        let mut i = 0;
        loop {
            pts[i].x += tangent.x * outset;
            pts[i].y += tangent.y * outset;
            i += 1;
            controls += 1;
            if controls >= n {
                break;
            }
        }
    }
    if matches!(next, Kind::Move | Kind::Done | Kind::Close) {
        let mut controls = n - 1;
        let mut ctrl = n - 1;
        let mut tangent;
        loop {
            ctrl -= 1;
            tangent = pt(pts[n - 1].x - pts[ctrl].x, pts[n - 1].y - pts[ctrl].y);
            let zero = tangent.x == 0.0 && tangent.y == 0.0;
            if !(zero && {
                controls -= 1;
                controls > 0
            }) {
                break;
            }
        }
        let tangent = if tangent.x == 0.0 && tangent.y == 0.0 {
            controls = n - 1;
            pt(-1.0, 0.0)
        } else {
            normalize(tangent.x, tangent.y).unwrap_or(pt(0.0, 0.0))
        };
        let mut i = n - 1;
        loop {
            pts[i].x += tangent.x * outset;
            pts[i].y += tangent.y * outset;
            controls += 1;
            if controls >= n {
                break;
            }
            i -= 1;
        }
    }
}

/// The per-segment culling rectangles `hair_path` keeps when the path isn't within the clip: segments outside
/// `outset` are skipped, and those within `inset` (a rectangle clip only) are drawn unclipped.
struct Cull {
    inset: Option<FRect>,
    outset: FRect,
}

/// `hair_path`: the path's hairline into `t`. Returns whether the blitter was wrapped in an `SkAAClipBlitter`, which
/// happens when the clip is antialiased and doesn't hold the path's reach.
pub(crate) fn hair_path(path: &SkPath, cap: LineCap, anti_alias: bool, rclip: &HairClip, t: &mut Target) -> bool {
    if path.verbs.is_empty() {
        return false;
    }
    let proc_ = LineProc(anti_alias);
    // `getBounds().roundOut().makeOutset(capOut)`: a pixel more each way for a butt cap, two for the others.
    let points: Vec<Point> = path
        .verbs
        .iter()
        .flat_map(|v| match *v {
            Verb::Move(p) | Verb::Line(p) => vec![p],
            Verb::Quad(c, p) | Verb::Conic(c, p, _) => vec![c, p],
            Verb::Cubic(c1, c2, p) => vec![c1, c2, p],
            Verb::Close => vec![],
        })
        .collect();
    let Some(first) = points.first() else { return false };
    let mut fb = FRect { l: first.x, t: first.y, r: first.x, b: first.y };
    for p in &points {
        fb = FRect { l: fb.l.min(p.x), t: fb.t.min(p.y), r: fb.r.max(p.x), b: fb.b.max(p.y) };
    }
    let cap_out = if cap == LineCap::Butt { 1 } else { 2 };
    let ibounds = IRect {
        l: (fb.l.floor() as i32).saturating_sub(cap_out),
        t: (fb.t.floor() as i32).saturating_sub(cap_out),
        r: (fb.r.ceil() as i32).saturating_add(cap_out),
        b: (fb.b.ceil() as i32).saturating_add(cap_out),
    };
    let (bounds, is_bw) = match rclip {
        HairClip::Rect(r) => (*r, true),
        HairClip::Aa { bounds, .. } => (*bounds, false),
    };
    if bounds.intersect(&ibounds).is_none() {
        return false;
    }
    let contains = match rclip {
        HairClip::Rect(r) => !ibounds.is_empty() && r.l <= ibounds.l && r.t <= ibounds.t && r.r >= ibounds.r && r.b >= ibounds.b,
        HairClip::Aa { quick_contains, .. } => quick_contains(ibounds),
    };
    let (clip, cull, wrapped) = if contains {
        (None, None, false)
    } else {
        let mut inset = FRect::of(bounds);
        let outset = inset.outset(1.0);
        inset = inset.outset(-1.0);
        if inset.l > inset.r || inset.t > inset.b {
            inset = FRect { l: 0.0, t: 0.0, r: 0.0, b: 0.0 };
        }
        (Some(bounds), Some(Cull { inset: is_bw.then_some(inset), outset }), !is_bw)
    };
    let cull = cull.as_ref();

    let butt = cap == LineCap::Butt;
    let (mut first_pt, mut last_pt) = (pt(0.0, 0.0), pt(0.0, 0.0));
    let mut prev = Kind::Done;
    // The last point the path stores, where the next segment starts.
    let mut stored = pt(0.0, 0.0);
    for (i, v) in path.verbs.iter().enumerate() {
        let verb = kind(v);
        let next = path.verbs.get(i + 1).map(kind).unwrap_or(Kind::Done);
        let mut pts = [pt(0.0, 0.0); 4];
        match *v {
            Verb::Move(p) => {
                pts[0] = p;
                first_pt = p;
                last_pt = p;
                stored = p;
            }
            Verb::Line(p) => {
                pts[..2].copy_from_slice(&[stored, p]);
                stored = p;
                if !butt {
                    extend_pts(cap, prev, next, &mut pts[..2]);
                }
                proc_.draw(&pts[..2], clip, t);
                last_pt = pts[1];
            }
            Verb::Quad(c, p) => {
                pts[..3].copy_from_slice(&[stored, c, p]);
                stored = p;
                if !butt {
                    extend_pts(cap, prev, next, &mut pts[..3]);
                }
                let q = [pts[0], pts[1], pts[2]];
                hairquad(&q, clip, cull, compute_quad_level(&q), proc_, t);
                last_pt = pts[2];
            }
            Verb::Conic(c, p, w) => {
                pts[..3].copy_from_slice(&[stored, c, p]);
                stored = p;
                if !butt {
                    extend_pts(cap, prev, next, &mut pts[..3]);
                }
                for q in conic_to_quads([pts[0], pts[1], pts[2]], w) {
                    hairquad(&q, clip, cull, compute_quad_level(&q), proc_, t);
                }
                last_pt = pts[2];
            }
            Verb::Cubic(c1, c2, p) => {
                pts = [stored, c1, c2, p];
                stored = p;
                if !butt {
                    extend_pts(cap, prev, next, &mut pts);
                }
                haircubic(&pts, clip, cull, proc_, t);
                last_pt = pts[3];
            }
            Verb::Close => {
                pts[0] = last_pt;
                pts[1] = first_pt;
                if !butt && prev == Kind::Move {
                    // A move and a close draw a dot with the cap, as SVG expects.
                    extend_pts(cap, prev, next, &mut pts[..2]);
                }
                proc_.draw(&pts[..2], clip, t);
            }
        }
        if !butt {
            if prev == Kind::Move && (Kind::Line..=Kind::Cubic).contains(&verb) {
                // The curve moved the contour's start, so a close goes to where it went.
                first_pt = pts[0];
            }
            prev = verb;
        }
    }
    wrapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::target::{Op, Write};

    fn writes(path: &SkPath, cap: LineCap, aa: bool, clip: IRect) -> Vec<Write> {
        let mut t = Target::log_only(40, 40);
        hair_path(path, cap, aa, &HairClip::Rect(clip), &mut t);
        t.log.take().unwrap()
    }

    const DEVICE: IRect = IRect { l: 0, t: 0, r: 40, b: 40 };

    #[test]
    fn a_horizontal_hairline_on_a_pixel_centre_covers_one_row() {
        let mut p = SkPath::new();
        p.move_to(5.0, 10.5);
        p.line_to(15.0, 10.5);
        let w = writes(&p, LineCap::Butt, true, DEVICE);
        assert!(w.iter().all(|w| w.y == 10 && w.alpha == 255 && w.op == Op::Run));
        assert_eq!(w.len(), 10);
    }

    #[test]
    fn a_diagonal_hairline_blits_pairs_and_turns_them_into_runs_at_the_clip() {
        let mut p = SkPath::new();
        p.move_to(5.25, 3.0);
        p.line_to(9.0, 30.0);
        let w = writes(&p, LineCap::Butt, true, DEVICE);
        assert!(w.iter().all(|w| w.op == Op::Pair));
        let clip = IRect { l: 0, t: 0, r: 7, b: 40 };
        let w = writes(&p, LineCap::Butt, true, clip);
        assert!(w.iter().all(|w| w.op == Op::Run && w.x < 7));
    }

    #[test]
    fn caps_extend_a_hairline() {
        let mut p = SkPath::new();
        p.move_to(5.0, 10.5);
        p.line_to(15.0, 10.5);
        let w = writes(&p, LineCap::Square, false, DEVICE);
        let xs: Vec<i32> = w.iter().map(|w| w.x).collect();
        assert_eq!(xs, (5..16).collect::<Vec<_>>(), "square caps reach half a pixel each way, rounded");
    }

    #[test]
    fn intersect_line_keeps_a_line_on_the_clip_edge() {
        let clip = FRect { l: 0.0, t: 0.0, r: 10.0, b: 10.0 };
        assert!(intersect_line([pt(0.0, -5.0), pt(0.0, 5.0)], &clip).is_some());
        assert!(intersect_line([pt(-1.0, -5.0), pt(-1.0, 5.0)], &clip).is_none());
        let cut = intersect_line([pt(-10.0, 5.0), pt(20.0, 5.0)], &clip).unwrap();
        assert_eq!(cut, [pt(0.0, 5.0), pt(10.0, 5.0)]);
    }
}
