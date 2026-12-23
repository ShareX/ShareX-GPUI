//! What Skia's scan converter asks of a path: whether it is convex (`SkPath::computeConvexity`) and whether it is a
//! rectangle (`SkPathPriv::IsRectContour`).

use super::Verb as PathVerb;
use crate::sk_path::SkPath;
use tiny_skia::{Path, Point, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dir {
    Unknown,
    Left,
    Right,
    Straight,
    Backwards,
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FirstDirection {
    Unknown,
    Cw,
    Ccw,
}

/// `Convexicator`, for one contour.
struct Convexicator {
    first_pt: Point,
    first_vec: Point,
    last_pt: Point,
    last_vec: Point,
    expected: Dir,
    first_direction: FirstDirection,
    reversals: i32,
    finite: bool,
}

fn sub(a: Point, b: Point) -> Point {
    Point::from_xy(a.x - b.x, a.y - b.y)
}

impl Convexicator {
    fn new() -> Self {
        Convexicator {
            first_pt: Point::zero(),
            first_vec: Point::zero(),
            last_pt: Point::zero(),
            last_vec: Point::zero(),
            expected: Dir::Invalid,
            first_direction: FirstDirection::Unknown,
            reversals: 0,
            finite: true,
        }
    }

    fn set_move_pt(&mut self, p: Point) {
        self.first_pt = p;
        self.last_pt = p;
        self.expected = Dir::Invalid;
    }

    fn add_pt(&mut self, p: Point) -> bool {
        if self.last_pt == p {
            return true;
        }
        if self.first_pt == self.last_pt && self.expected == Dir::Invalid {
            self.last_vec = sub(p, self.last_pt);
            self.first_vec = self.last_vec;
        } else if !self.add_vec(sub(p, self.last_pt)) {
            return false;
        }
        self.last_pt = p;
        true
    }

    fn close(&mut self) -> bool {
        let (first, first_vec) = (self.first_pt, self.first_vec);
        self.add_pt(first) && self.add_vec(first_vec)
    }

    fn direction_change(&self, cur: Point) -> Dir {
        let cross = self.last_vec.x * cur.y - self.last_vec.y * cur.x;
        if !cross.is_finite() {
            return Dir::Unknown;
        }
        if cross == 0.0 {
            let dot = self.last_vec.x * cur.x + self.last_vec.y * cur.y;
            return if dot < 0.0 { Dir::Backwards } else { Dir::Straight };
        }
        if cross > 0.0 { Dir::Right } else { Dir::Left }
    }

    fn add_vec(&mut self, cur: Point) -> bool {
        match self.direction_change(cur) {
            d @ (Dir::Left | Dir::Right) => {
                if self.expected == Dir::Invalid {
                    self.expected = d;
                    self.first_direction = if d == Dir::Right { FirstDirection::Cw } else { FirstDirection::Ccw };
                } else if d != self.expected {
                    self.first_direction = FirstDirection::Unknown;
                    return false;
                }
                self.last_vec = cur;
                true
            }
            Dir::Straight => true,
            Dir::Backwards => {
                self.last_vec = cur;
                self.reversals += 1;
                self.reversals < 3
            }
            Dir::Unknown => {
                self.finite = false;
                false
            }
            Dir::Invalid => false,
        }
    }

    /// `Convexicator::BySign`: more than three changes of sign in x or in y is concave. `None` when a vector is not
    /// finite.
    fn by_sign(points: &[Point]) -> Option<bool> {
        if points.len() <= 3 {
            return Some(true);
        }
        let sign = |v: f32| (v < 0.0) as i32;
        let (mut dxes, mut dyes) = (0, 0);
        let (mut last_sx, mut last_sy) = (2, 2);
        let mut curr = points[0];
        // Every point after the first, then the first again (the closing vector).
        for &p in points[1..].iter().chain(std::iter::once(&points[0])) {
            let vec = sub(p, curr);
            if vec.x != 0.0 || vec.y != 0.0 {
                if !vec.x.is_finite() || !vec.y.is_finite() {
                    return None;
                }
                let (sx, sy) = (sign(vec.x), sign(vec.y));
                dxes += (sx != last_sx) as i32;
                dyes += (sy != last_sy) as i32;
                if dxes > 3 || dyes > 3 {
                    return Some(false);
                }
                last_sx = sx;
                last_sy = sy;
            }
            curr = p;
        }
        Some(true)
    }
}

fn verb_points(v: PathVerb) -> usize {
    match v {
        PathVerb::Move | PathVerb::Line => 1,
        PathVerb::Quad => 2,
        PathVerb::Cubic => 3,
        PathVerb::Close => 0,
    }
}

/// `SkPath::isConvex` for a path whose convexity is computed (one built point by point).
pub fn is_convex(path: &Path) -> bool {
    let (verbs, points) = super::verbs_and_points(path);
    let (verbs, points) = (verbs.as_slice(), points.as_slice());
    if !points.iter().all(|p| p.is_finite()) {
        return false;
    }
    // Trailing moves don't count; a move between other verbs means more than one contour.
    let last_real = verbs.iter().rposition(|v| *v != PathVerb::Move).map_or(0, |i| i + 1);
    let leading = verbs.iter().take_while(|v| **v == PathVerb::Move).count();
    if verbs[leading..last_real].contains(&PathVerb::Move) {
        return false;
    }
    let skip = leading.saturating_sub(1);
    let point_count: usize = verbs[..last_real].iter().map(|v| verb_points(*v)).sum();
    if Convexicator::by_sign(&points[skip.min(point_count)..point_count]) != Some(true) {
        return false;
    }
    let mut state = Convexicator::new();
    let (mut contour_count, mut needs_close, mut pi) = (0, false, 0usize);
    for &verb in verbs {
        let n = verb_points(verb);
        if contour_count == 0 {
            if verb == PathVerb::Move {
                state.set_move_pt(points[pi]);
            } else {
                contour_count += 1;
                needs_close = true;
            }
        }
        if contour_count == 1 {
            if matches!(verb, PathVerb::Close | PathVerb::Move) {
                if !state.close() {
                    return false;
                }
                needs_close = false;
                contour_count += 1;
            } else {
                for i in 0..n {
                    if !state.add_pt(points[pi + i]) {
                        return false;
                    }
                }
            }
        } else if verb != PathVerb::Move {
            return false;
        }
        pi += n;
    }
    if needs_close && !state.close() {
        return false;
    }
    let b = path.bounds();
    if state.first_direction == FirstDirection::Unknown && b.width() > 0.0 && b.height() > 0.0 {
        return state.reversals < 3;
    }
    true
}

/// `SkPath::isRect`: the rectangle when the path is one closed rectangle contour of lines.
pub fn is_rect(path: &Path) -> Option<Rect> {
    let ([l, t, r, b], ..) = SkPath::from_path(path).is_rect()?;
    Rect::from_ltrb(l, t, r, b)
}
