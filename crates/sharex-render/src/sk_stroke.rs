//! Skia's stroker (m119): `SkStroke::strokePath` and `SkPathStroker` from `SkStroke.cpp`, with the caps and joins
//! of `SkStrokerPriv.cpp`, building a stroke's outline as an [`SkPath`] with the same verbs and points, in the same
//! order, as SkiaSharp's. Conics are stroked as conics (`SkPathStroker::conicTo`), and round caps and joins are
//! conics (`SkConic::BuildUnitArc`), where tiny-skia's port of the same stroker sees only quads.
//!
//! The structure follows tiny-skia's port (`tiny-skia-path` 0.11.4, `stroker.rs`, BSD-3-Clause, itself a port of
//! Skia's), but the arithmetic is the m119 C++'s: f32 in Skia's order without fused multiply-adds, doubles where
//! Skia uses them (`SkPoint::setLength`, `SkFindUnitQuadRoots`). The geometry it needs from `SkGeometry.cpp`
//! (`SkEvalQuadAt`, `SkConic::evalAt`, `SkEvalCubicAt`, `SkFindCubicInflections`, `SkFindCubicMaxCurvature`,
//! `SkFindCubicCusp`, ...) is ported here as well, in the same order of operations.
//!
//! Not ported: stroke-and-fill (`fDoFill`, which SkiaSharp's stroke style never sets) and path effects (dashes).

use tiny_skia::{LineCap, LineJoin, Point, Stroke};

use crate::scan::geometry::{chop_cubic_at, find_cubic_max_curvature, pt, unit_quad_roots};
use crate::sk_path::{build_unit_arc, Affine, SkPath, Verb, NEARLY_ZERO, ROOT2_OVER2};

fn add(a: Point, b: Point) -> Point {
    pt(a.x + b.x, a.y + b.y)
}

fn sub(a: Point, b: Point) -> Point {
    pt(a.x - b.x, a.y - b.y)
}

fn neg(a: Point) -> Point {
    pt(-a.x, -a.y)
}

fn scale(a: Point, s: f32) -> Point {
    pt(a.x * s, a.y * s)
}

/// `SkPoint::dot`.
fn dot(a: Point, b: Point) -> f32 {
    a.x * b.x + a.y * b.y
}

/// `SkPoint::cross`.
fn cross(a: Point, b: Point) -> f32 {
    a.x * b.y - a.y * b.x
}

/// `SkPointPriv::DistanceToSqd`.
fn distance_sqd(a: Point, b: Point) -> f32 {
    let (dx, dy) = (a.x - b.x, a.y - b.y);
    dx * dx + dy * dy
}

/// `std::min` and `std::max` as C++ defines them: the first argument unless the second is strictly smaller
/// (larger).
fn min(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}

fn max(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}

/// `SkPointPriv::CanNormalize`.
fn can_normalize(dx: f32, dy: f32) -> bool {
    dx.is_finite() && dy.is_finite() && (dx != 0.0 || dy != 0.0)
}

/// `!SkPointPriv::CanNormalize(v)`.
fn degenerate_vector(v: Point) -> bool {
    !can_normalize(v.x, v.y)
}

/// `set_point_length` (`SkPoint::setLength`, `setNormalize`): the vector scaled to `length` in doubles, or `None`
/// (Skia sets it to zero) when the result isn't finite or is zero.
fn set_length(x: f32, y: f32, length: f32) -> Option<Point> {
    let (xx, yy) = (x as f64, y as f64);
    let dmag = (xx * xx + yy * yy).sqrt();
    let dscale = length as f64 / dmag;
    let (x, y) = ((x as f64 * dscale) as f32, (y as f64 * dscale) as f32);
    if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
        return None;
    }
    Some(pt(x, y))
}

/// `set_normal_unitnormal(before, after, scale, radius)`: the unit normal (the direction rotated counter-clockwise)
/// and the normal of `radius`.
fn set_normal_unit_normal(before: Point, after: Point, scale_: f32, radius: f32) -> Option<(Point, Point)> {
    let u = set_length((after.x - before.x) * scale_, (after.y - before.y) * scale_, 1.0)?;
    let unit = pt(u.y, -u.x);
    Some((scale(unit, radius), unit))
}

/// `set_normal_unitnormal(vec, radius)`.
fn set_normal_unit_normal2(vec: Point, radius: f32) -> Option<(Point, Point)> {
    let u = set_length(vec.x, vec.y, 1.0)?;
    let unit = pt(u.y, -u.x);
    Some((scale(unit, radius), unit))
}

// --- SkGeometry ---------------------------------------------------------------------------------------------

/// `SkEvalQuadAt(src, t)` (`SkQuadCoeff::eval`).
fn eval_quad_at(src: &[Point; 3], t: f32) -> Point {
    let c = src[0];
    let b = add(sub(src[1], c), sub(src[1], c));
    let a = add(sub(src[2], add(src[1], src[1])), c);
    pt((a.x * t + b.x) * t + c.x, (a.y * t + b.y) * t + c.y)
}

/// `SkEvalQuadTangentAt`.
fn eval_quad_tangent_at(src: &[Point; 3], t: f32) -> Point {
    if (t == 0.0 && src[0] == src[1]) || (t == 1.0 && src[1] == src[2]) {
        return sub(src[2], src[0]);
    }
    let b = sub(src[1], src[0]);
    let a = sub(sub(src[2], src[1]), b);
    let tt = pt(a.x * t + b.x, a.y * t + b.y);
    add(tt, tt)
}

/// `SkFindQuadMaxCurvature`.
fn find_quad_max_curvature(src: &[Point; 3]) -> f32 {
    let ax = src[1].x - src[0].x;
    let ay = src[1].y - src[0].y;
    let bx = src[0].x - src[1].x - src[1].x + src[2].x;
    let by = src[0].y - src[1].y - src[1].y + src[2].y;
    let mut numer = -(ax * bx + ay * by);
    let mut denom = bx * bx + by * by;
    if denom < 0.0 {
        numer = -numer;
        denom = -denom;
    }
    if numer <= 0.0 {
        return 0.0;
    }
    if numer >= denom {
        return 1.0;
    }
    numer / denom
}

/// A conic: its three points and weight (`SkConic`).
#[derive(Clone, Copy)]
struct Conic {
    pts: [Point; 3],
    w: f32,
}

impl Conic {
    /// `SkConic::evalAt(t)` (`SkConicCoeff::eval`).
    fn eval_at(&self, t: f32) -> Point {
        let [p0, p1, p2] = self.pts;
        let ww = self.w;
        let p1w = scale(p1, ww);
        let nc = p0;
        let na = add(sub(p2, add(p1w, p1w)), p0);
        let nb = add(sub(p1w, p0), sub(p1w, p0));
        let dc = 1.0f32;
        let db = (ww - dc) + (ww - dc);
        let da = 0.0 - db;
        let numer = pt((na.x * t + nb.x) * t + nc.x, (na.y * t + nb.y) * t + nc.y);
        let denom = (da * t + db) * t + dc;
        pt(numer.x / denom, numer.y / denom)
    }

    /// `SkConic::evalTangentAt`.
    fn eval_tangent_at(&self, t: f32) -> Point {
        let [p0, p1, p2] = self.pts;
        if (t == 0.0 && p0 == p1) || (t == 1.0 && p1 == p2) {
            return sub(p2, p0);
        }
        let ww = self.w;
        let p20 = sub(p2, p0);
        let p10 = sub(p1, p0);
        let c = pt(ww * p10.x, ww * p10.y);
        let a = pt(ww * p20.x - p20.x, ww * p20.y - p20.y);
        let b = sub(sub(p20, c), c);
        pt((a.x * t + b.x) * t + c.x, (a.y * t + b.y) * t + c.y)
    }
}

/// `SkEvalCubicAt(src, t, &loc, nullptr, nullptr)` (`SkCubicCoeff::eval`).
fn eval_cubic_at(src: &[Point; 4], t: f32) -> Point {
    let [p0, p1, p2, p3] = *src;
    let f = |p0: f32, p1: f32, p2: f32, p3: f32| {
        let a = p3 + 3.0 * (p1 - p2) - p0;
        let b = 3.0 * (p2 - (p1 + p1) + p0);
        let c = 3.0 * (p1 - p0);
        ((a * t + b) * t + c) * t + p0
    };
    pt(f(p0.x, p1.x, p2.x, p3.x), f(p0.y, p1.y, p2.y, p3.y))
}

/// `eval_cubic_derivative`.
fn eval_cubic_derivative(src: &[Point; 4], t: f32) -> Point {
    let [p0, p1, p2, p3] = *src;
    let f = |p0: f32, p1: f32, p2: f32, p3: f32| {
        let a = p3 + 3.0 * (p1 - p2) - p0;
        let h = p2 - (p1 + p1) + p0;
        let b = h + h;
        let c = p1 - p0;
        (a * t + b) * t + c
    };
    pt(f(p0.x, p1.x, p2.x, p3.x), f(p0.y, p1.y, p2.y, p3.y))
}

/// `SkEvalCubicAt(src, t, &loc, &tangent, nullptr)`.
fn eval_cubic_at_with_tangent(src: &[Point; 4], t: f32) -> (Point, Point) {
    let loc = eval_cubic_at(src, t);
    let tangent = if (t == 0.0 && src[0] == src[1]) || (t == 1.0 && src[2] == src[3]) {
        let mut v = if t == 0.0 { sub(src[2], src[0]) } else { sub(src[3], src[1]) };
        if v.x == 0.0 && v.y == 0.0 {
            v = sub(src[3], src[0]);
        }
        v
    } else {
        eval_cubic_derivative(src, t)
    };
    (loc, tangent)
}

/// `SkFindCubicInflections`.
fn find_cubic_inflections(src: &[Point; 4]) -> Vec<f32> {
    let ax = src[1].x - src[0].x;
    let ay = src[1].y - src[0].y;
    let bx = src[2].x - 2.0 * src[1].x + src[0].x;
    let by = src[2].y - 2.0 * src[1].y + src[0].y;
    let cx = src[3].x + 3.0 * (src[1].x - src[2].x) - src[0].x;
    let cy = src[3].y + 3.0 * (src[1].y - src[2].y) - src[0].y;
    unit_quad_roots(bx * cy - by * cx, ax * cy - ay * cx, ax * by - ay * bx)
}

/// `SkFindCubicCusp`: the `t` of the cubic's cusp, or -1.
fn find_cubic_cusp(src: &[Point; 4]) -> f32 {
    if src[0] == src[1] || src[2] == src[3] {
        return -1.0;
    }
    // `on_same_side`.
    let same_side = |test: usize, line: usize| {
        let origin = src[line];
        let l = sub(src[line + 1], origin);
        let c0 = cross(l, sub(src[test], origin));
        let c1 = cross(l, sub(src[test + 1], origin));
        c0 * c1 >= 0.0
    };
    if same_side(0, 2) || same_side(2, 0) {
        return -1.0;
    }
    for t in find_cubic_max_curvature(src) {
        if 0.0 >= t || t >= 1.0 {
            continue;
        }
        let d = eval_cubic_derivative(src, t);
        let mag = dot(d, d);
        let precision =
            (distance_sqd(src[1], src[0]) + distance_sqd(src[2], src[1]) + distance_sqd(src[3], src[2])) * 1e-8;
        if mag < precision {
            return t;
        }
    }
    -1.0
}

// --- SkStrokerPriv ------------------------------------------------------------------------------------------

/// `ButtCapper`, `RoundCapper` and `SquareCapper`: the cap from the outer side's end around `pivot` to `stop`.
/// `other_path` is whether the caller passes its other path (the segment is a line), for the square cap.
fn cap(cap: LineCap, path: &mut SkPath, pivot: Point, normal: Point, stop: Point, other_path: bool) {
    match cap {
        LineCap::Butt => path.line_to(stop.x, stop.y),
        LineCap::Round => {
            // `SkPointPriv::RotateCW`.
            let parallel = pt(-normal.y, normal.x);
            let projected = add(pivot, parallel);
            let c = add(projected, normal);
            path.conic_to(c.x, c.y, projected.x, projected.y, ROOT2_OVER2);
            let c = sub(projected, normal);
            path.conic_to(c.x, c.y, stop.x, stop.y, ROOT2_OVER2);
        }
        LineCap::Square => {
            let parallel = pt(-normal.y, normal.x);
            if other_path {
                path.set_last_pt(pivot.x + normal.x + parallel.x, pivot.y + normal.y + parallel.y);
                path.line_to(pivot.x - normal.x + parallel.x, pivot.y - normal.y + parallel.y);
            } else {
                path.line_to(pivot.x + normal.x + parallel.x, pivot.y + normal.y + parallel.y);
                path.line_to(pivot.x - normal.x + parallel.x, pivot.y - normal.y + parallel.y);
                path.line_to(stop.x, stop.y);
            }
        }
    }
}

/// `is_clockwise`.
fn is_clockwise(before: Point, after: Point) -> bool {
    before.x * after.y > before.y * after.x
}

#[derive(Clone, Copy, PartialEq)]
enum AngleType {
    Nearly180,
    Sharp,
    Shallow,
    NearlyLine,
}

/// `Dot2AngleType`.
fn dot_to_angle_type(dot: f32) -> AngleType {
    if dot >= 0.0 {
        if (1.0 - dot).abs() <= NEARLY_ZERO { AngleType::NearlyLine } else { AngleType::Shallow }
    } else if (1.0 + dot).abs() <= NEARLY_ZERO {
        AngleType::Nearly180
    } else {
        AngleType::Sharp
    }
}

/// `HandleInnerJoin`: through the pivot, which hides the inner side's crossing when the stroke is wider than the
/// segments.
fn handle_inner_join(inner: &mut SkPath, pivot: Point, after: Point) {
    inner.line_to(pivot.x, pivot.y);
    inner.line_to(pivot.x - after.x, pivot.y - after.y);
}

/// The joins Skia has (`SkPaint::Join`): `MiterClip` isn't one of them.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Join {
    Miter,
    Round,
    Bevel,
}

/// `BluntJoiner`, `RoundJoiner` and `MiterJoiner`.
#[allow(clippy::too_many_arguments)]
fn join<'a>(
    join: Join,
    mut outer: &'a mut SkPath,
    mut inner: &'a mut SkPath,
    before_unit_normal: Point,
    pivot: Point,
    after_unit_normal: Point,
    radius: f32,
    inv_miter_limit: f32,
    prev_is_line: bool,
    mut curr_is_line: bool,
) {
    match join {
        Join::Bevel => {
            let mut after = scale(after_unit_normal, radius);
            if !is_clockwise(before_unit_normal, after_unit_normal) {
                std::mem::swap(&mut outer, &mut inner);
                after = neg(after);
            }
            outer.line_to(pivot.x + after.x, pivot.y + after.y);
            handle_inner_join(inner, pivot, after);
        }
        Join::Round => {
            let dot_prod = dot(before_unit_normal, after_unit_normal);
            if dot_to_angle_type(dot_prod) == AngleType::NearlyLine {
                return;
            }
            let (mut before, mut after) = (before_unit_normal, after_unit_normal);
            let mut ccw = false;
            if !is_clockwise(before, after) {
                std::mem::swap(&mut outer, &mut inner);
                before = neg(before);
                after = neg(after);
                ccw = true;
            }
            // `matrix.setScale(radius, radius); matrix.postTranslate(pivot)`.
            let user = Affine { sx: radius, kx: 0.0, tx: pivot.x, ky: 0.0, sy: radius, ty: pivot.y };
            let conics = build_unit_arc(before, after, ccw, &user);
            if !conics.is_empty() {
                for (p, w) in &conics {
                    outer.conic_to(p[1].x, p[1].y, p[2].x, p[2].y, *w);
                }
                handle_inner_join(inner, pivot, scale(after, radius));
            }
        }
        Join::Miter => {
            // The dot of the normals, not the tangents: its sign is the other way round.
            let dot_prod = dot(before_unit_normal, after_unit_normal);
            let angle_type = dot_to_angle_type(dot_prod);
            let (mut before, mut after) = (before_unit_normal, after_unit_normal);
            if angle_type == AngleType::NearlyLine {
                return;
            }
            let mut do_miter = None;
            if angle_type == AngleType::Nearly180 {
                curr_is_line = false;
            } else {
                let ccw = !is_clockwise(before, after);
                if ccw {
                    std::mem::swap(&mut outer, &mut inner);
                    before = neg(before);
                    after = neg(after);
                }
                // `kOneOverSqrt2`, 0.707106781f.
                const ONE_OVER_SQRT2: f32 = std::f32::consts::FRAC_1_SQRT_2;
                if dot_prod == 0.0 && inv_miter_limit <= ONE_OVER_SQRT2 {
                    // An upright right angle, the common case of a rectangle.
                    do_miter = Some(scale(add(before, after), radius));
                } else {
                    let sin_half_angle = ((1.0 + dot_prod) * 0.5).sqrt();
                    if sin_half_angle < inv_miter_limit {
                        curr_is_line = false;
                    } else {
                        let mut mid = if angle_type == AngleType::Sharp {
                            let m = pt(after.y - before.y, before.x - after.x);
                            if ccw { neg(m) } else { m }
                        } else {
                            pt(before.x + after.x, before.y + after.y)
                        };
                        mid = set_length(mid.x, mid.y, radius / sin_half_angle).unwrap_or_default();
                        do_miter = Some(mid);
                    }
                }
            }
            if let Some(mid) = do_miter {
                if prev_is_line {
                    outer.set_last_pt(pivot.x + mid.x, pivot.y + mid.y);
                } else {
                    outer.line_to(pivot.x + mid.x, pivot.y + mid.y);
                }
            }
            // `DO_BLUNT`.
            let after = scale(after, radius);
            if !curr_is_line {
                outer.line_to(pivot.x + after.x, pivot.y + after.y);
            }
            handle_inner_join(inner, pivot, after);
        }
    }
}

// --- SkPath::Iter -------------------------------------------------------------------------------------------

/// A segment as `SkPath::Iter::next` hands it out, with its start point.
#[derive(Clone, Copy, Debug)]
enum Seg {
    Move(Point),
    Line(Point, Point),
    Quad([Point; 3]),
    Conic([Point; 3], f32),
    Cubic([Point; 4]),
    Close,
    Done,
}

/// `SkPath::Iter(path, false)`: a close first lines back to the contour's start when it isn't there already, and a
/// trailing move is skipped.
#[derive(Clone)]
struct SrcIter<'a> {
    verbs: &'a [Verb],
    i: usize,
    last: Point,
    move_pt: Point,
}

impl<'a> SrcIter<'a> {
    fn new(verbs: &'a [Verb]) -> Self {
        Self { verbs, i: 0, last: pt(0.0, 0.0), move_pt: pt(0.0, 0.0) }
    }

    fn next(&mut self) -> Seg {
        let Some(&v) = self.verbs.get(self.i) else { return Seg::Done };
        self.i += 1;
        let start = self.last;
        match v {
            Verb::Move(p) => {
                if self.i == self.verbs.len() {
                    return Seg::Done;
                }
                self.move_pt = p;
                self.last = p;
                Seg::Move(p)
            }
            Verb::Line(p) => {
                self.last = p;
                Seg::Line(start, p)
            }
            Verb::Quad(c, p) => {
                self.last = p;
                Seg::Quad([start, c, p])
            }
            Verb::Conic(c, p, w) => {
                self.last = p;
                Seg::Conic([start, c, p], w)
            }
            Verb::Cubic(c1, c2, p) => {
                self.last = p;
                Seg::Cubic([start, c1, c2, p])
            }
            Verb::Close => {
                // `autoClose`.
                let (l, m) = (self.last, self.move_pt);
                let nan = l.x.is_nan() || l.y.is_nan() || m.x.is_nan() || m.y.is_nan();
                self.last = m;
                if l != m && !nan {
                    self.i -= 1;
                    return Seg::Line(l, m);
                }
                Seg::Close
            }
        }
    }
}

/// `has_valid_tangent`: whether a segment with a direction follows in this contour.
fn has_valid_tangent(iter: &SrcIter) -> bool {
    let mut copy = iter.clone();
    loop {
        match copy.next() {
            Seg::Move(_) | Seg::Close | Seg::Done => return false,
            Seg::Line(a, b) => {
                if a != b {
                    return true;
                }
            }
            Seg::Quad(p) | Seg::Conic(p, _) => {
                if !(p[0] == p[1] && p[0] == p[2]) {
                    return true;
                }
            }
            Seg::Cubic(p) => {
                if !(p[0] == p[1] && p[0] == p[2] && p[0] == p[3]) {
                    return true;
                }
            }
        }
    }
}

// --- SkPathStroker ------------------------------------------------------------------------------------------

/// `kRecursiveLimits`: tangent, cubic, conic and quad.
const RECURSIVE_LIMITS: [i32; 4] = [5 * 3, 24, 11 * 3, 11 * 3];
const CONIC_RECURSIVE_LIMIT: usize = 2;
const QUAD_RECURSIVE_LIMIT: usize = 3;

/// `SkQuadConstruct`: the stroke's quad under construction for a span of the curve.
#[derive(Clone, Copy, Default)]
struct QuadConstruct {
    quad: [Point; 3],
    tangent_start: Point,
    tangent_end: Point,
    start_t: f32,
    mid_t: f32,
    end_t: f32,
    start_set: bool,
    end_set: bool,
    opposite_tangents: bool,
}

impl QuadConstruct {
    fn init(&mut self, start: f32, end: f32) -> bool {
        self.start_t = start;
        self.mid_t = (start + end) * 0.5;
        self.end_t = end;
        self.start_set = false;
        self.end_set = false;
        self.start_t < self.mid_t && self.mid_t < self.end_t
    }

    fn init_with_start(&mut self, parent: &QuadConstruct) -> bool {
        if !self.init(parent.start_t, parent.mid_t) {
            return false;
        }
        self.quad[0] = parent.quad[0];
        self.tangent_start = parent.tangent_start;
        self.start_set = true;
        true
    }

    fn init_with_end(&mut self, parent: &QuadConstruct) -> bool {
        if !self.init(parent.mid_t, parent.end_t) {
            return false;
        }
        self.quad[2] = parent.quad[2];
        self.tangent_end = parent.tangent_end;
        self.end_set = true;
        true
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ResultType {
    Split,
    Degenerate,
    Quad,
}

#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
enum ReductionType {
    Point,
    Line,
    Quad,
    Degenerate,
    Degenerate2,
    Degenerate3,
}

#[derive(Clone, Copy, PartialEq)]
enum RayType {
    CtrlPt,
    ResultType,
}

/// `pt_to_line`: the squared distance from `p` to the segment, or to its start when the foot is outside it.
fn pt_to_line(p: Point, line_start: Point, line_end: Point) -> f32 {
    let dxy = sub(line_end, line_start);
    let ab0 = sub(p, line_start);
    let numer = dot(dxy, ab0);
    let denom = dot(dxy, dxy);
    let t = numer / denom;
    if (0.0..=1.0).contains(&t) {
        let hit = pt(line_start.x * (1.0 - t) + line_end.x * t, line_start.y * (1.0 - t) + line_end.y * t);
        distance_sqd(hit, p)
    } else {
        distance_sqd(p, line_start)
    }
}

/// `cubic_in_line`.
fn cubic_in_line(cubic: &[Point; 4]) -> bool {
    let mut pt_max = -1.0f32;
    let (mut outer1, mut outer2) = (0usize, 0usize);
    for index in 0..3 {
        for inner in index + 1..4 {
            let d = sub(cubic[inner], cubic[index]);
            let test_max = max(d.x.abs(), d.y.abs());
            if pt_max < test_max {
                outer1 = index;
                outer2 = inner;
                pt_max = test_max;
            }
        }
    }
    let mid1 = (1 + (2 >> outer2)) >> outer1;
    let mid2 = outer1 ^ outer2 ^ mid1;
    let line_slop = pt_max * pt_max * 0.00001;
    pt_to_line(cubic[mid1], cubic[outer1], cubic[outer2]) <= line_slop
        && pt_to_line(cubic[mid2], cubic[outer1], cubic[outer2]) <= line_slop
}

/// `quad_in_line` (and `conic_in_line`, on the conic's points).
fn quad_in_line(quad: &[Point; 3]) -> bool {
    let mut pt_max = -1.0f32;
    let (mut outer1, mut outer2) = (0usize, 0usize);
    for index in 0..2 {
        for inner in index + 1..3 {
            let d = sub(quad[inner], quad[index]);
            let test_max = max(d.x.abs(), d.y.abs());
            if pt_max < test_max {
                outer1 = index;
                outer2 = inner;
                pt_max = test_max;
            }
        }
    }
    let mid = outer1 ^ outer2 ^ 3;
    const CURVATURE_SLOP: f32 = 0.000005;
    let line_slop = pt_max * pt_max * CURVATURE_SLOP;
    pt_to_line(quad[mid], quad[outer1], quad[outer2]) <= line_slop
}

/// `SkPathStroker::CheckCubicLinear`: the reduction, the points it reduces to, and the point the start's tangent
/// runs to.
fn check_cubic_linear(cubic: &[Point; 4]) -> (ReductionType, Vec<Point>, Point) {
    let degenerate_ab = degenerate_vector(sub(cubic[1], cubic[0]));
    let degenerate_bc = degenerate_vector(sub(cubic[2], cubic[1]));
    let degenerate_cd = degenerate_vector(sub(cubic[3], cubic[2]));
    if degenerate_ab & degenerate_bc & degenerate_cd {
        return (ReductionType::Point, Vec::new(), cubic[1]);
    }
    if u8::from(degenerate_ab) + u8::from(degenerate_bc) + u8::from(degenerate_cd) == 2 {
        return (ReductionType::Line, Vec::new(), cubic[1]);
    }
    if !cubic_in_line(cubic) {
        let tangent = if degenerate_ab { cubic[2] } else { cubic[1] };
        return (ReductionType::Quad, Vec::new(), tangent);
    }
    let mut reduction = Vec::with_capacity(3);
    for t in find_cubic_max_curvature(cubic) {
        if 0.0 >= t || t >= 1.0 {
            continue;
        }
        let p = eval_cubic_at(cubic, t);
        if p != cubic[0] && p != cubic[3] {
            reduction.push(p);
        }
    }
    let kind = match reduction.len() {
        0 => ReductionType::Line,
        1 => ReductionType::Degenerate,
        2 => ReductionType::Degenerate2,
        _ => ReductionType::Degenerate3,
    };
    (kind, reduction, cubic[1])
}

/// `SkPathStroker::CheckConicLinear`.
fn check_conic_linear(conic: &Conic) -> (ReductionType, Point) {
    let degenerate_ab = degenerate_vector(sub(conic.pts[1], conic.pts[0]));
    let degenerate_bc = degenerate_vector(sub(conic.pts[2], conic.pts[1]));
    if degenerate_ab & degenerate_bc {
        return (ReductionType::Point, Point::default());
    }
    if degenerate_ab | degenerate_bc {
        return (ReductionType::Line, Point::default());
    }
    if !quad_in_line(&conic.pts) {
        return (ReductionType::Quad, Point::default());
    }
    // Skia uses the quad's curvature for the conic's.
    let t = find_quad_max_curvature(&conic.pts);
    if t == 0.0 {
        return (ReductionType::Line, Point::default());
    }
    (ReductionType::Degenerate, conic.eval_at(t))
}

/// `SkPathStroker::CheckQuadLinear`.
fn check_quad_linear(quad: &[Point; 3]) -> (ReductionType, Point) {
    let degenerate_ab = degenerate_vector(sub(quad[1], quad[0]));
    let degenerate_bc = degenerate_vector(sub(quad[2], quad[1]));
    if degenerate_ab & degenerate_bc {
        return (ReductionType::Point, Point::default());
    }
    if degenerate_ab | degenerate_bc {
        return (ReductionType::Line, Point::default());
    }
    if !quad_in_line(quad) {
        return (ReductionType::Quad, Point::default());
    }
    let t = find_quad_max_curvature(quad);
    if t == 0.0 || t == 1.0 {
        return (ReductionType::Line, Point::default());
    }
    (ReductionType::Degenerate, eval_quad_at(quad, t))
}

/// `intersect_quad_ray`: the `t`s where the line through `line` crosses the quad.
fn intersect_quad_ray(line: &[Point; 2], quad: &[Point; 3]) -> Vec<f32> {
    let vec = sub(line[1], line[0]);
    let r: [f32; 3] = std::array::from_fn(|n| (quad[n].y - line[0].y) * vec.x - (quad[n].x - line[0].x) * vec.y);
    let mut a = r[2];
    let mut b = r[1];
    let c = r[0];
    a += c - 2.0 * b;
    b -= c;
    unit_quad_roots(a, 2.0 * b, c)
}

fn points_within_dist(near: Point, far: Point, limit: f32) -> bool {
    distance_sqd(near, far) <= limit * limit
}

/// `sharp_angle`.
fn sharp_angle(quad: &[Point; 3]) -> bool {
    let mut smaller = sub(quad[1], quad[0]);
    let mut larger = sub(quad[1], quad[2]);
    let smaller_len = dot(smaller, smaller);
    let mut larger_len = dot(larger, larger);
    if smaller_len > larger_len {
        std::mem::swap(&mut smaller, &mut larger);
        larger_len = smaller_len;
    }
    let Some(smaller) = set_length(smaller.x, smaller.y, larger_len) else { return false };
    dot(smaller, larger) > 0.0
}

/// `SkPathStroker`.
struct Stroker {
    radius: f32,
    inv_miter_limit: f32,
    res_scale: f32,
    inv_res_scale: f32,
    inv_res_scale_squared: f32,

    first_normal: Point,
    prev_normal: Point,
    first_unit_normal: Point,
    prev_unit_normal: Point,
    first_pt: Point,
    prev_pt: Point,
    first_outer_pt: Point,
    first_outer_pt_index_in_contour: usize,
    segment_count: i32,
    prev_is_line: bool,

    cap: LineCap,
    join: Join,

    inner: SkPath,
    outer: SkPath,
    cusper: SkPath,

    /// `fStrokeType`: 1 for the outer side, -1 for the inner.
    stroke_type: i32,

    recursion_depth: i32,
    found_tangents: bool,
    join_completed: bool,
}

impl Stroker {
    fn new(radius: f32, miter_limit: f32, cap: LineCap, mut join: Join, res_scale: f32) -> Self {
        let mut inv_miter_limit = 0.0;
        if join == Join::Miter {
            if miter_limit <= 1.0 {
                join = Join::Bevel;
            } else {
                inv_miter_limit = 1.0 / miter_limit;
            }
        }
        // The 4 matches the fill scan converter's error term.
        let inv_res_scale = 1.0 / (res_scale * 4.0);
        Self {
            radius,
            inv_miter_limit,
            res_scale,
            inv_res_scale,
            inv_res_scale_squared: inv_res_scale * inv_res_scale,
            first_normal: Point::default(),
            prev_normal: Point::default(),
            first_unit_normal: Point::default(),
            prev_unit_normal: Point::default(),
            first_pt: Point::default(),
            prev_pt: Point::default(),
            first_outer_pt: Point::default(),
            first_outer_pt_index_in_contour: 0,
            segment_count: -1,
            prev_is_line: false,
            cap,
            join,
            inner: SkPath::new(),
            outer: SkPath::new(),
            cusper: SkPath::new(),
            stroke_type: 1,
            recursion_depth: 0,
            found_tangents: false,
            join_completed: false,
        }
    }

    fn has_only_move_to(&self) -> bool {
        self.segment_count == 0
    }

    fn is_current_contour_empty(&self) -> bool {
        self.inner.is_zero_length_since_point(0) && self.outer.is_zero_length_since_point(self.first_outer_pt_index_in_contour)
    }

    fn close(&mut self, is_line: bool) {
        self.finish_contour(true, is_line);
    }

    fn done(mut self, is_line: bool) -> SkPath {
        self.finish_contour(false, is_line);
        self.outer
    }

    /// The side being stroked.
    fn path(&mut self) -> &mut SkPath {
        if self.stroke_type > 0 { &mut self.outer } else { &mut self.inner }
    }

    fn pre_join_to(&mut self, curr: Point, curr_is_line: bool) -> Option<(Point, Point)> {
        let prev = self.prev_pt;
        let (normal, unit_normal) = match set_normal_unit_normal(self.prev_pt, curr, self.res_scale, self.radius) {
            Some(n) => n,
            None => {
                if self.cap == LineCap::Butt {
                    return None;
                }
                // Square and round caps draw a zero length segment too, upright.
                (pt(self.radius, 0.0), pt(1.0, 0.0))
            }
        };
        if self.segment_count == 0 {
            self.first_normal = normal;
            self.first_unit_normal = unit_normal;
            self.first_outer_pt = pt(prev.x + normal.x, prev.y + normal.y);
            self.outer.move_to(self.first_outer_pt.x, self.first_outer_pt.y);
            self.inner.move_to(prev.x - normal.x, prev.y - normal.y);
        } else {
            join(
                self.join,
                &mut self.outer,
                &mut self.inner,
                self.prev_unit_normal,
                self.prev_pt,
                unit_normal,
                self.radius,
                self.inv_miter_limit,
                self.prev_is_line,
                curr_is_line,
            );
        }
        self.prev_is_line = curr_is_line;
        Some((normal, unit_normal))
    }

    fn post_join_to(&mut self, curr: Point, normal: Point, unit_normal: Point) {
        self.join_completed = true;
        self.prev_pt = curr;
        self.prev_unit_normal = unit_normal;
        self.prev_normal = normal;
        self.segment_count += 1;
    }

    fn finish_contour(&mut self, close: bool, curr_is_line: bool) {
        if self.segment_count > 0 {
            if close {
                join(
                    self.join,
                    &mut self.outer,
                    &mut self.inner,
                    self.prev_unit_normal,
                    self.prev_pt,
                    self.first_unit_normal,
                    self.radius,
                    self.inv_miter_limit,
                    self.prev_is_line,
                    curr_is_line,
                );
                self.outer.close();
                // The inner side as its own contour (`fCanIgnoreCenter` is only for stroke-and-fill).
                let p = self.inner.last_point().unwrap_or_default();
                self.outer.move_to(p.x, p.y);
                self.outer.reverse_path_to(&self.inner);
                self.outer.close();
            } else {
                // Cap the end, the inner side back, then cap the start.
                let p = self.inner.last_point().unwrap_or_default();
                cap(self.cap, &mut self.outer, self.prev_pt, self.prev_normal, p, curr_is_line);
                self.outer.reverse_path_to(&self.inner);
                cap(self.cap, &mut self.outer, self.first_pt, neg(self.first_normal), self.first_outer_pt, self.prev_is_line);
                self.outer.close();
            }
            if !self.cusper.verbs.is_empty() {
                self.outer.add_path(&self.cusper);
                self.cusper = SkPath::new();
            }
        }
        self.inner = SkPath::new();
        self.segment_count = -1;
        self.first_outer_pt_index_in_contour = self.outer.count_points();
    }

    fn move_to(&mut self, p: Point) {
        if self.segment_count > 0 {
            self.finish_contour(false, false);
        }
        self.segment_count = 0;
        self.first_pt = p;
        self.prev_pt = p;
        self.join_completed = false;
    }

    /// `line_to(currPt, normal)`: both sides.
    fn line_to_sides(&mut self, curr: Point, normal: Point) {
        self.outer.line_to(curr.x + normal.x, curr.y + normal.y);
        self.inner.line_to(curr.x - normal.x, curr.y - normal.y);
    }

    fn line_to(&mut self, curr: Point, iter: Option<&SrcIter>) {
        let tol = NEARLY_ZERO * self.inv_res_scale;
        let teeny_line = (self.prev_pt.x - curr.x).abs() <= tol && (self.prev_pt.y - curr.y).abs() <= tol;
        if self.cap == LineCap::Butt && teeny_line {
            return;
        }
        if teeny_line && (self.join_completed || iter.is_some_and(has_valid_tangent)) {
            return;
        }
        let Some((normal, unit_normal)) = self.pre_join_to(curr, true) else { return };
        self.line_to_sides(curr, normal);
        self.post_join_to(curr, normal, unit_normal);
    }

    /// `lineTo(reduction)`, then `lineTo(end)` with a round join between them, for a curve whose points lie on a
    /// line with its control points outside its ends.
    fn degenerate_lines(&mut self, reduction: &[Point], end: Point) {
        self.line_to(reduction[0], None);
        let saved = self.join;
        self.join = Join::Round;
        for p in &reduction[1..] {
            self.line_to(*p, None);
        }
        self.line_to(end, None);
        self.join = saved;
    }

    fn set_quad_end_normal(&self, quad: &[Point; 3], normal_ab: Point, unit_normal_ab: Point) -> (Point, Point) {
        set_normal_unit_normal(quad[1], quad[2], self.res_scale, self.radius).unwrap_or((normal_ab, unit_normal_ab))
    }

    fn set_cubic_end_normal(&self, cubic: &[Point; 4], normal_ab: Point, unit_normal_ab: Point) -> (Point, Point) {
        let mut ab = sub(cubic[1], cubic[0]);
        let mut cd = sub(cubic[3], cubic[2]);
        let mut degenerate_ab = degenerate_vector(ab);
        let mut degenerate_cd = degenerate_vector(cd);
        if degenerate_ab && degenerate_cd {
            return (normal_ab, unit_normal_ab);
        }
        if degenerate_ab {
            ab = sub(cubic[2], cubic[0]);
            degenerate_ab = degenerate_vector(ab);
        }
        if degenerate_cd {
            cd = sub(cubic[3], cubic[1]);
            degenerate_cd = degenerate_vector(cd);
        }
        if degenerate_ab || degenerate_cd {
            return (normal_ab, unit_normal_ab);
        }
        set_normal_unit_normal2(cd, self.radius).unwrap_or((normal_ab, unit_normal_ab))
    }

    fn init_quad(&mut self, outer: bool, quad_points: &mut QuadConstruct, start: f32, end: f32) {
        self.stroke_type = if outer { 1 } else { -1 };
        self.found_tangents = false;
        quad_points.init(start, end);
    }

    fn conic_to(&mut self, pt1: Point, pt2: Point, weight: f32) {
        let conic = Conic { pts: [self.prev_pt, pt1, pt2], w: weight };
        let (reduction_type, reduction) = check_conic_linear(&conic);
        match reduction_type {
            // A degenerate curve after a move is a zero length line, which square and round caps draw.
            ReductionType::Point | ReductionType::Line => {
                self.line_to(pt2, None);
                return;
            }
            ReductionType::Degenerate => {
                self.degenerate_lines(&[reduction], pt2);
                return;
            }
            _ => {}
        }
        let Some((normal_ab, unit_ab)) = self.pre_join_to(pt1, false) else {
            self.line_to(pt2, None);
            return;
        };
        let mut quad_points = QuadConstruct::default();
        self.init_quad(true, &mut quad_points, 0.0, 1.0);
        self.conic_stroke(&conic, &mut quad_points);
        self.init_quad(false, &mut quad_points, 0.0, 1.0);
        self.conic_stroke(&conic, &mut quad_points);
        let (normal_bc, unit_bc) = self.set_quad_end_normal(&conic.pts, normal_ab, unit_ab);
        self.post_join_to(pt2, normal_bc, unit_bc);
    }

    fn quad_to(&mut self, pt1: Point, pt2: Point) {
        let quad = [self.prev_pt, pt1, pt2];
        let (reduction_type, reduction) = check_quad_linear(&quad);
        match reduction_type {
            ReductionType::Point | ReductionType::Line => {
                self.line_to(pt2, None);
                return;
            }
            ReductionType::Degenerate => {
                self.degenerate_lines(&[reduction], pt2);
                return;
            }
            _ => {}
        }
        let Some((normal_ab, unit_ab)) = self.pre_join_to(pt1, false) else {
            self.line_to(pt2, None);
            return;
        };
        let mut quad_points = QuadConstruct::default();
        self.init_quad(true, &mut quad_points, 0.0, 1.0);
        self.quad_stroke(&quad, &mut quad_points);
        self.init_quad(false, &mut quad_points, 0.0, 1.0);
        self.quad_stroke(&quad, &mut quad_points);
        let (normal_bc, unit_bc) = self.set_quad_end_normal(&quad, normal_ab, unit_ab);
        self.post_join_to(pt2, normal_bc, unit_bc);
    }

    fn cubic_to(&mut self, pt1: Point, pt2: Point, pt3: Point) {
        let cubic = [self.prev_pt, pt1, pt2, pt3];
        let (reduction_type, reduction, tangent_pt) = check_cubic_linear(&cubic);
        match reduction_type {
            ReductionType::Point | ReductionType::Line => {
                self.line_to(pt3, None);
                return;
            }
            ReductionType::Degenerate | ReductionType::Degenerate2 | ReductionType::Degenerate3 => {
                self.degenerate_lines(&reduction, pt3);
                return;
            }
            ReductionType::Quad => {}
        }
        let Some((normal_ab, unit_ab)) = self.pre_join_to(tangent_pt, false) else {
            self.line_to(pt3, None);
            return;
        };
        let t_values = find_cubic_inflections(&cubic);
        let mut last_t = 0.0;
        for index in 0..=t_values.len() {
            let next_t = t_values.get(index).copied().unwrap_or(1.0);
            let mut quad_points = QuadConstruct::default();
            self.init_quad(true, &mut quad_points, last_t, next_t);
            self.cubic_stroke(&cubic, &mut quad_points);
            self.init_quad(false, &mut quad_points, last_t, next_t);
            self.cubic_stroke(&cubic, &mut quad_points);
            last_t = next_t;
        }
        let cusp = find_cubic_cusp(&cubic);
        if cusp > 0.0 {
            let loc = eval_cubic_at(&cubic, cusp);
            self.cusper.add_circle(loc.x, loc.y, self.radius);
        }
        // The join even when one side's stroke failed, so the inner side isn't reversed with a partial path.
        let (normal_cd, unit_cd) = self.set_cubic_end_normal(&cubic, normal_ab, unit_ab);
        self.post_join_to(pt3, normal_cd, unit_cd);
    }

    /// `setRayPts`: the point `radius` off the curve at `t_pt` on this side, and a point along its tangent.
    fn set_ray_points(&self, t_pt: Point, dxy: Point) -> (Point, Point) {
        let dxy = set_length(dxy.x, dxy.y, self.radius).unwrap_or(pt(self.radius, 0.0));
        let axis_flip = self.stroke_type as f32;
        let on = pt(t_pt.x + axis_flip * dxy.y, t_pt.y - axis_flip * dxy.x);
        let tangent = pt(on.x + dxy.x, on.y + dxy.y);
        (on, tangent)
    }

    /// `conicPerpRay`: the point on the conic, the stroke's point and the stroke's tangent point.
    fn conic_perp_ray(&self, conic: &Conic, t: f32) -> (Point, Point, Point) {
        let t_pt = conic.eval_at(t);
        let mut dxy = conic.eval_tangent_at(t);
        if dxy.x == 0.0 && dxy.y == 0.0 {
            dxy = sub(conic.pts[2], conic.pts[0]);
        }
        let (on, tangent) = self.set_ray_points(t_pt, dxy);
        (t_pt, on, tangent)
    }

    fn conic_quad_ends(&self, conic: &Conic, q: &mut QuadConstruct) {
        if !q.start_set {
            let (_, on, tangent) = self.conic_perp_ray(conic, q.start_t);
            q.quad[0] = on;
            q.tangent_start = tangent;
            q.start_set = true;
        }
        if !q.end_set {
            let (_, on, tangent) = self.conic_perp_ray(conic, q.end_t);
            q.quad[2] = on;
            q.tangent_end = tangent;
            q.end_set = true;
        }
    }

    /// `cubicPerpRay`.
    fn cubic_perp_ray(&self, cubic: &[Point; 4], t: f32) -> (Point, Point, Point) {
        let (t_pt, mut dxy) = eval_cubic_at_with_tangent(cubic, t);
        if dxy.x == 0.0 && dxy.y == 0.0 {
            let mut c_pts: [Point; 4] = *cubic;
            if t.abs() <= NEARLY_ZERO {
                dxy = sub(cubic[2], cubic[0]);
            } else if (1.0 - t).abs() <= NEARLY_ZERO {
                dxy = sub(cubic[3], cubic[1]);
            } else {
                // An inflection on the cusp: the tangent from the cubic split there.
                let chopped = chop_cubic_at(cubic, t);
                dxy = sub(chopped[3], chopped[2]);
                if dxy.x == 0.0 && dxy.y == 0.0 {
                    dxy = sub(chopped[3], chopped[1]);
                    c_pts = [chopped[0], chopped[1], chopped[2], chopped[3]];
                }
            }
            if dxy.x == 0.0 && dxy.y == 0.0 {
                dxy = sub(c_pts[3], c_pts[0]);
            }
        }
        let (on, tangent) = self.set_ray_points(t_pt, dxy);
        (t_pt, on, tangent)
    }

    fn cubic_quad_ends(&self, cubic: &[Point; 4], q: &mut QuadConstruct) {
        if !q.start_set {
            let (_, on, tangent) = self.cubic_perp_ray(cubic, q.start_t);
            q.quad[0] = on;
            q.tangent_start = tangent;
            q.start_set = true;
        }
        if !q.end_set {
            let (_, on, tangent) = self.cubic_perp_ray(cubic, q.end_t);
            q.quad[2] = on;
            q.tangent_end = tangent;
            q.end_set = true;
        }
    }

    /// `quadPerpRay`.
    fn quad_perp_ray(&self, quad: &[Point; 3], t: f32) -> (Point, Point, Point) {
        let t_pt = eval_quad_at(quad, t);
        let mut dxy = eval_quad_tangent_at(quad, t);
        if dxy.x == 0.0 && dxy.y == 0.0 {
            dxy = sub(quad[2], quad[0]);
        }
        let (on, tangent) = self.set_ray_points(t_pt, dxy);
        (t_pt, on, tangent)
    }

    /// `intersectRay`: whether the stroke's tangents at the span's ends meet so that a quad can stroke it, and
    /// that quad's control point.
    fn intersect_ray(&self, q: &mut QuadConstruct, ray_type: RayType) -> ResultType {
        let start = q.quad[0];
        let end = q.quad[2];
        let a_len = sub(q.tangent_start, start);
        let b_len = sub(q.tangent_end, end);
        let denom = cross(a_len, b_len);
        if denom == 0.0 || !denom.is_finite() {
            q.opposite_tangents = dot(a_len, b_len) < 0.0;
            return ResultType::Degenerate;
        }
        q.opposite_tangents = false;
        let ab0 = sub(start, end);
        let mut numer_a = cross(b_len, ab0);
        let numer_b = cross(a_len, ab0);
        if (numer_a >= 0.0) == (numer_b >= 0.0) {
            // The control point is outside the ends: a line is good enough when both ends are near the other's
            // tangent.
            let dist1 = pt_to_line(start, end, q.tangent_end);
            let dist2 = pt_to_line(end, start, q.tangent_start);
            if max(dist1, dist2) <= self.inv_res_scale_squared {
                return ResultType::Degenerate;
            }
            return ResultType::Split;
        }
        // The ratio is too large when adding one to it is lost.
        numer_a /= denom;
        let valid_divide = numer_a > numer_a - 1.0;
        if valid_divide {
            if ray_type == RayType::CtrlPt {
                q.quad[1] = pt(
                    start.x * (1.0 - numer_a) + q.tangent_start.x * numer_a,
                    start.y * (1.0 - numer_a) + q.tangent_start.y * numer_a,
                );
            }
            return ResultType::Quad;
        }
        q.opposite_tangents = dot(a_len, b_len) < 0.0;
        // Parallel tangents: a line is good enough.
        ResultType::Degenerate
    }

    fn tangents_meet(&self, cubic: &[Point; 4], q: &mut QuadConstruct) -> ResultType {
        self.cubic_quad_ends(cubic, q);
        self.intersect_ray(q, RayType::ResultType)
    }

    /// `ptInQuadBounds`: a quick reject.
    fn pt_in_quad_bounds(&self, quad: &[Point; 3], p: Point) -> bool {
        let x_min = min(min(quad[0].x, quad[1].x), quad[2].x);
        if p.x + self.inv_res_scale < x_min {
            return false;
        }
        let x_max = max(max(quad[0].x, quad[1].x), quad[2].x);
        if p.x - self.inv_res_scale > x_max {
            return false;
        }
        let y_min = min(min(quad[0].y, quad[1].y), quad[2].y);
        if p.y + self.inv_res_scale < y_min {
            return false;
        }
        let y_max = max(max(quad[0].y, quad[1].y), quad[2].y);
        p.y - self.inv_res_scale <= y_max
    }

    /// `strokeCloseEnough`: whether the stroke quad passes within tolerance of the ray from the curve's midpoint.
    fn stroke_close_enough(&self, stroke: &[Point; 3], ray: &[Point; 2], q: &QuadConstruct) -> ResultType {
        let stroke_mid = eval_quad_at(stroke, 0.5);
        if points_within_dist(ray[0], stroke_mid, self.inv_res_scale) {
            if sharp_angle(&q.quad) {
                return ResultType::Split;
            }
            return ResultType::Quad;
        }
        if !self.pt_in_quad_bounds(stroke, ray[0]) {
            return ResultType::Split;
        }
        let roots = intersect_quad_ray(ray, stroke);
        if roots.len() != 1 {
            return ResultType::Split;
        }
        let quad_pt = eval_quad_at(stroke, roots[0]);
        let error = self.inv_res_scale * (1.0 - (roots[0] - 0.5).abs() * 2.0);
        if points_within_dist(ray[0], quad_pt, error) {
            if sharp_angle(&q.quad) {
                return ResultType::Split;
            }
            return ResultType::Quad;
        }
        ResultType::Split
    }

    fn compare_quad_cubic(&self, cubic: &[Point; 4], q: &mut QuadConstruct) -> ResultType {
        self.cubic_quad_ends(cubic, q);
        let result = self.intersect_ray(q, RayType::CtrlPt);
        if result != ResultType::Quad {
            return result;
        }
        let (ray1, ray0, _) = self.cubic_perp_ray(cubic, q.mid_t);
        let quad = q.quad;
        self.stroke_close_enough(&quad, &[ray0, ray1], q)
    }

    fn compare_quad_conic(&self, conic: &Conic, q: &mut QuadConstruct) -> ResultType {
        self.conic_quad_ends(conic, q);
        let result = self.intersect_ray(q, RayType::CtrlPt);
        if result != ResultType::Quad {
            return result;
        }
        let (ray1, ray0, _) = self.conic_perp_ray(conic, q.mid_t);
        let quad = q.quad;
        self.stroke_close_enough(&quad, &[ray0, ray1], q)
    }

    fn compare_quad_quad(&self, quad: &[Point; 3], q: &mut QuadConstruct) -> ResultType {
        if !q.start_set {
            let (_, on, tangent) = self.quad_perp_ray(quad, q.start_t);
            q.quad[0] = on;
            q.tangent_start = tangent;
            q.start_set = true;
        }
        if !q.end_set {
            let (_, on, tangent) = self.quad_perp_ray(quad, q.end_t);
            q.quad[2] = on;
            q.tangent_end = tangent;
            q.end_set = true;
        }
        let result = self.intersect_ray(q, RayType::CtrlPt);
        if result != ResultType::Quad {
            return result;
        }
        let (ray1, ray0, _) = self.quad_perp_ray(quad, q.mid_t);
        let quad = q.quad;
        self.stroke_close_enough(&quad, &[ray0, ray1], q)
    }

    fn add_degenerate_line(&mut self, q: &QuadConstruct) {
        let p = q.quad[2];
        self.path().line_to(p.x, p.y);
    }

    fn add_stroke_quad(&mut self, q: &QuadConstruct) {
        let s = q.quad;
        self.path().quad_to(s[1].x, s[1].y, s[2].x, s[2].y);
    }

    fn cubic_mid_on_line(&self, cubic: &[Point; 4], q: &QuadConstruct) -> bool {
        let (_, stroke_mid, _) = self.cubic_perp_ray(cubic, q.mid_t);
        pt_to_line(stroke_mid, q.quad[0], q.quad[2]) < self.inv_res_scale_squared
    }

    fn cubic_stroke(&mut self, cubic: &[Point; 4], q: &mut QuadConstruct) -> bool {
        if !self.found_tangents {
            let result = self.tangents_meet(cubic, q);
            if result != ResultType::Quad {
                if (result == ResultType::Degenerate || points_within_dist(q.quad[0], q.quad[2], self.inv_res_scale))
                    && self.cubic_mid_on_line(cubic, q)
                {
                    self.add_degenerate_line(q);
                    return true;
                }
            } else {
                self.found_tangents = true;
            }
        }
        if self.found_tangents {
            let result = self.compare_quad_cubic(cubic, q);
            if result == ResultType::Quad {
                self.add_stroke_quad(q);
                return true;
            }
            if result == ResultType::Degenerate && !q.opposite_tangents {
                self.add_degenerate_line(q);
                return true;
            }
        }
        if !q.quad[2].x.is_finite() || !q.quad[2].y.is_finite() {
            // The projected quad isn't representable.
            return false;
        }
        self.recursion_depth += 1;
        if self.recursion_depth > RECURSIVE_LIMITS[usize::from(self.found_tangents)] {
            return false;
        }
        let mut half = QuadConstruct::default();
        if !half.init_with_start(q) {
            self.add_degenerate_line(q);
            self.recursion_depth -= 1;
            return true;
        }
        if !self.cubic_stroke(cubic, &mut half) {
            return false;
        }
        if !half.init_with_end(q) {
            self.add_degenerate_line(q);
            self.recursion_depth -= 1;
            return true;
        }
        if !self.cubic_stroke(cubic, &mut half) {
            return false;
        }
        self.recursion_depth -= 1;
        true
    }

    fn conic_stroke(&mut self, conic: &Conic, q: &mut QuadConstruct) -> bool {
        let result = self.compare_quad_conic(conic, q);
        if result == ResultType::Quad {
            self.add_stroke_quad(q);
            return true;
        }
        if result == ResultType::Degenerate {
            self.add_degenerate_line(q);
            return true;
        }
        self.recursion_depth += 1;
        if self.recursion_depth > RECURSIVE_LIMITS[CONIC_RECURSIVE_LIMIT] {
            return false;
        }
        let mut half = QuadConstruct::default();
        half.init_with_start(q);
        if !self.conic_stroke(conic, &mut half) {
            return false;
        }
        half.init_with_end(q);
        if !self.conic_stroke(conic, &mut half) {
            return false;
        }
        self.recursion_depth -= 1;
        true
    }

    fn quad_stroke(&mut self, quad: &[Point; 3], q: &mut QuadConstruct) -> bool {
        let result = self.compare_quad_quad(quad, q);
        if result == ResultType::Quad {
            self.add_stroke_quad(q);
            return true;
        }
        if result == ResultType::Degenerate {
            self.add_degenerate_line(q);
            return true;
        }
        self.recursion_depth += 1;
        if self.recursion_depth > RECURSIVE_LIMITS[QUAD_RECURSIVE_LIMIT] {
            return false;
        }
        let mut half = QuadConstruct::default();
        half.init_with_start(q);
        if !self.quad_stroke(quad, &mut half) {
            return false;
        }
        half.init_with_end(q);
        if !self.quad_stroke(quad, &mut half) {
            return false;
        }
        self.recursion_depth -= 1;
        true
    }
}

/// The joins this port can draw: Skia's three. `MiterClip` is tiny-skia's own.
pub fn supports(stroke: &Stroke) -> bool {
    stroke.line_join != LineJoin::MiterClip
}

/// `SkStroke::strokePath(src, &dst)` with `SkStroke`'s width, miter limit, cap and join from `stroke` (its dashes
/// are ignored) and `res_scale` (`SkStrokeRec`'s, 1 without a scaling matrix): the outline to fill with non-zero
/// winding. A closed rectangle is `strokeRect`'s; an empty path for a width that isn't above 0.
///
/// `stroke.line_join` must not be `MiterClip` ([`supports`]); it is taken as a miter join.
pub fn stroke_path(src: &SkPath, stroke: &Stroke, res_scale: f32) -> SkPath {
    let radius = stroke.width * 0.5;
    if radius <= 0.0 {
        return SkPath::new();
    }
    let join = match stroke.line_join {
        LineJoin::Miter | LineJoin::MiterClip => Join::Miter,
        LineJoin::Round => Join::Round,
        LineJoin::Bevel => Join::Bevel,
    };
    if let Some((rect, true, ccw)) = src.is_rect() {
        return stroke_rect(rect, stroke.width, stroke.miter_limit, join, ccw);
    }
    let mut stroker = Stroker::new(radius, stroke.miter_limit, stroke.line_cap, join, res_scale);
    let mut iter = SrcIter::new(&src.verbs);
    #[derive(PartialEq)]
    enum Last {
        Move,
        Line,
        Curve,
    }
    let mut last_segment = Last::Move;
    loop {
        match iter.next() {
            Seg::Move(p) => stroker.move_to(p),
            Seg::Line(_, p) => {
                stroker.line_to(p, Some(&iter));
                last_segment = Last::Line;
            }
            Seg::Quad(p) => {
                stroker.quad_to(p[1], p[2]);
                last_segment = Last::Curve;
            }
            Seg::Conic(p, w) => {
                stroker.conic_to(p[1], p[2], w);
                last_segment = Last::Curve;
            }
            Seg::Cubic(p) => {
                stroker.cubic_to(p[1], p[2], p[3]);
                last_segment = Last::Curve;
            }
            Seg::Close => {
                if stroker.cap != LineCap::Butt {
                    // A move then a close, or a move then only zero length segments, is a zero length line, which
                    // square and round caps draw.
                    if stroker.has_only_move_to() {
                        let p = stroker.first_pt;
                        stroker.line_to(p, None);
                        last_segment = Last::Line;
                        continue;
                    }
                    if stroker.is_current_contour_empty() {
                        last_segment = Last::Line;
                        continue;
                    }
                }
                stroker.close(last_segment == Last::Line);
            }
            Seg::Done => break,
        }
    }
    stroker.done(last_segment == Last::Line)
}

/// `SkStroke::strokeRect` for a sorted rectangle (`SkPath::isRect` sorts it): the outer rectangle with mitered,
/// bevelled or round corners, and the inner one the other way round when the stroke doesn't fill it.
fn stroke_rect(rect: [f32; 4], width: f32, miter_limit: f32, mut join: Join, ccw: bool) -> SkPath {
    let mut dst = SkPath::new();
    let radius = width * 0.5;
    if radius <= 0.0 {
        return dst;
    }
    let [l, t, r, b] = rect;
    let (rw, rh) = (r - l, b - t);
    // `outset`.
    let (ol, ot, or, ob) = (l - radius, t - radius, r + radius, b + radius);
    if join == Join::Miter && miter_limit < std::f32::consts::SQRT_2 {
        join = Join::Bevel;
    }
    match join {
        Join::Miter => dst.add_rect_dir(ol, ot, or, ob, ccw, 0),
        Join::Bevel => {
            // `addBevel`.
            let mut pts = [
                pt(l, ot),
                pt(r, ot),
                pt(or, t),
                pt(or, b),
                pt(r, ob),
                pt(l, ob),
                pt(ol, b),
                pt(ol, t),
            ];
            if ccw {
                pts.reverse();
            }
            dst.add_poly(&pts, true);
        }
        Join::Round => dst.add_round_rect_dir(ol, ot, or, ob, radius, radius, ccw),
    }
    if width < min(rw, rh) {
        // `inset`.
        dst.add_rect_dir(l + radius, t + radius, r - radius, b - radius, !ccw, 0);
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(width: f32, cap: LineCap, join: LineJoin) -> Stroke {
        Stroke { width, line_cap: cap, line_join: join, ..Default::default() }
    }

    fn line(x0: f32, y0: f32, x1: f32, y1: f32) -> SkPath {
        let mut p = SkPath::new();
        p.move_to(x0, y0);
        p.line_to(x1, y1);
        p
    }

    #[test]
    fn a_butt_line_is_a_closed_quadrilateral() {
        // The outer side (`fOuter`), the end cap's line to the inner side, the inner side reversed, and the start
        // cap's line back, closed.
        let out = stroke_path(&line(0.0, 0.0, 10.0, 0.0), &stroke(2.0, LineCap::Butt, LineJoin::Miter), 1.0);
        assert_eq!(
            out.verbs,
            vec![
                Verb::Move(pt(0.0, -1.0)),
                Verb::Line(pt(10.0, -1.0)),
                Verb::Line(pt(10.0, 1.0)),
                Verb::Line(pt(0.0, 1.0)),
                Verb::Line(pt(0.0, -1.0)),
                Verb::Close,
            ]
        );
    }

    #[test]
    fn a_square_cap_moves_the_side_ends_out() {
        // With a line on the other side, the square cap moves the side's last point out by the radius instead of
        // adding one (`setLastPt`); the start cap moves the reversed inner side's end, not the contour's move.
        let out = stroke_path(&line(0.0, 0.0, 10.0, 0.0), &stroke(2.0, LineCap::Square, LineJoin::Miter), 1.0);
        assert_eq!(
            out.verbs,
            vec![
                Verb::Move(pt(0.0, -1.0)),
                Verb::Line(pt(11.0, -1.0)),
                Verb::Line(pt(11.0, 1.0)),
                Verb::Line(pt(-1.0, 1.0)),
                Verb::Line(pt(-1.0, -1.0)),
                Verb::Close,
            ]
        );
    }

    #[test]
    fn a_round_cap_is_two_quarter_conics() {
        let out = stroke_path(&line(0.0, 0.0, 10.0, 0.0), &stroke(2.0, LineCap::Round, LineJoin::Miter), 1.0);
        assert_eq!(
            out.verbs,
            vec![
                Verb::Move(pt(0.0, -1.0)),
                Verb::Line(pt(10.0, -1.0)),
                Verb::Conic(pt(11.0, -1.0), pt(11.0, 0.0), ROOT2_OVER2),
                Verb::Conic(pt(11.0, 1.0), pt(10.0, 1.0), ROOT2_OVER2),
                Verb::Line(pt(0.0, 1.0)),
                Verb::Conic(pt(-1.0, 1.0), pt(-1.0, 0.0), ROOT2_OVER2),
                Verb::Conic(pt(-1.0, -1.0), pt(0.0, -1.0), ROOT2_OVER2),
                Verb::Close,
            ]
        );
    }

    #[test]
    fn a_zero_length_line_draws_only_with_a_cap() {
        let dot = line(5.0, 5.0, 5.0, 5.0);
        assert!(stroke_path(&dot, &stroke(4.0, LineCap::Butt, LineJoin::Miter), 1.0).verbs.is_empty());
        // Square: upright, a 4 x 4 square around the point, each cap moving its side's end out (`setLastPt`).
        let sq = stroke_path(&dot, &stroke(4.0, LineCap::Square, LineJoin::Miter), 1.0);
        assert_eq!(
            sq.verbs,
            vec![
                Verb::Move(pt(7.0, 5.0)),
                Verb::Line(pt(7.0, 7.0)),
                Verb::Line(pt(3.0, 7.0)),
                Verb::Line(pt(3.0, 3.0)),
                Verb::Line(pt(7.0, 3.0)),
                Verb::Close,
            ]
        );
        // Round: a circle of four conics.
        let round = stroke_path(&dot, &stroke(4.0, LineCap::Round, LineJoin::Miter), 1.0);
        assert_eq!(round.verbs.iter().filter(|v| matches!(v, Verb::Conic(..))).count(), 4);
        // A move and a close is a dot as well.
        let mut mc = SkPath::new();
        mc.move_to(5.0, 5.0);
        mc.close();
        assert_eq!(stroke_path(&mc, &stroke(4.0, LineCap::Round, LineJoin::Miter), 1.0), round);
    }

    #[test]
    fn a_round_join_emits_conics_on_the_outer_side() {
        let mut p = line(0.0, 0.0, 10.0, 0.0);
        p.line_to(10.0, 10.0);
        let out = stroke_path(&p, &stroke(2.0, LineCap::Butt, LineJoin::Round), 1.0);
        // A right turn: the outer side goes round the corner with one quarter conic, the inner side through the
        // pivot.
        assert_eq!(out.verbs[0], Verb::Move(pt(0.0, -1.0)));
        assert_eq!(out.verbs[1], Verb::Line(pt(10.0, -1.0)));
        let Verb::Conic(c, e, w) = out.verbs[2] else { panic!("a conic: {:?}", out.verbs) };
        assert_eq!(w, ROOT2_OVER2);
        assert!((c.x - 11.0).abs() < 1e-6 && (c.y + 1.0).abs() < 1e-6, "{c:?}");
        assert!((e.x - 11.0).abs() < 1e-6 && e.y.abs() < 1e-6, "{e:?}");
        assert_eq!(out.verbs.iter().filter(|v| matches!(v, Verb::Conic(..))).count(), 1);
        // Bevel and miter joins make lines.
        let bevel = stroke_path(&p, &stroke(2.0, LineCap::Butt, LineJoin::Bevel), 1.0);
        assert!(bevel.verbs.iter().all(|v| !matches!(v, Verb::Conic(..))));
        let miter = stroke_path(&p, &stroke(2.0, LineCap::Butt, LineJoin::Miter), 1.0);
        assert!(miter.points().contains(&pt(11.0, -1.0)));
    }

    #[test]
    fn a_closed_contour_has_two_contours() {
        // A closed triangle (not a rectangle): the outer side closed, then the inner side reversed and closed.
        let mut p = SkPath::new();
        p.move_to(0.0, 0.0);
        p.line_to(20.0, 0.0);
        p.line_to(10.0, 15.0);
        p.close();
        let out = stroke_path(&p, &stroke(2.0, LineCap::Butt, LineJoin::Miter), 1.0);
        let moves = out.verbs.iter().filter(|v| matches!(v, Verb::Move(_))).count();
        let closes = out.verbs.iter().filter(|v| matches!(v, Verb::Close)).count();
        assert_eq!((moves, closes), (2, 2));
    }

    #[test]
    fn a_closed_rectangle_takes_stroke_rect() {
        let mut p = SkPath::new();
        p.add_rect(10.0, 10.0, 30.0, 20.0, 0);
        let out = stroke_path(&p, &stroke(4.0, LineCap::Butt, LineJoin::Miter), 1.0);
        let mut want = SkPath::new();
        want.add_rect_dir(8.0, 8.0, 32.0, 22.0, false, 0);
        want.add_rect_dir(12.0, 12.0, 28.0, 18.0, true, 0);
        assert_eq!(out, want);
        // Round corners are a round rectangle of the radius; a stroke as wide as the rectangle has no hole.
        let round = stroke_path(&p, &stroke(10.0, LineCap::Butt, LineJoin::Round), 1.0);
        let mut want = SkPath::new();
        want.add_round_rect(5.0, 5.0, 35.0, 25.0, 5.0, 5.0);
        assert_eq!(round, want);
        // Bevelled: an octagon.
        let bevel = stroke_path(&p, &stroke(4.0, LineCap::Butt, LineJoin::Bevel), 1.0);
        assert_eq!(bevel.verbs[..9].iter().filter(|v| matches!(v, Verb::Line(_))).count(), 7);
        assert_eq!(bevel.verbs[0], Verb::Move(pt(10.0, 8.0)));
        // An open rectangle is stroked as lines.
        let mut open = SkPath::new();
        open.move_to(10.0, 10.0);
        open.line_to(30.0, 10.0);
        open.line_to(30.0, 20.0);
        open.line_to(10.0, 20.0);
        open.line_to(10.0, 10.0);
        assert!(open.is_rect().is_some_and(|(_, closed, _)| !closed));
    }

    #[test]
    fn a_conic_is_stroked_as_quads_on_both_sides() {
        let mut p = SkPath::new();
        p.add_arc(0.0, 0.0, 40.0, 40.0, 180.0, 90.0);
        let out = stroke_path(&p, &stroke(3.0, LineCap::Butt, LineJoin::Miter), 1.0);
        assert!(out.verbs.iter().any(|v| matches!(v, Verb::Quad(..))));
        assert!(out.verbs.iter().all(|v| !matches!(v, Verb::Conic(..))));
        // Every point of the outline lies within the stroke's radius of the circle's 20 px, give or take the
        // tolerance and the quads' control points.
        let ends: Vec<Point> = out
            .verbs
            .iter()
            .filter_map(|v| match *v {
                Verb::Move(p) | Verb::Line(p) | Verb::Quad(_, p) => Some(p),
                _ => None,
            })
            .collect();
        for e in ends {
            let d = ((e.x - 20.0).powi(2) + (e.y - 20.0).powi(2)).sqrt();
            assert!((d - 21.5).abs() < 1e-3 || (d - 18.5).abs() < 1e-3, "{e:?} at {d}");
        }
    }

    #[test]
    fn geometry_matches_skia() {
        // `SkFindUnitQuadRoots`: (t - 0.25)(t - 0.5) = t² - 0.75 t + 0.125.
        assert_eq!(unit_quad_roots(1.0, -0.75, 0.125), vec![0.25, 0.5]);
        assert_eq!(unit_quad_roots(0.0, 2.0, -1.0), vec![0.5]);
        // A half circle conic's middle.
        let c = Conic { pts: [pt(1.0, 0.0), pt(1.0, 1.0), pt(0.0, 1.0)], w: ROOT2_OVER2 };
        let m = c.eval_at(0.5);
        assert!((m.x - ROOT2_OVER2).abs() < 1e-6 && (m.y - ROOT2_OVER2).abs() < 1e-6);
        // An S-shaped cubic inflects once, in its middle.
        let s = [pt(0.0, 0.0), pt(10.0, 10.0), pt(0.0, 10.0), pt(10.0, 0.0)];
        assert_eq!(find_cubic_inflections(&s), vec![0.5]);
    }
}
