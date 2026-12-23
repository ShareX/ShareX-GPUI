//! Skia's path construction, as far as the shape tools use it (`SKPath.AddRect`, `AddRoundRect`, `AddOval`,
//! `AddPoly`, `AddPath`, `Transform`, `ParseSvgPathData` with `arcTo`), kept as Skia's verbs (with conics) so the
//! anchors `VectorPath.FromSKPath` makes from them match C#'s.

use crate::geometry::{Matrix, Point, Rect};
use crate::vector::{FillType, PathAnchor, SubPath, VectorPath};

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

/// `SK_ScalarRoot2Over2`.
const ROOT2_OVER2: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// A path as Skia builds it (`SkPath`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkPath {
    pub verbs: Vec<Verb>,
    last_move: Point,
    last: Point,
    /// A verb after `close` starts at the last move point (`injectMoveToIfNeeded`).
    needs_move: bool,
}

/// `SkScalarSinSnapToZero` and `SkScalarCosSnapToZero`: a value within 1/4096 of zero becomes zero.
fn snap(v: f32) -> f32 {
    if v.abs() <= 1.0 / 4096.0 { 0.0 } else { v }
}

/// `SkMatrix::setRotate(degrees)`: float sine and cosine, each snapped to zero within 1/4096 (SkiaSharp's
/// `CreateRotationDegrees`, `Matrix::rotation_degrees`, works in doubles and doesn't snap).
fn sk_rotation(degrees: f32) -> Matrix {
    let radians = degrees * (std::f32::consts::PI / 180.0);
    let (sin, cos) = (snap(radians.sin()), snap(radians.cos()));
    Matrix::new([cos, -sin, 0.0, sin, cos, 0.0, 0.0, 0.0, 1.0])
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
            let p = if self.verbs.is_empty() { Point::default() } else { self.last_move };
            self.move_to(p);
        }
    }

    pub fn move_to(&mut self, p: Point) {
        self.verbs.push(Verb::Move(p));
        self.last_move = p;
        self.last = p;
        self.needs_move = false;
    }

    pub fn line_to(&mut self, p: Point) {
        self.inject_move();
        self.verbs.push(Verb::Line(p));
        self.last = p;
    }

    pub fn quad_to(&mut self, c: Point, p: Point) {
        self.inject_move();
        self.verbs.push(Verb::Quad(c, p));
        self.last = p;
    }

    /// `conicTo`: a weight of 1 is a quad, one that isn't positive a line, an infinite one two lines through the
    /// control point.
    pub fn conic_to(&mut self, c: Point, p: Point, w: f32) {
        if w.is_nan() || w <= 0.0 {
            self.line_to(p);
        } else if !w.is_finite() {
            self.line_to(c);
            self.line_to(p);
        } else if w == 1.0 {
            self.quad_to(c, p);
        } else {
            self.inject_move();
            self.verbs.push(Verb::Conic(c, p, w));
            self.last = p;
        }
    }

    pub fn cubic_to(&mut self, c0: Point, c1: Point, p: Point) {
        self.inject_move();
        self.verbs.push(Verb::Cubic(c0, c1, p));
        self.last = p;
    }

    /// `close`: after a segment or a lone move; a second close is dropped.
    pub fn close(&mut self) {
        if self.verbs.last().is_some_and(|last| *last != Verb::Close) {
            self.verbs.push(Verb::Close);
        }
        self.needs_move = true;
        self.last = self.last_move;
    }

    fn set_last(&mut self, p: Point) {
        match self.verbs.last_mut() {
            Some(Verb::Move(q) | Verb::Line(q) | Verb::Quad(_, q) | Verb::Conic(_, q, _) | Verb::Cubic(_, _, q)) => *q = p,
            _ => self.move_to(p),
        }
        self.last = p;
    }

    /// The rectangle's corners clockwise from the top-left, as `SkPath_RectPointIterator` gives them.
    fn rect_points(r: Rect) -> [Point; 4] {
        [Point::new(r.left, r.top), Point::new(r.right, r.top), Point::new(r.right, r.bottom), Point::new(r.left, r.bottom)]
    }

    /// `addRect(rect, kCW, start)`.
    pub fn add_rect(&mut self, r: Rect, start: usize) {
        let pts = Self::rect_points(r);
        self.move_to(pts[start % 4]);
        for i in 1..4 {
            self.line_to(pts[(start + i) % 4]);
        }
        self.close();
    }

    /// `addOval(oval, kCW, start)` (SkiaSharp's `AddOval` starts at 1): four conics of weight √2/2.
    pub fn add_oval(&mut self, r: Rect, start: usize) {
        let (cx, cy) = (midpoint(r.left, r.right), midpoint(r.top, r.bottom));
        let oval = [Point::new(cx, r.top), Point::new(r.right, cy), Point::new(cx, r.bottom), Point::new(r.left, cy)];
        let rect = Self::rect_points(r);
        self.move_to(oval[start % 4]);
        for i in 1..=4 {
            self.conic_to(rect[(start + i) % 4], oval[(start + i) % 4], ROOT2_OVER2);
        }
        self.close();
    }

    /// `addRoundRect(rect, rx, ry)`: nothing for a negative radius, else `SkRRect::setRectXY` then
    /// `addRRect(rrect, kCW, 6)` (a zero radius is the rectangle from 3).
    pub fn add_round_rect(&mut self, rect: Rect, rx: f32, ry: f32) {
        if rx < 0.0 || ry < 0.0 {
            return;
        }
        let r = Rect::new(rect.left.min(rect.right), rect.top.min(rect.bottom), rect.left.max(rect.right), rect.top.max(rect.bottom));
        let (w, h) = (r.width(), r.height());
        // An empty rectangle is drawn as its (degenerate) rectangle from (6 + 1) / 2.
        if !(w > 0.0 && h > 0.0) {
            self.add_rect(r, 3);
            return;
        }
        let (mut xr, mut yr) = if rx.is_finite() && ry.is_finite() { (rx, ry) } else { (0.0, 0.0) };
        if w < xr + xr || h < yr + yr {
            let scale = (w / (xr + xr)).min(h / (yr + yr));
            xr *= scale;
            yr *= scale;
        }
        if xr <= 0.0 || yr <= 0.0 {
            self.add_rect(r, 3);
            return;
        }
        if xr >= w * 0.5 && yr >= h * 0.5 {
            // An oval: `addOval(bounds, kCW, 6 / 2)`.
            self.add_oval(r, 3);
            return;
        }
        // `SkPath_RRectPointIterator` from 6, `SkPath_RectPointIterator` from 6 / 2. Clockwise from an even index it
        // starts with a line (`startsWithConic` is `(6 & 1) == (dir == kCW)`): line, conic, four times.
        let pts = [
            Point::new(r.left + xr, r.top),
            Point::new(r.right - xr, r.top),
            Point::new(r.right, r.top + yr),
            Point::new(r.right, r.bottom - yr),
            Point::new(r.right - xr, r.bottom),
            Point::new(r.left + xr, r.bottom),
            Point::new(r.left, r.bottom - yr),
            Point::new(r.left, r.top + yr),
        ];
        let corners = Self::rect_points(r);
        let (mut ri, mut ci) = (6usize, 3usize);
        self.move_to(pts[ri]);
        for _ in 0..4 {
            ri = (ri + 1) % 8;
            self.line_to(pts[ri]);
            ci = (ci + 1) % 4;
            ri = (ri + 1) % 8;
            self.conic_to(corners[ci], pts[ri], ROOT2_OVER2);
        }
        self.close();
    }

    /// `AddPoly(points, close)`.
    pub fn add_poly(&mut self, pts: &[Point], close: bool) {
        let Some(&first) = pts.first() else { return };
        self.move_to(first);
        for &p in &pts[1..] {
            self.line_to(p);
        }
        if close {
            self.close();
        }
    }

    /// `AddPath(other)` (append).
    pub fn add_path(&mut self, other: &SkPath) {
        for v in &other.verbs {
            match *v {
                Verb::Move(p) => self.move_to(p),
                Verb::Line(p) => self.line_to(p),
                Verb::Quad(c, p) => self.quad_to(c, p),
                Verb::Conic(c, p, w) => self.conic_to(c, p, w),
                Verb::Cubic(a, b, p) => self.cubic_to(a, b, p),
                Verb::Close => self.close(),
            }
        }
    }

    /// `Transform` by an affine matrix: every point mapped, weights kept.
    pub fn transform(&mut self, m: &Matrix) {
        for v in &mut self.verbs {
            match v {
                Verb::Move(p) | Verb::Line(p) => *p = m.map_point(*p),
                Verb::Quad(c, p) | Verb::Conic(c, p, _) => {
                    *c = m.map_point(*c);
                    *p = m.map_point(*p);
                }
                Verb::Cubic(a, b, p) => {
                    *a = m.map_point(*a);
                    *b = m.map_point(*b);
                    *p = m.map_point(*p);
                }
                Verb::Close => {}
            }
        }
        self.last_move = m.map_point(self.last_move);
        self.last = m.map_point(self.last);
    }

    /// `Bounds`: the bounds of every point, control points included.
    pub fn bounds(&self) -> Rect {
        let mut pts = Vec::new();
        for v in &self.verbs {
            match *v {
                Verb::Move(p) | Verb::Line(p) => pts.push(p),
                Verb::Quad(c, p) | Verb::Conic(c, p, _) => pts.extend([c, p]),
                Verb::Cubic(a, b, p) => pts.extend([a, b, p]),
                Verb::Close => {}
            }
        }
        Rect::around(pts)
    }

    /// `arcTo(rx, ry, angle, largeArc, sweep, x, y)`, SVG's elliptical arc, as Skia splits it into conics.
    pub fn arc_to(&mut self, rx: f32, ry: f32, angle: f32, large_arc: bool, ccw: bool, end: Point) {
        self.inject_move();
        let start = self.last;
        if rx == 0.0 || ry == 0.0 || start == end {
            self.line_to(end);
            return;
        }
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        let mid = Point::new((start.x - end.x) * 0.5, (start.y - end.y) * 0.5);
        let transformed = sk_rotation(-angle).map_point(mid);
        let (sq_rx, sq_ry) = (rx * rx, ry * ry);
        let (sq_x, sq_y) = (transformed.x * transformed.x, transformed.y * transformed.y);
        let mut radii_scale = sq_x / sq_rx + sq_y / sq_ry;
        if radii_scale > 1.0 {
            radii_scale = radii_scale.sqrt();
            rx *= radii_scale;
            ry *= radii_scale;
        }
        // setScale(1 / rx, 1 / ry) then preRotate(-angle): scale applied after the rotation.
        let to_unit = Matrix::concat(&Matrix::scale(1.0 / rx, 1.0 / ry), &sk_rotation(-angle));
        let mut u0 = to_unit.map_point(start);
        let mut u1 = to_unit.map_point(end);
        let mut delta = u1 - u0;
        let d = delta.x * delta.x + delta.y * delta.y;
        let mut scale_factor = (1.0 / d - 0.25).max(0.0).sqrt();
        if ccw != large_arc {
            scale_factor = -scale_factor;
        }
        delta = Point::new(delta.x * scale_factor, delta.y * scale_factor);
        let mut center = Point::new((u0.x + u1.x) * 0.5, (u0.y + u1.y) * 0.5);
        center = Point::new(center.x - delta.y, center.y + delta.x);
        u0 = u0 - center;
        u1 = u1 - center;
        let theta1 = u0.y.atan2(u0.x);
        let theta2 = u1.y.atan2(u1.x);
        let mut theta_arc = theta2 - theta1;
        let pi = std::f32::consts::PI;
        if theta_arc < 0.0 && !ccw {
            theta_arc += pi * 2.0;
        } else if theta_arc > 0.0 && ccw {
            theta_arc -= pi * 2.0;
        }
        if theta_arc.abs() < pi / (1000.0 * 1000.0) {
            self.line_to(end);
            return;
        }
        // setRotate(angle) then preScale(rx, ry).
        let from_unit = Matrix::concat(&sk_rotation(angle), &Matrix::scale(rx, ry));
        let segments = (theta_arc / (2.0 * pi / 3.0)).abs().ceil() as i32;
        let theta_width = theta_arc / segments as f32;
        let t = (0.5 * theta_width).tan();
        if !t.is_finite() {
            return;
        }
        let mut start_theta = theta1;
        let w = (0.5 + theta_width.cos() * 0.5).sqrt();
        let is_integer = |v: f32| v == v.floor();
        let expect_integers = (pi / 2.0 - theta_width.abs()).abs() <= 1.0 / 4096.0
            && is_integer(rx)
            && is_integer(ry)
            && is_integer(end.x)
            && is_integer(end.y);
        for _ in 0..segments {
            let end_theta = start_theta + theta_width;
            let (sin_end, cos_end) = (snap(end_theta.sin()), snap(end_theta.cos()));
            let p1 = Point::new(cos_end + center.x, sin_end + center.y);
            let p0 = Point::new(p1.x + t * sin_end, p1.y - t * cos_end);
            let mut mapped = [from_unit.map_point(p0), from_unit.map_point(p1)];
            if expect_integers {
                for p in &mut mapped {
                    // `SkScalarRoundToScalar`: floor(x + 0.5).
                    *p = Point::new((p.x + 0.5).floor(), (p.y + 0.5).floor());
                }
            }
            self.conic_to(mapped[0], mapped[1], w);
            start_theta = end_theta;
        }
        self.set_last(end);
    }

    /// `SKPath.ParseSvgPathData` (`SkParsePath::FromSVGString`): `None` for data it can't read.
    pub fn parse_svg(data: &str) -> Option<SkPath> {
        let mut parser = SvgParser { s: data.as_bytes(), i: 0 };
        let mut path = SkPath::new();
        let (mut first, mut c, mut lastc) = (Point::default(), Point::default(), Point::default());
        let mut op = 0u8;
        let mut previous = 0u8;
        loop {
            parser.skip_ws();
            let Some(&ch) = parser.s.get(parser.i) else { break };
            let mut relative = op.is_ascii_lowercase();
            if ch.is_ascii_digit() || ch == b'-' || ch == b'+' || ch == b'.' {
                if op == 0 || op.eq_ignore_ascii_case(&b'Z') {
                    return None;
                }
            } else if ch == b',' {
                parser.skip_sep();
            } else {
                op = ch;
                relative = op.is_ascii_lowercase();
                parser.i += 1;
                parser.skip_sep();
            }
            let points = |parser: &mut SvgParser, n: usize, c: Point| -> Option<Vec<Point>> {
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    let x = parser.scalar()?;
                    let y = parser.scalar()?;
                    pts.push(if relative { Point::new(x + c.x, y + c.y) } else { Point::new(x, y) });
                }
                Some(pts)
            };
            let upper = op.to_ascii_uppercase();
            match upper {
                b'M' => {
                    let p = points(&mut parser, 1, c)?;
                    path.move_to(p[0]);
                    previous = 0;
                    op = if relative { b'l' } else { b'L' };
                    c = p[0];
                }
                b'L' => {
                    let p = points(&mut parser, 1, c)?;
                    path.line_to(p[0]);
                    c = p[0];
                }
                b'H' => {
                    let x = parser.scalar()? + if relative { c.x } else { 0.0 };
                    path.line_to(Point::new(x, c.y));
                    c.x = x;
                }
                b'V' => {
                    let y = parser.scalar()? + if relative { c.y } else { 0.0 };
                    path.line_to(Point::new(c.x, y));
                    c.y = y;
                }
                b'C' | b'S' => {
                    let (p0, p1, p2) = if upper == b'C' {
                        let p = points(&mut parser, 3, c)?;
                        (p[0], p[1], p[2])
                    } else {
                        let p = points(&mut parser, 2, c)?;
                        let mut p0 = c;
                        if previous == b'C' || previous == b'S' {
                            p0 = Point::new(p0.x - (lastc.x - c.x), p0.y - (lastc.y - c.y));
                        }
                        (p0, p[0], p[1])
                    };
                    path.cubic_to(p0, p1, p2);
                    lastc = p1;
                    c = p2;
                }
                b'Q' | b'T' => {
                    let (p0, p1) = if upper == b'Q' {
                        let p = points(&mut parser, 2, c)?;
                        (p[0], p[1])
                    } else {
                        let p = points(&mut parser, 1, c)?;
                        let mut p0 = c;
                        if previous == b'Q' || previous == b'T' {
                            p0 = Point::new(p0.x - (lastc.x - c.x), p0.y - (lastc.y - c.y));
                        }
                        (p0, p[0])
                    };
                    path.quad_to(p0, p1);
                    lastc = p0;
                    c = p1;
                }
                b'A' => {
                    let rx = parser.scalar()?;
                    let ry = parser.scalar()?;
                    let angle = parser.scalar()?;
                    let large = parser.flag()?;
                    let sweep = parser.flag()?;
                    let x = parser.scalar()?;
                    let y = parser.scalar()?;
                    let end = if relative { Point::new(x + c.x, y + c.y) } else { Point::new(x, y) };
                    path.arc_to(rx, ry, angle, large, !sweep, end);
                    c = path.last;
                }
                b'Z' => {
                    path.close();
                    c = first;
                }
                _ => return None,
            }
            if previous == 0 {
                first = c;
            }
            previous = upper;
        }
        Some(path)
    }

    /// `VectorPath.FromSKPath`: corners for lines, a quadratic's and a conic's cubic (k = 4/3 · w / (1 + w)), a
    /// closing anchor on the first one merged into it.
    pub fn to_vector_path(&self, fill_type: FillType) -> VectorPath {
        let mut result = VectorPath { sub_paths: Vec::new(), fill_type };
        let mut current: Option<usize> = None;
        let mut last = Point::default();
        let start = |result: &mut VectorPath, current: &mut Option<usize>, last: Point| -> usize {
            *current.get_or_insert_with(|| {
                result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(last)], false));
                result.sub_paths.len() - 1
            })
        };
        for v in &self.verbs {
            match *v {
                Verb::Move(p) => {
                    result.sub_paths.push(SubPath::new(vec![PathAnchor::corner(p)], false));
                    current = Some(result.sub_paths.len() - 1);
                    last = p;
                }
                Verb::Line(p) => {
                    let c = start(&mut result, &mut current, last);
                    result.sub_paths[c].anchors.push(PathAnchor::corner(p));
                    last = p;
                }
                Verb::Quad(q, p) | Verb::Conic(q, p, _) => {
                    // C# writes a quadratic's as `(q - p) * 2 / 3f` and a conic's as `(q - p) * k`.
                    let scaled = |d: f32| match *v {
                        Verb::Conic(_, _, w) => d * (4.0 / 3.0 * w / (1.0 + w)),
                        _ => d * 2.0 / 3.0,
                    };
                    let c = start(&mut result, &mut current, last);
                    let c0 = last + Point::new(scaled(q.x - last.x), scaled(q.y - last.y));
                    let c1 = p + Point::new(scaled(q.x - p.x), scaled(q.y - p.y));
                    result.sub_paths[c].anchors.last_mut().unwrap().out = c0;
                    result.sub_paths[c].anchors.push(PathAnchor::new(p, c1, p, false));
                    last = p;
                }
                Verb::Cubic(a, b, p) => {
                    let c = start(&mut result, &mut current, last);
                    result.sub_paths[c].anchors.last_mut().unwrap().out = a;
                    result.sub_paths[c].anchors.push(PathAnchor::new(p, b, p, false));
                    last = p;
                }
                Verb::Close => {
                    if let Some(c) = current.take() {
                        let sub = &mut result.sub_paths[c];
                        sub.closed = true;
                        let n = sub.anchors.len();
                        if n > 1 && Point::distance(sub.anchors[0].point, sub.anchors[n - 1].point) < 0.01 {
                            sub.anchors[0].r#in = sub.anchors[n - 1].r#in;
                            sub.anchors.pop();
                        }
                    }
                }
            }
        }
        result.sub_paths.retain(|s| !s.anchors.is_empty());
        result
    }
}

struct SvgParser<'a> {
    s: &'a [u8],
    i: usize,
}

impl SvgParser<'_> {
    fn skip_ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn skip_sep(&mut self) {
        while self.s.get(self.i).is_some_and(|&c| c.is_ascii_whitespace() || c == b',') {
            self.i += 1;
        }
    }

    /// `SkParse::FindScalar` after separators: a decimal number with an optional exponent.
    fn scalar(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.i;
        let s = self.s;
        let mut j = self.i;
        if j < s.len() && (s[j] == b'-' || s[j] == b'+') {
            j += 1;
        }
        let digits_start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j < s.len() && s[j] == b'.' {
            j += 1;
            while j < s.len() && s[j].is_ascii_digit() {
                j += 1;
            }
        }
        if j == digits_start || (j == digits_start + 1 && s[digits_start] == b'.') {
            return None;
        }
        if j < s.len() && (s[j] == b'e' || s[j] == b'E') {
            let mut k = j + 1;
            if k < s.len() && (s[k] == b'-' || s[k] == b'+') {
                k += 1;
            }
            if k < s.len() && s[k].is_ascii_digit() {
                while k < s.len() && s[k].is_ascii_digit() {
                    k += 1;
                }
                j = k;
            }
        }
        self.i = j;
        std::str::from_utf8(&s[start..j]).ok()?.parse::<f64>().ok().map(|v| v as f32)
    }

    /// An arc flag: `0` or `1`.
    fn flag(&mut self) -> Option<bool> {
        self.skip_sep();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}
