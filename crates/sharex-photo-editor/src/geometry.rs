//! Integer and float rectangles and points with the semantics of SkiaSharp's `SKRectI`, `SKRect` and `SKPointI`, which
//! the C# core relies on: a rectangle is empty only when it is all zeros (`IsEmpty => this == Empty`), intersecting
//! rectangles that do not touch gives the empty rectangle, touching ones give a zero-width rectangle, and a union does
//! not skip empty rectangles.

/// An integer point (`SKPointI`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

impl PointI {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// An integer rectangle, left and top inclusive, right and bottom exclusive (`SKRectI`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub const EMPTY: RectI = RectI { left: 0, top: 0, right: 0, bottom: 0 };

    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    /// `SKRectI.Create(x, y, width, height)`.
    pub const fn from_xywh(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { left: x, top: y, right: x + width, bottom: y + height }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    /// `SKRectI.IsEmpty`: true only for the all-zero rectangle, as in SkiaSharp.
    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }

    /// `SKRectI.Intersect`: the overlap, or the empty rectangle when the two do not touch.
    pub fn intersect(&mut self, other: RectI) {
        *self = Self::intersection(*self, other);
    }

    pub fn intersection(a: RectI, b: RectI) -> RectI {
        let touches = a.left <= b.right && a.right >= b.left && a.top <= b.bottom && a.bottom >= b.top;
        if !touches {
            return Self::EMPTY;
        }
        RectI::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
    }

    /// `SKRectI.IntersectsWith`: the two overlap by at least one pixel.
    pub fn intersects_with(&self, other: RectI) -> bool {
        self.left < other.right && self.right > other.left && self.top < other.bottom && self.bottom > other.top
    }

    /// Whether a pixel is inside.
    pub fn contains(&self, p: PointI) -> bool {
        p.x >= self.left && p.x < self.right && p.y >= self.top && p.y < self.bottom
    }

    /// `SKRectI.Union`: the bounding rectangle, empty rectangles included.
    pub fn union(a: RectI, b: RectI) -> RectI {
        RectI::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
    }

    pub fn inflate(&mut self, dx: i32, dy: i32) {
        self.left -= dx;
        self.top -= dy;
        self.right += dx;
        self.bottom += dy;
    }

    pub fn offset(&mut self, dx: i32, dy: i32) {
        self.left += dx;
        self.top += dy;
        self.right += dx;
        self.bottom += dy;
    }

    pub fn to_rect(self) -> Rect {
        Rect::new(self.left as f32, self.top as f32, self.right as f32, self.bottom as f32)
    }
}

/// A float rectangle (`SKRect`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub const EMPTY: Rect = Rect { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };

    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self { left, top, right, bottom }
    }

    pub fn from_xywh(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { left: x, top: y, right: x + width, bottom: y + height }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn mid_x(&self) -> f32 {
        self.left + self.width() / 2.0
    }

    pub fn mid_y(&self) -> f32 {
        self.top + self.height() / 2.0
    }

    /// `SKRect.IsEmpty`: true only for the all-zero rectangle, as in SkiaSharp.
    pub fn is_empty(&self) -> bool {
        *self == Self::EMPTY
    }

    pub fn union(a: Rect, b: Rect) -> Rect {
        Rect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
    }

    /// The corners clockwise from the top-left.
    pub(crate) fn corners(&self) -> [Point; 4] {
        [Point::new(self.left, self.top), Point::new(self.right, self.top), Point::new(self.right, self.bottom), Point::new(self.left, self.bottom)]
    }

    /// The bounds of `points`; the empty rectangle for none.
    pub(crate) fn around(points: impl IntoIterator<Item = Point>) -> Rect {
        points.into_iter().map(|p| Rect::new(p.x, p.y, p.x, p.y)).reduce(Rect::union).unwrap_or(Rect::EMPTY)
    }

    pub fn inflate(&mut self, dx: f32, dy: f32) {
        self.left -= dx;
        self.top -= dy;
        self.right += dx;
        self.bottom += dy;
    }

    pub fn offset(&mut self, dx: f32, dy: f32) {
        self.left += dx;
        self.top += dy;
        self.right += dx;
        self.bottom += dy;
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.left && p.x < self.right && p.y >= self.top && p.y < self.bottom
    }

    /// `SKRectI.Ceiling`: each edge rounded up.
    pub fn ceiling(&self) -> RectI {
        RectI::new(self.left.ceil() as i32, self.top.ceil() as i32, self.right.ceil() as i32, self.bottom.ceil() as i32)
    }

    /// `SKRectI.Round`: each edge rounded half to even, as `MathF.Round` does.
    pub fn round(&self) -> RectI {
        RectI::new(round_i(self.left), round_i(self.top), round_i(self.right), round_i(self.bottom))
    }
}

/// A float point (`SKPoint`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// `SKPoint.Distance`.
    pub fn distance(a: Point, b: Point) -> f32 {
        let (dx, dy) = (a.x - b.x, a.y - b.y);
        (dx * dx + dy * dy).sqrt()
    }

    /// `SKPoint.Length`.
    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        Point::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        Point::new(self.x - o.x, self.y - o.y)
    }
}

/// A float size (`SKSize`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// A 3 x 3 transform (`SKMatrix`), its values in SkiaSharp's order: scale x, skew x, translate x, skew y, scale y,
/// translate y and the three perspective values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub values: [f32; 9],
}

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix { values: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] };

    pub const fn new(values: [f32; 9]) -> Self {
        Self { values }
    }

    pub fn translation(dx: f32, dy: f32) -> Self {
        Self::new([1.0, 0.0, dx, 0.0, 1.0, dy, 0.0, 0.0, 1.0])
    }

    pub fn scale(sx: f32, sy: f32) -> Self {
        Self::new([sx, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 1.0])
    }

    /// `SKMatrix.CreateRotationDegrees`: SkiaSharp computes the sine and cosine in doubles of the float radians.
    pub fn rotation_degrees(degrees: f32) -> Self {
        if degrees == 0.0 {
            return Self::IDENTITY;
        }
        let radians = degrees * (std::f64::consts::PI / 180.0) as f32;
        let (sin, cos) = ((radians as f64).sin() as f32, (radians as f64).cos() as f32);
        Self::new([cos, -sin, 0.0, sin, cos, 0.0, 0.0, 0.0, 1.0])
    }

    /// `SKMatrix.CreateRotationDegrees(degrees, px, py)`: a rotation about `(px, py)`, its translation as Skia's
    /// `setSinCos` makes it.
    pub fn rotation_degrees_about(degrees: f32, px: f32, py: f32) -> Self {
        if degrees == 0.0 {
            return Self::IDENTITY;
        }
        let radians = degrees * (std::f64::consts::PI / 180.0) as f32;
        let (sin, cos) = ((radians as f64).sin() as f32, (radians as f64).cos() as f32);
        let one_minus_cos = 1.0 - cos;
        Self::new([cos, -sin, sin * py + one_minus_cos * px, sin, cos, -sin * px + one_minus_cos * py, 0.0, 0.0, 1.0])
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    pub(crate) fn has_perspective(&self) -> bool {
        let v = &self.values;
        v[6] != 0.0 || v[7] != 0.0 || v[8] != 1.0
    }

    /// `a * b`: `b` first, then `a` (`SKMatrix.Concat`), with the precision of each of Skia's `setConcat` branches:
    /// floats for scale and translate only and for perspective, two products in doubles for other affine matrices.
    pub fn concat(a: &Matrix, b: &Matrix) -> Matrix {
        if a.is_identity() {
            return *b;
        }
        if b.is_identity() {
            return *a;
        }
        let (a, b) = (&a.values, &b.values);
        let scale_translate = |m: &[f32; 9]| m[1] == 0.0 && m[3] == 0.0 && m[6] == 0.0 && m[7] == 0.0 && m[8] == 1.0;
        if scale_translate(a) && scale_translate(b) {
            return Matrix::new([a[0] * b[0], 0.0, a[0] * b[2] + a[2], 0.0, a[4] * b[4], a[4] * b[5] + a[5], 0.0, 0.0, 1.0]);
        }
        let perspective = |m: &[f32; 9]| m[6] != 0.0 || m[7] != 0.0 || m[8] != 1.0;
        if perspective(a) || perspective(b) {
            let mut out = [0f32; 9];
            for row in 0..3 {
                for col in 0..3 {
                    out[row * 3 + col] = a[row * 3] * b[col] + a[row * 3 + 1] * b[3 + col] + a[row * 3 + 2] * b[6 + col];
                }
            }
            return Matrix::new(out);
        }
        let muladdmul = |w: f32, x: f32, y: f32, z: f32| (w as f64 * x as f64 + y as f64 * z as f64) as f32;
        Matrix::new([
            muladdmul(a[0], b[0], a[1], b[3]),
            muladdmul(a[0], b[1], a[1], b[4]),
            muladdmul(a[0], b[2], a[1], b[5]) + a[2],
            muladdmul(a[3], b[0], a[4], b[3]),
            muladdmul(a[3], b[1], a[4], b[4]),
            muladdmul(a[3], b[2], a[4], b[5]) + a[5],
            0.0,
            0.0,
            1.0,
        ])
    }

    /// This transform followed by `other` (`PostConcat`).
    pub fn post_concat(&self, other: &Matrix) -> Matrix {
        Matrix::concat(other, self)
    }

    /// `MapPoint`.
    pub fn map_point(&self, p: Point) -> Point {
        let v = &self.values;
        let x = v[0] * p.x + v[1] * p.y + v[2];
        let y = v[3] * p.x + v[4] * p.y + v[5];
        if !self.has_perspective() {
            return Point::new(x, y);
        }
        let w = v[6] * p.x + v[7] * p.y + v[8];
        let w = if w != 0.0 { 1.0 / w } else { w };
        Point::new(x * w, y * w)
    }

    /// `MapRect`: the bounds of the mapped corners. With perspective, Skia maps the rectangle as a path clipped in
    /// front of the horizon (`SkApplyPerspectiveClip::kYes`), so the bounds are those of the visible part (empty
    /// when none is).
    pub fn map_rect(&self, r: Rect) -> Rect {
        let corners = r.corners();
        if self.has_perspective() {
            return Rect::around(self.perspective_clip(&corners).into_iter().map(|p| self.map_point(p)));
        }
        Rect::around(corners.map(|p| self.map_point(p)))
    }

    /// `TryInvert`, with Skia's arithmetic (`SkMatrix::invertNonIdentity`): float reciprocals for scale and
    /// translate, the determinant and cross products in doubles otherwise. `None` when the matrix is singular.
    pub fn try_invert(&self) -> Option<Matrix> {
        if self.is_identity() {
            return Some(*self);
        }
        let m = &self.values;
        let finite = |out: [f32; 9]| out.iter().all(|v| v.is_finite()).then_some(Matrix::new(out));
        if m[1] == 0.0 && m[3] == 0.0 && !self.has_perspective() {
            if m[0] == 1.0 && m[4] == 1.0 {
                return Some(Matrix::translation(-m[2], -m[5]));
            }
            let (ix, iy) = (1.0 / m[0], 1.0 / m[4]);
            return finite([ix, 0.0, -m[2] * ix, 0.0, iy, -m[5] * iy, 0.0, 0.0, 1.0]);
        }
        let d = |i: usize| m[i] as f64;
        let dcross = |a: f64, b: f64, c: f64, e: f64| a * b - c * e;
        let persp = self.has_perspective();
        let det = if persp {
            d(0) * dcross(d(4), d(8), d(5), d(7)) + d(1) * dcross(d(5), d(6), d(3), d(8)) + d(2) * dcross(d(3), d(7), d(4), d(6))
        } else {
            dcross(d(0), d(4), d(1), d(3))
        };
        const NEARLY_ZERO: f32 = 1.0 / 4096.0;
        if (det as f32).abs() <= NEARLY_ZERO * NEARLY_ZERO * NEARLY_ZERO {
            return None;
        }
        let inv = 1.0 / det;
        if persp {
            // `scross_dscale`: the cross product in floats, scaled in doubles.
            let s = |a: usize, b: usize, c: usize, e: usize| ((m[a] * m[b] - m[c] * m[e]) as f64 * inv) as f32;
            return finite([s(4, 8, 5, 7), s(2, 7, 1, 8), s(1, 5, 2, 4), s(5, 6, 3, 8), s(0, 8, 2, 6), s(2, 3, 0, 5), s(3, 7, 4, 6), s(1, 6, 0, 7), s(0, 4, 1, 3)]);
        }
        let dd = |a: usize, b: usize, c: usize, e: usize| (dcross(d(a), d(b), d(c), d(e)) * inv) as f32;
        finite([(d(4) * inv) as f32, (-d(1) * inv) as f32, dd(1, 5, 4, 2), (-d(3) * inv) as f32, (d(0) * inv) as f32, dd(3, 2, 0, 5), 0.0, 0.0, 1.0])
    }

    /// Skia clips perspective geometry this far in front of the horizon (`kW0PlaneDistance`).
    pub(crate) const W0_PLANE: f32 = 1.0 / 16384.0;

    /// The part of a polygon (in source space) in front of the perspective horizon, as `SkPathPriv::PerspectiveClip`
    /// cuts it: each edge crossing the plane where the matrix's divisor is `W0_PLANE` is split there.
    pub(crate) fn perspective_clip(&self, poly: &[Point]) -> Vec<Point> {
        let v = &self.values;
        // `SkHalfPlane`: with no perspective in x or y every point is in front, whatever the last value.
        if v[6] == 0.0 && v[7] == 0.0 {
            return poly.to_vec();
        }
        let w = |p: Point| v[6] * p.x + v[7] * p.y + v[8];
        let mut out = Vec::with_capacity(poly.len() + 2);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (wa, wb) = (w(a), w(b));
            if wa > Self::W0_PLANE {
                out.push(a);
            }
            if (wa > Self::W0_PLANE) != (wb > Self::W0_PLANE) {
                let t = (Self::W0_PLANE - wa) / (wb - wa);
                out.push(Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
            }
        }
        out
    }

    /// The affine part as tiny-skia's transform; `None` with perspective.
    pub fn to_transform(&self) -> Option<tiny_skia::Transform> {
        if self.has_perspective() {
            return None;
        }
        let v = &self.values;
        Some(tiny_skia::Transform::from_row(v[0], v[3], v[1], v[4], v[2], v[5]))
    }
}

/// `MathF.Round` (half to even) as an integer.
pub fn round_i(v: f32) -> i32 {
    v.round_ties_even() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_semantics_match_skiasharp() {
        // Checked against SkiaSharp 3.119.4.
        assert!(!RectI::new(5, 5, 5, 10).is_empty());
        let mut touch = RectI::new(0, 0, 4, 4);
        touch.intersect(RectI::new(4, 0, 8, 4));
        assert_eq!(touch, RectI::new(4, 0, 4, 4));
        let mut apart = RectI::new(0, 0, 4, 4);
        apart.intersect(RectI::new(6, 0, 8, 4));
        assert!(apart.is_empty());
        assert_eq!(RectI::union(RectI::EMPTY, RectI::new(2, 2, 4, 4)), RectI::new(0, 0, 4, 4));
        assert!(!RectI::new(0, 0, 4, 4).intersects_with(RectI::new(4, 0, 8, 4)));
    }
}
