//! Skia's path construction for the shapes the effects draw (`SKPath.AddRect`, `AddRoundRect`, `AddOval`,
//! `AddCircle`), kept as Skia's verbs with its conics, so a fill through [`crate::scan`] sees the same edges and the
//! same point count as SkiaSharp's: Skia turns each conic into quads only when it builds the edges
//! (`SkEdgeBuilder`, `SkAutoConicToQuads` with a quarter pixel tolerance), and picks its rasterizer from the points
//! the path stores (`ShouldUseAAA`). tiny-skia turns conics into quads as they are added, with at least two quads
//! each, so small round shapes come out rounder there and its point count is larger.

use tiny_skia::Point;

/// One of Skia's path verbs with its points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verb {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Conic(Point, Point, f32),
    Cubic(Point, Point, Point),
    Close,
}

/// `SK_ScalarRoot2Over2`, the weight of a quarter circle's conic.
pub(crate) const ROOT2_OVER2: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// A path as Skia builds it (`SkPath`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkPath {
    pub verbs: Vec<Verb>,
    last_move: Option<Point>,
    /// A verb after `close` starts at the last move point (`injectMoveToIfNeeded`).
    needs_move: bool,
}

fn pt(x: f32, y: f32) -> Point {
    Point::from_xy(x, y)
}

/// `SK_ScalarNearlyZero`.
pub(crate) const NEARLY_ZERO: f32 = 1.0 / 4096.0;

/// An affine `SkMatrix`: `x' = x * sx + y * kx + tx`, `y' = x * ky + y * sy + ty`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Affine {
    pub(crate) sx: f32,
    pub(crate) kx: f32,
    pub(crate) tx: f32,
    pub(crate) ky: f32,
    pub(crate) sy: f32,
    pub(crate) ty: f32,
}

impl Affine {
    /// `SkMatrix::setConcat(a, b)` without perspective: `a * b`, each sum of two products in doubles (`muladdmul`).
    fn concat(a: &Affine, b: &Affine) -> Affine {
        let mam = |p: f32, q: f32, r: f32, s: f32| (p as f64 * q as f64 + r as f64 * s as f64) as f32;
        Affine {
            sx: mam(a.sx, b.sx, a.kx, b.ky),
            kx: mam(a.sx, b.kx, a.kx, b.sy),
            tx: mam(a.sx, b.tx, a.kx, b.ty) + a.tx,
            ky: mam(a.ky, b.sx, a.sy, b.ky),
            sy: mam(a.ky, b.kx, a.sy, b.sy),
            ty: mam(a.ky, b.tx, a.sy, b.ty) + a.ty,
        }
    }

    /// `SkMatrix::Affine_vpts` for one point.
    fn map(&self, p: Point) -> Point {
        pt(p.x * self.sx + p.y * self.kx + self.tx, p.y * self.sy + p.x * self.ky + self.ty)
    }
}

/// `SkConic::BuildUnitArc`: the arc from the unit vector `start` to `stop` (counter-clockwise when `ccw`) as up to
/// five conics, mapped through `user`; none when the vectors coincide.
pub(crate) fn build_unit_arc(start: Point, stop: Point, ccw: bool, user: &Affine) -> Vec<([Point; 3], f32)> {
    let x = start.x * stop.x + start.y * stop.y;
    let mut y = start.x * stop.y - start.y * stop.x;
    let abs_y = y.abs();
    if abs_y <= NEARLY_ZERO && x > 0.0 && ((y >= 0.0 && !ccw) || (y <= 0.0 && ccw)) {
        return Vec::new();
    }
    if ccw {
        y = -y;
    }
    let quadrant = if y == 0.0 {
        2
    } else if x == 0.0 {
        if y > 0.0 { 1 } else { 3 }
    } else {
        (if y < 0.0 { 2 } else { 0 }) + if (x < 0.0) != (y < 0.0) { 1 } else { 0 }
    };
    const Q: [(f32, f32); 8] = [(1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (-1.0, 1.0), (-1.0, 0.0), (-1.0, -1.0), (0.0, -1.0), (1.0, -1.0)];
    let q = |i: usize| pt(Q[i % 8].0, Q[i % 8].1);
    let mut out: Vec<([Point; 3], f32)> = (0..quadrant).map(|i| ([q(i * 2), q(i * 2 + 1), q(i * 2 + 2)], ROOT2_OVER2)).collect();
    let last_q = q(quadrant * 2);
    let dot = last_q.x * x + last_q.y * y;
    if dot < 1.0 {
        let (ox, oy) = (last_q.x + x, last_q.y + y);
        let cos_half = ((1.0 + dot) / 2.0).sqrt();
        // `SkPoint::setLength(1 / cos)`, in doubles.
        let length = 1.0 / cos_half;
        let dmag = ((ox as f64) * (ox as f64) + (oy as f64) * (oy as f64)).sqrt();
        let dscale = length as f64 / dmag;
        let (ox, oy) = ((ox as f64 * dscale) as f32, (oy as f64 * dscale) as f32);
        let off = if ox.is_finite() && oy.is_finite() && !(ox == 0.0 && oy == 0.0) { pt(ox, oy) } else { pt(0.0, 0.0) };
        // `EqualsWithinTolerance`: only when equal.
        if off != last_q {
            out.push(([last_q, off, pt(x, y)], cos_half));
        }
    }
    let mut m = Affine { sx: start.x, kx: -start.y, tx: 0.0, ky: start.y, sy: start.x, ty: 0.0 };
    if ccw {
        m = Affine::concat(&m, &Affine { sx: 1.0, kx: 0.0, tx: 0.0, ky: 0.0, sy: -1.0, ty: 0.0 });
    }
    let m = Affine::concat(user, &m);
    for (p, _) in &mut out {
        *p = p.map(|v| m.map(v));
    }
    out
}

/// `sk_float_midpoint`: the midpoint in doubles.
fn midpoint(a: f32, b: f32) -> f32 {
    ((a as f64 + b as f64) * 0.5) as f32
}

impl SkPath {
    pub fn new() -> Self {
        Self::default()
    }

    fn inject_move(&mut self) {
        if self.needs_move || self.verbs.is_empty() {
            let p = self.last_move.unwrap_or(pt(0.0, 0.0));
            self.move_to(p.x, p.y);
        }
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.verbs.push(Verb::Move(pt(x, y)));
        self.last_move = Some(pt(x, y));
        self.needs_move = false;
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.inject_move();
        self.verbs.push(Verb::Line(pt(x, y)));
    }

    pub fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.inject_move();
        self.verbs.push(Verb::Quad(pt(x1, y1), pt(x, y)));
    }

    /// `conicTo`: a weight that isn't above 0 is a line to the end, an infinite one lines through the control point,
    /// and a weight of 1 a quad.
    pub fn conic_to(&mut self, x1: f32, y1: f32, x: f32, y: f32, w: f32) {
        if w.is_nan() || w <= 0.0 {
            self.line_to(x, y);
        } else if !w.is_finite() {
            self.line_to(x1, y1);
            self.line_to(x, y);
        } else if w == 1.0 {
            self.quad_to(x1, y1, x, y);
        } else {
            self.inject_move();
            self.verbs.push(Verb::Conic(pt(x1, y1), pt(x, y), w));
        }
    }

    pub fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.inject_move();
        self.verbs.push(Verb::Cubic(pt(x1, y1), pt(x2, y2), pt(x, y)));
    }

    /// `close`: only after a contour with a segment, or a lone move.
    pub fn close(&mut self) {
        if matches!(self.verbs.last(), Some(v) if !matches!(v, Verb::Close)) {
            self.verbs.push(Verb::Close);
        }
        self.needs_move = true;
    }

    /// A path of lines, quads and cubics as Skia would store it.
    pub fn from_path(path: &tiny_skia::Path) -> SkPath {
        let mut p = SkPath::new();
        for seg in path.segments() {
            match seg {
                tiny_skia::PathSegment::MoveTo(a) => p.move_to(a.x, a.y),
                tiny_skia::PathSegment::LineTo(a) => p.line_to(a.x, a.y),
                tiny_skia::PathSegment::QuadTo(c, a) => p.quad_to(c.x, c.y, a.x, a.y),
                tiny_skia::PathSegment::CubicTo(c1, c2, a) => p.cubic_to(c1.x, c1.y, c2.x, c2.y, a.x, a.y),
                tiny_skia::PathSegment::Close => p.close(),
            }
        }
        p
    }

    /// The rectangle's corners from the top left, clockwise (`SkPath_RectPointIterator`).
    fn rect_points(l: f32, t: f32, r: f32, b: f32) -> [Point; 4] {
        [pt(l, t), pt(r, t), pt(r, b), pt(l, b)]
    }

    /// `addRect(rect, kCW, start)` (`SKPath.AddRect` starts at 0).
    pub fn add_rect(&mut self, l: f32, t: f32, r: f32, b: f32, start: usize) {
        self.add_rect_dir(l, t, r, b, false, start);
    }

    /// `addRect(rect, dir, start)`: counter-clockwise when `ccw` (`SkPath_RectPointIterator`).
    pub fn add_rect_dir(&mut self, l: f32, t: f32, r: f32, b: f32, ccw: bool, start: usize) {
        let pts = Self::rect_points(l, t, r, b);
        let step = if ccw { 3 } else { 1 };
        let p = pts[start % 4];
        self.move_to(p.x, p.y);
        for i in 1..4 {
            let p = pts[(start + i * step) % 4];
            self.line_to(p.x, p.y);
        }
        self.close();
    }

    /// `addOval(oval, kCW, start)` (`SKPath.AddOval` starts at 1): four conics of weight √2/2.
    pub fn add_oval(&mut self, l: f32, t: f32, r: f32, b: f32, start: usize) {
        self.add_oval_dir(l, t, r, b, false, start);
    }

    /// `addOval(oval, dir, start)`: the corners' iterator runs one behind the oval's, so it starts one later
    /// counter-clockwise.
    pub fn add_oval_dir(&mut self, l: f32, t: f32, r: f32, b: f32, ccw: bool, start: usize) {
        let (cx, cy) = (midpoint(l, r), midpoint(t, b));
        let oval = [pt(cx, t), pt(r, cy), pt(cx, b), pt(l, cy)];
        let rect = Self::rect_points(l, t, r, b);
        let step = if ccw { 3 } else { 1 };
        let rect_start = start + usize::from(ccw);
        let p = oval[start % 4];
        self.move_to(p.x, p.y);
        for i in 1..=4 {
            let (c, p) = (rect[(rect_start + i * step) % 4], oval[(start + i * step) % 4]);
            self.conic_to(c.x, c.y, p.x, p.y, ROOT2_OVER2);
        }
        self.close();
    }

    /// `addArc(oval, startAngle, sweepAngle)` (`SKPath.AddArc`), angles in degrees: a sweep of a full turn or more
    /// from a multiple of 90 degrees is the oval, in the sweep's direction, else `arcTo` with a forced move.
    pub fn add_arc(&mut self, l: f32, t: f32, r: f32, b: f32, start: f32, sweep: f32) {
        if !(l < r && t < b) || sweep == 0.0 {
            return;
        }
        if sweep >= 360.0 || sweep <= -360.0 {
            let over90 = start / 90.0;
            let over90_i = (over90 + 0.5).floor();
            if (over90 - over90_i).abs() <= NEARLY_ZERO {
                let index = (over90_i + 1.0) % 4.0;
                let index = if index < 0.0 { index + 4.0 } else { index };
                self.add_oval_dir(l, t, r, b, sweep < 0.0, index as usize);
                return;
            }
        }
        self.arc_to(l, t, r, b, start, sweep, true);
    }

    /// `arcTo(oval, startAngle, sweepAngle, forceMoveTo)` (`SKPath.ArcTo`), angles in degrees: the arc as conics of
    /// at most a quarter turn each (`SkConic::BuildUnitArc`), started with a move when forced (or on an empty path),
    /// else a line unless the last point is already there.
    #[allow(clippy::too_many_arguments)]
    pub fn arc_to(&mut self, l: f32, t: f32, r: f32, b: f32, start: f32, sweep: f32, force_move: bool) {
        let (w, h) = (r - l, b - t);
        if w < 0.0 || h < 0.0 {
            return;
        }
        let start = start % 360.0;
        let force_move = force_move || self.verbs.is_empty();
        let add_pt = |path: &mut SkPath, p: Point| {
            if force_move {
                path.move_to(p.x, p.y);
            } else if !path.last_point().is_some_and(|q| (q.x - p.x).abs() <= NEARLY_ZERO && (q.y - p.y).abs() <= NEARLY_ZERO) {
                path.line_to(p.x, p.y);
            }
        };
        // `arc_is_lone_point`.
        if sweep == 0.0 && (start == 0.0 || start == 360.0) {
            add_pt(self, pt(r, midpoint(t, b)));
            return;
        }
        if w == 0.0 && h == 0.0 {
            add_pt(self, pt(r, t));
            return;
        }
        // `angles_to_unit_vectors`.
        let snap = |v: f32| if v.abs() <= 1.0 / 65536.0 { 0.0 } else { v };
        let to_rad = |deg: f32| deg * (std::f32::consts::PI / 180.0);
        let start_rad = to_rad(start);
        let mut stop_rad = to_rad(start + sweep);
        let start_v = pt(snap(start_rad.cos()), snap(start_rad.sin()));
        let mut stop_v = pt(snap(stop_rad.cos()), snap(stop_rad.sin()));
        if start_v == stop_v && sweep.abs() < 360.0 && sweep.abs() > 359.0 {
            let delta = (1.0f32 / 512.0).copysign(sweep);
            while start_v == stop_v {
                stop_rad -= delta;
                stop_v = pt(snap(stop_rad.cos()), snap(stop_rad.sin()));
            }
        }
        let ccw = sweep <= 0.0;
        if start_v == stop_v {
            let end = to_rad(start + sweep);
            add_pt(self, pt(midpoint(l, r) + w / 2.0 * end.cos(), midpoint(t, b) + h / 2.0 * end.sin()));
            return;
        }
        // `build_arc_conics`: the unit arc scaled to the oval and moved to its centre.
        let user = Affine { sx: w * 0.5, kx: 0.0, tx: midpoint(l, r), ky: 0.0, sy: h * 0.5, ty: midpoint(t, b) };
        let conics = build_unit_arc(start_v, stop_v, ccw, &user);
        match conics.first() {
            Some(first) => {
                add_pt(self, first.0[0]);
                for (p, w) in &conics {
                    self.conic_to(p[1].x, p[1].y, p[2].x, p[2].y, *w);
                }
            }
            None => add_pt(self, user.map(stop_v)),
        }
    }

    /// The last point the path stores (`getLastPt`).
    pub(crate) fn last_point(&self) -> Option<Point> {
        self.verbs.iter().rev().find_map(|v| match *v {
            Verb::Move(p) | Verb::Line(p) | Verb::Quad(_, p) | Verb::Conic(_, p, _) | Verb::Cubic(_, _, p) => Some(p),
            Verb::Close => None,
        })
    }

    /// `setLastPt`: the last point the path stores moved to (`x`, `y`), or a move there on a path without points.
    pub(crate) fn set_last_pt(&mut self, x: f32, y: f32) {
        let p = pt(x, y);
        let Some(v) = self.verbs.iter_mut().rev().find(|v| !matches!(v, Verb::Close)) else {
            self.move_to(x, y);
            return;
        };
        match v {
            Verb::Move(q) => {
                // The move a later verb starts from is this point (`fLastMoveToIndex`).
                *q = p;
                self.last_move = Some(p);
            }
            Verb::Line(q) | Verb::Quad(_, q) | Verb::Conic(_, q, _) | Verb::Cubic(_, _, q) => *q = p,
            Verb::Close => unreachable!(),
        }
    }

    /// Whether every coordinate is finite (`SkPath::isFinite`).
    pub fn is_finite(&self) -> bool {
        let ok = |q: &Point| q.x.is_finite() && q.y.is_finite();
        self.verbs.iter().all(|v| match v {
            Verb::Move(p) | Verb::Line(p) => ok(p),
            Verb::Quad(c, p) | Verb::Conic(c, p, _) => ok(c) && ok(p),
            Verb::Cubic(c1, c2, p) => ok(c1) && ok(c2) && ok(p),
            Verb::Close => true,
        })
    }

    /// The points the path stores, in order (`SkPathRef::points`).
    pub(crate) fn points(&self) -> Vec<Point> {
        let mut out = Vec::with_capacity(self.count_points());
        for v in &self.verbs {
            match *v {
                Verb::Move(p) | Verb::Line(p) => out.push(p),
                Verb::Quad(c, p) | Verb::Conic(c, p, _) => out.extend([c, p]),
                Verb::Cubic(c1, c2, p) => out.extend([c1, c2, p]),
                Verb::Close => {}
            }
        }
        out
    }

    /// `isZeroLengthSincePoint`: whether the points from index `start` on are all the first of them.
    pub(crate) fn is_zero_length_since_point(&self, start: usize) -> bool {
        let pts = self.points();
        let Some(rest) = pts.get(start..) else { return true };
        match rest.split_first() {
            Some((first, others)) if !others.is_empty() => others.iter().all(|p| p == first),
            _ => true,
        }
    }

    /// `reversePathTo`: the last contour of `other` walked backwards from its end, each segment to its start, the
    /// contour's last point itself left out (the caller is already there).
    pub(crate) fn reverse_path_to(&mut self, other: &SkPath) {
        let verbs = &other.verbs;
        for i in (0..verbs.len()).rev() {
            // The point the verb starts from: the last point stored before it.
            let start = || {
                verbs[..i].iter().rev().find_map(|v| match *v {
                    Verb::Move(p) | Verb::Line(p) | Verb::Quad(_, p) | Verb::Conic(_, p, _) | Verb::Cubic(_, _, p) => Some(p),
                    Verb::Close => None,
                })
            };
            match verbs[i] {
                Verb::Move(_) => return,
                Verb::Line(_) => {
                    let s = start().unwrap_or_default();
                    self.line_to(s.x, s.y);
                }
                Verb::Quad(c, _) => {
                    let s = start().unwrap_or_default();
                    self.quad_to(c.x, c.y, s.x, s.y);
                }
                Verb::Conic(c, _, w) => {
                    let s = start().unwrap_or_default();
                    self.conic_to(c.x, c.y, s.x, s.y, w);
                }
                Verb::Cubic(c1, c2, _) => {
                    let s = start().unwrap_or_default();
                    self.cubic_to(c2.x, c2.y, c1.x, c1.y, s.x, s.y);
                }
                Verb::Close => {}
            }
        }
    }

    /// `addPath(other)` in `kAppend_AddPathMode` without a matrix: its verbs appended as they are, its last move the
    /// one a later verb starts from.
    pub(crate) fn add_path(&mut self, other: &SkPath) {
        if other.verbs.is_empty() {
            return;
        }
        self.verbs.extend_from_slice(&other.verbs);
        self.last_move = other.last_move;
        self.needs_move = other.needs_move;
    }

    /// `addPoly(pts, close)`: a move to the first point, lines to the rest, and a close when asked.
    pub(crate) fn add_poly(&mut self, pts: &[Point], close: bool) {
        let Some((first, rest)) = pts.split_first() else { return };
        self.move_to(first.x, first.y);
        for p in rest {
            self.line_to(p.x, p.y);
        }
        if close {
            self.close();
        }
    }

    /// `isRect(&rect, &isClosed, &direction)` (`SkPathPriv::IsRectContour` without `allowPartial`): the rectangle
    /// as (left, top, right, bottom), whether it is closed, and whether it runs counter-clockwise.
    pub(crate) fn is_rect(&self) -> Option<([f32; 4], bool, bool)> {
        // Directions: 0x1 set for a horizontal side, 0x2 for one moving right or down.
        let make_dir = |dx: f32, dy: f32| (i32::from(dx != 0.0)) | (i32::from(dx > 0.0 || dy > 0.0) << 1);
        let mut corners = 0usize;
        let mut line_start = pt(0.0, 0.0);
        let mut first_pt: Option<Point> = None;
        let mut last_pt: Option<Point> = None;
        let mut first_corner = pt(0.0, 0.0);
        let mut third_corner = pt(0.0, 0.0);
        let mut directions = [-1i32; 5];
        let mut closed_or_moved = false;
        let mut auto_close = false;
        for v in &self.verbs {
            let (line_end, is_close) = match *v {
                Verb::Close => {
                    auto_close = true;
                    (first_pt?, true)
                }
                Verb::Line(p) => {
                    last_pt = Some(p);
                    (p, false)
                }
                Verb::Quad(..) | Verb::Conic(..) | Verb::Cubic(..) => return None,
                Verb::Move(p) => {
                    if corners == 0 {
                        first_pt = Some(p);
                    } else {
                        let (f, l) = (first_pt?, last_pt?);
                        if (f.x - l.x) != 0.0 && (f.y - l.y) != 0.0 {
                            return None;
                        }
                    }
                    line_start = p;
                    closed_or_moved = true;
                    continue;
                }
            };
            let (dx, dy) = (line_end.x - line_start.x, line_end.y - line_start.y);
            if dx != 0.0 && dy != 0.0 {
                return None;
            }
            if !(dx.is_finite() && dy.is_finite()) {
                return None;
            }
            if line_start == line_end {
                continue;
            }
            let next = make_dir(dx, dy);
            if corners == 0 {
                directions[0] = next;
                corners = 1;
                closed_or_moved = false;
                line_start = line_end;
                continue;
            }
            if closed_or_moved {
                return None;
            }
            if auto_close && next == directions[0] {
                continue;
            }
            closed_or_moved = auto_close;
            if directions[corners - 1] == next {
                if corners == 3 && !is_close {
                    third_corner = line_end;
                }
                line_start = line_end;
                continue;
            }
            directions[corners] = next;
            corners += 1;
            match corners {
                2 => first_corner = line_start,
                3 => {
                    if (directions[0] ^ directions[2]) != 2 {
                        return None;
                    }
                    third_corner = line_end;
                }
                4 => {
                    if (directions[1] ^ directions[3]) != 2 {
                        return None;
                    }
                }
                _ => return None,
            }
            line_start = line_end;
        }
        if !(3..=4).contains(&corners) {
            return None;
        }
        let (f, l) = (first_pt?, last_pt?);
        if (f.x - l.x) != 0.0 && (f.y - l.y) != 0.0 {
            return None;
        }
        // `SkRect::set(p0, p1)`: sorted.
        let (a, b) = (first_corner, third_corner);
        let rect = [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)];
        let ccw = directions[0] != ((directions[1] + 1) & 3);
        Some((rect, auto_close, ccw))
    }

    /// `addCircle(x, y, r, kCW)` (`SKPath.AddCircle`, `SKCanvas.DrawCircle`): the oval from 1, nothing for a radius
    /// that isn't positive.
    pub fn add_circle(&mut self, x: f32, y: f32, r: f32) {
        if r > 0.0 {
            self.add_oval(x - r, y - r, x + r, y + r, 1);
        }
    }

    /// `addRoundRect(rect, rx, ry)` (`SKPath.AddRoundRect`, `SKCanvas.DrawRoundRect`): nothing for a negative radius,
    /// else `SkRRect::setRectXY` then `addRRect(rrect, kCW, 6)`: radii too large for a side are scaled down together,
    /// a zero radius is the rectangle from 3 and radii that fill it the oval from 3.
    pub fn add_round_rect(&mut self, l: f32, t: f32, r: f32, b: f32, rx: f32, ry: f32) {
        self.add_round_rect_dir(l, t, r, b, rx, ry, false);
    }

    /// `addRoundRect(rect, rx, ry, dir)`: as [`SkPath::add_round_rect`], counter-clockwise when `ccw`, from
    /// `addRRect`'s start index for the direction (6 clockwise, 7 counter-clockwise).
    #[allow(clippy::too_many_arguments)]
    pub fn add_round_rect_dir(&mut self, l: f32, t: f32, r: f32, b: f32, rx: f32, ry: f32, ccw: bool) {
        if rx < 0.0 || ry < 0.0 {
            return;
        }
        let (l, t, r, b) = (l.min(r), t.min(b), l.max(r), t.max(b));
        let (w, h) = (r - l, b - t);
        if !(w > 0.0 && h > 0.0) {
            self.add_rect_dir(l, t, r, b, ccw, if ccw { 0 } else { 3 });
            return;
        }
        let (mut xr, mut yr) = if rx.is_finite() && ry.is_finite() { (rx, ry) } else { (0.0, 0.0) };
        if w < xr + xr || h < yr + yr {
            let scale = (w / (xr + xr)).min(h / (yr + yr));
            xr *= scale;
            yr *= scale;
        }
        if xr <= 0.0 || yr <= 0.0 {
            self.add_rect_dir(l, t, r, b, ccw, if ccw { 0 } else { 3 });
            return;
        }
        if xr >= w * 0.5 && yr >= h * 0.5 {
            self.add_oval_dir(l, t, r, b, ccw, 3);
            return;
        }
        // `SkPath_RRectPointIterator` from 6 (7 counter-clockwise) and `SkPath_RectPointIterator` from 3 (0): from
        // either start it begins with a line, then a line and a conic, four times.
        let pts = [
            pt(l + xr, t),
            pt(r - xr, t),
            pt(r, t + yr),
            pt(r, b - yr),
            pt(r - xr, b),
            pt(l + xr, b),
            pt(l, b - yr),
            pt(l, t + yr),
        ];
        let corners = Self::rect_points(l, t, r, b);
        let (mut ri, mut ci, rstep, cstep) = if ccw { (7usize, 0usize, 7, 3) } else { (6usize, 3usize, 1, 1) };
        self.move_to(pts[ri].x, pts[ri].y);
        for _ in 0..4 {
            ri = (ri + rstep) % 8;
            self.line_to(pts[ri].x, pts[ri].y);
            ci = (ci + cstep) % 4;
            ri = (ri + rstep) % 8;
            let (c, p) = (corners[ci], pts[ri]);
            self.conic_to(c.x, c.y, p.x, p.y, ROOT2_OVER2);
        }
        self.close();
    }

    /// The path moved by (`dx`, `dy`) (`SkPath::transform` by a translation).
    pub fn translated(&self, dx: f32, dy: f32) -> SkPath {
        let m = |p: Point| pt(p.x + dx, p.y + dy);
        let verbs = self
            .verbs
            .iter()
            .map(|v| match *v {
                Verb::Move(p) => Verb::Move(m(p)),
                Verb::Line(p) => Verb::Line(m(p)),
                Verb::Quad(c, p) => Verb::Quad(m(c), m(p)),
                Verb::Conic(c, p, w) => Verb::Conic(m(c), m(p), w),
                Verb::Cubic(a, b, p) => Verb::Cubic(m(a), m(b), m(p)),
                Verb::Close => Verb::Close,
            })
            .collect();
        SkPath { verbs, last_move: self.last_move.map(m), needs_move: self.needs_move }
    }

    /// The path through an affine matrix (`SkPath::transform`, as `SkCanvas` maps a path to the device): each point
    /// mapped as `SkMatrix::Affine_vpts` does, `(x * sx + y * kx) + tx`, conic weights kept.
    pub fn transformed(&self, ts: tiny_skia::Transform) -> SkPath {
        if ts.is_identity() {
            return self.clone();
        }
        let m = |p: Point| pt(p.x * ts.sx + p.y * ts.kx + ts.tx, p.y * ts.sy + p.x * ts.ky + ts.ty);
        let verbs = self
            .verbs
            .iter()
            .map(|v| match *v {
                Verb::Move(p) => Verb::Move(m(p)),
                Verb::Line(p) => Verb::Line(m(p)),
                Verb::Quad(c, p) => Verb::Quad(m(c), m(p)),
                Verb::Conic(c, p, w) => Verb::Conic(m(c), m(p), w),
                Verb::Cubic(a, b, p) => Verb::Cubic(m(a), m(b), m(p)),
                Verb::Close => Verb::Close,
            })
            .collect();
        SkPath { verbs, last_move: self.last_move.map(m), needs_move: self.needs_move }
    }

    /// `SkPath::countPoints`: a move's point, a line's end, a quad's and a conic's two and a cubic's three.
    pub fn count_points(&self) -> usize {
        self.verbs
            .iter()
            .map(|v| match v {
                Verb::Move(_) | Verb::Line(_) => 1,
                Verb::Quad(..) | Verb::Conic(..) => 2,
                Verb::Cubic(..) => 3,
                Verb::Close => 0,
            })
            .sum()
    }

    /// The path with each conic as a quad on the same points: what Skia counts and walks for convexity, not what it
    /// fills.
    pub(crate) fn to_hull_path(&self) -> Option<tiny_skia::Path> {
        let mut pb = tiny_skia::PathBuilder::new();
        for v in &self.verbs {
            match *v {
                Verb::Move(p) => pb.move_to(p.x, p.y),
                Verb::Line(p) => pb.line_to(p.x, p.y),
                Verb::Quad(c, p) | Verb::Conic(c, p, _) => pb.quad_to(c.x, c.y, p.x, p.y),
                Verb::Cubic(c1, c2, p) => pb.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
                Verb::Close => pb.close(),
            }
        }
        pb.finish()
    }

    /// The path with its conics as the quads Skia's edge builder makes of them, for [`crate::scan`]; `None` when
    /// it has fewer than two points.
    pub fn to_path(&self) -> Option<tiny_skia::Path> {
        let mut pb = tiny_skia::PathBuilder::new();
        let mut last = pt(0.0, 0.0);
        for v in &self.verbs {
            match *v {
                Verb::Move(p) => {
                    pb.move_to(p.x, p.y);
                    last = p;
                }
                Verb::Line(p) => {
                    pb.line_to(p.x, p.y);
                    last = p;
                }
                Verb::Quad(c, p) => {
                    pb.quad_to(c.x, c.y, p.x, p.y);
                    last = p;
                }
                Verb::Conic(c, p, w) => {
                    for q in conic_to_quads([last, c, p], w) {
                        pb.quad_to(q[1].x, q[1].y, q[2].x, q[2].y);
                    }
                    last = p;
                }
                Verb::Cubic(c1, c2, p) => {
                    pb.cubic_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y);
                    last = p;
                }
                Verb::Close => pb.close(),
            }
        }
        pb.finish()
    }
}

/// `SkConic::kMaxConicToQuadPOW2`.
const MAX_CONIC_TO_QUAD_POW2: u32 = 5;

/// `SkAutoConicToQuads::computeQuads(pts, w, 0.25)`, the quads `SkEdgeBuilder` fills for a conic:
/// `SkConic::computeQuadPOW2` and `chopIntoQuadsPOW2`.
pub fn conic_to_quads(pts: [Point; 3], w: f32) -> Vec<[Point; 3]> {
    const TOL: f32 = 0.25;
    let finite = pts.iter().all(|p| p.x.is_finite() && p.y.is_finite());
    let mut pow2 = 0;
    if finite {
        let a = w - 1.0;
        let k = a / (4.0 * (2.0 + a));
        let x = k * (pts[0].x - 2.0 * pts[1].x + pts[2].x);
        let y = k * (pts[0].y - 2.0 * pts[1].y + pts[2].y);
        let mut error = (x * x + y * y).sqrt();
        while pow2 < MAX_CONIC_TO_QUAD_POW2 {
            if error <= TOL {
                break;
            }
            error *= 0.25;
            pow2 += 1;
        }
    }
    // The points after the start: two a quad.
    let mut out: Vec<Point> = Vec::with_capacity(2 << pow2);
    let mut lines = false;
    if pow2 == MAX_CONIC_TO_QUAD_POW2 {
        // An extreme weight: a first chop that makes a pair of lines is drawn as them.
        let (a, b) = chop(pts, w);
        // `SkPointPriv::EqualsWithinTolerance(p, q)`: the difference can't be normalized, so it is zero or not finite.
        let near = |p: Point, q: Point| {
            let (dx, dy) = (p.x - q.x, p.y - q.y);
            !(dx.is_finite() && dy.is_finite() && (dx != 0.0 || dy != 0.0))
        };
        if near(a.0[1], a.0[2]) && near(b.0[0], b.0[1]) {
            out.extend([a.0[1], a.0[1], a.0[1], b.0[2]]);
            pow2 = 1;
            lines = true;
        }
    }
    if !lines {
        subdivide(pts, w, pow2, &mut out);
    }
    if !out.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        let n = out.len();
        for p in out.iter_mut().take(n - 1) {
            *p = pts[1];
        }
    }
    let mut quads = Vec::with_capacity(out.len() / 2);
    let mut start = pts[0];
    for pair in out.chunks_exact(2) {
        quads.push([start, pair[0], pair[1]]);
        start = pair[1];
    }
    quads
}

/// `SkConic::chop` (m119, not `SK_SUPPORT_LEGACY_CONIC_CHOP`): the halves at t = 1/2, each with the weight
/// `sqrt(1/2 + w/2)`. The terms are scaled before they are added, so the points can round differently from
/// `(p0 + 2 w p1 + p2) / (2 (1 + w))`.
fn chop(p: [Point; 3], w: f32) -> (([Point; 3], f32), ([Point; 3], f32)) {
    let scale = 1.0 / (1.0 + w);
    let ws = w * scale;
    let t0 = (p[0].x * scale, p[0].y * scale);
    let t1 = (p[1].x * ws, p[1].y * ws);
    let t2 = (p[2].x * scale, p[2].y * scale);
    let a = pt(t0.0 + t1.0, t0.1 + t1.1);
    let b = pt(t1.0 + t2.0, t1.1 + t2.1);
    let m = pt(0.5 * t0.0 + t1.0 + 0.5 * t2.0, 0.5 * t0.1 + t1.1 + 0.5 * t2.1);
    let nw = (0.5 + w * 0.5).sqrt();
    (([p[0], a, m], nw), ([m, b, p[2]], nw))
}

/// `(a - b) * (c - b) <= 0`: whether `b` lies between `a` and `c`.
fn between(a: f32, b: f32, c: f32) -> bool {
    (a - b) * (c - b) <= 0.0
}

/// `subdivide` in `SkGeometry.cpp`: chops `level` times, keeping each half's y in order where the conic's was.
fn subdivide(src: [Point; 3], w: f32, level: u32, out: &mut Vec<Point>) {
    if level == 0 {
        out.extend([src[1], src[2]]);
        return;
    }
    let ((mut d0, nw), (mut d1, _)) = chop(src, w);
    let (start_y, end_y) = (src[0].y, src[2].y);
    if between(start_y, src[1].y, end_y) {
        let mid_y = d0[2].y;
        if !between(start_y, mid_y, end_y) {
            let closer = if (mid_y - start_y).abs() < (mid_y - end_y).abs() { start_y } else { end_y };
            d0[2].y = closer;
            d1[0].y = closer;
        }
        if !between(start_y, d0[1].y, d0[2].y) {
            d0[1].y = start_y;
        }
        if !between(d1[0].y, d1[1].y, end_y) {
            d1[1].y = end_y;
        }
    }
    subdivide(d0, nw, level - 1, out);
    subdivide(d1, nw, level - 1, out);
}

#[cfg(test)]
mod arc_tests {
    use super::*;

    #[test]
    fn a_half_circle_arc_is_two_quarter_conics() {
        let mut p = SkPath::new();
        p.add_arc(0.0, 0.0, 20.0, 20.0, 180.0, 180.0);
        assert_eq!(p.verbs.len(), 3);
        assert_eq!(p.verbs[0], Verb::Move(pt(0.0, 10.0)));
        let Verb::Conic(c, e, w) = p.verbs[1] else { panic!("a conic") };
        assert_eq!((c, w), (pt(0.0, 0.0), ROOT2_OVER2));
        assert!((e.x - 10.0).abs() < 1e-4 && e.y.abs() < 1e-4);
        let Verb::Conic(_, e, _) = p.verbs[2] else { panic!("a conic") };
        assert!((e.x - 20.0).abs() < 1e-4 && (e.y - 10.0).abs() < 1e-4);
    }

    #[test]
    fn a_short_arc_is_one_conic_and_a_full_turn_the_oval() {
        let mut p = SkPath::new();
        p.add_arc(0.0, 0.0, 20.0, 20.0, 0.0, 45.0);
        assert_eq!(p.verbs.len(), 2);
        let Verb::Conic(_, _, w) = p.verbs[1] else { panic!("a conic") };
        assert!((w - (22.5f32).to_radians().cos()).abs() < 1e-6);
        let mut full = SkPath::new();
        full.add_arc(0.0, 0.0, 20.0, 20.0, 0.0, 360.0);
        let mut oval = SkPath::new();
        oval.add_oval(0.0, 0.0, 20.0, 20.0, 1);
        assert_eq!(full, oval);
        let mut back = SkPath::new();
        back.add_arc(0.0, 0.0, 20.0, 20.0, 0.0, -360.0);
        let mut ccw = SkPath::new();
        ccw.add_oval_dir(0.0, 0.0, 20.0, 20.0, true, 1);
        assert_eq!(back, ccw);
        // An arc after a point lines to its start unless it is already there.
        let mut p = SkPath::new();
        p.move_to(5.0, 5.0);
        p.arc_to(0.0, 0.0, 20.0, 20.0, 0.0, 90.0, false);
        assert_eq!(p.verbs[1], Verb::Line(pt(20.0, 10.0)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_rect_has_skias_verbs_and_points() {
        let mut p = SkPath::new();
        p.add_round_rect(0.0, 0.0, 40.0, 30.0, 8.0, 8.0);
        // Move, four times a line and a conic, close.
        assert_eq!(p.verbs.len(), 10);
        assert_eq!(p.count_points(), 13);
        assert_eq!(p.verbs[0], Verb::Move(pt(0.0, 22.0)));
        assert_eq!(p.verbs[2], Verb::Conic(pt(0.0, 0.0), pt(8.0, 0.0), ROOT2_OVER2));
        // Radii that fill the rectangle make an oval, and a zero radius the rectangle.
        let mut o = SkPath::new();
        o.add_round_rect(0.0, 0.0, 10.0, 10.0, 20.0, 20.0);
        assert_eq!(o.count_points(), 9);
        let mut r = SkPath::new();
        r.add_round_rect(0.0, 0.0, 10.0, 10.0, 0.0, 0.0);
        assert_eq!(r.count_points(), 4);
    }

    #[test]
    fn odd_weights_follow_skia() {
        // An infinite weight lines through the control point; a huge finite one whose first chop isn't a pair of
        // exactly equal points is still split into 32 quads.
        let mut p = SkPath::new();
        p.move_to(0.0, 0.0);
        p.conic_to(10.0, 10.0, 20.0, 0.0, f32::INFINITY);
        assert_eq!(p.verbs[1..], [Verb::Line(pt(10.0, 10.0)), Verb::Line(pt(20.0, 0.0))]);
        assert_eq!(conic_to_quads([pt(0.0, 0.0), pt(0.0, 1000.0), pt(10.0, 0.0)], 1e5).len(), 32);
        // A flat conic's bounds are its control points', which the quads fall well short of.
        let mut c = SkPath::new();
        c.move_to(0.0, 0.0);
        c.conic_to(5.0, 200.0, 10.0, 0.0, 0.05);
        c.close();
        assert_eq!(c.to_hull_path().unwrap().bounds().height(), 200.0);
        assert!(c.to_path().unwrap().bounds().height() < 20.0);
        assert_eq!(c.translated(3.0, 4.0).verbs[1], Verb::Conic(pt(8.0, 204.0), pt(13.0, 4.0), 0.05));
    }

    #[test]
    fn small_conics_stay_one_quad() {
        // A quarter circle of radius 4 is within a quarter pixel of one quad; one of radius 100 needs eight (an error
        // of 6.07, quartered three times).
        let q = conic_to_quads([pt(4.0, 0.0), pt(4.0, 4.0), pt(0.0, 4.0)], ROOT2_OVER2);
        assert_eq!(q.len(), 1);
        let q = conic_to_quads([pt(100.0, 0.0), pt(100.0, 100.0), pt(0.0, 100.0)], ROOT2_OVER2);
        assert_eq!(q.len(), 8);
        assert_eq!(q[0][0], pt(100.0, 0.0));
        assert_eq!(q[7][2], pt(0.0, 100.0));
    }
}
