//! Editable bezier paths for the pen tools, shape layers and saved paths (`Core/VectorPath.cs`).

use std::sync::atomic::{AtomicU64, Ordering};

use tiny_skia::{Path, PathBuilder, PathSegment};

use crate::geometry::{Matrix, Point, Rect};

/// How a path's inside is decided (`SKPathFillType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillType {
    #[default]
    Winding,
    EvenOdd,
    InverseWinding,
    InverseEvenOdd,
}

impl FillType {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [FillType; 4] = [FillType::Winding, FillType::EvenOdd, FillType::InverseWinding, FillType::InverseEvenOdd];

    /// The C# enum member name, which the project file stores.
    pub fn id(self) -> &'static str {
        match self {
            FillType::Winding => "Winding",
            FillType::EvenOdd => "EvenOdd",
            FillType::InverseWinding => "InverseWinding",
            FillType::InverseEvenOdd => "InverseEvenOdd",
        }
    }

    pub fn from_id(id: &str) -> Option<FillType> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    pub fn is_inverse(self) -> bool {
        matches!(self, FillType::InverseWinding | FillType::InverseEvenOdd)
    }

    /// tiny-skia's fill rule; the inverse types are drawn by the caller.
    pub fn rule(self) -> tiny_skia::FillRule {
        match self {
            FillType::Winding | FillType::InverseWinding => tiny_skia::FillRule::Winding,
            _ => tiny_skia::FillRule::EvenOdd,
        }
    }
}

/// The source of anchor and sub-path ids.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// A path anchor with absolute in and out handles; a handle equal to the point means no handle (`PathAnchor`).
///
/// Each anchor has an id no other anchor made in this process has, which copies keep: the tools hold anchors by it,
/// as C#'s hold the objects. Equality leaves it out, and the project file doesn't store it.
#[derive(Clone, Copy, Debug)]
pub struct PathAnchor {
    pub point: Point,
    pub r#in: Point,
    pub out: Point,
    /// Smooth anchors keep their handles collinear when one handle moves.
    pub smooth: bool,
    id: u64,
}

impl PartialEq for PathAnchor {
    fn eq(&self, other: &Self) -> bool {
        self.point == other.point && self.r#in == other.r#in && self.out == other.out && self.smooth == other.smooth
    }
}

impl PathAnchor {
    /// An anchor without handles.
    pub fn corner(point: Point) -> Self {
        Self { point, r#in: point, out: point, smooth: false, id: next_id() }
    }

    pub fn new(point: Point, in_handle: Point, out_handle: Point, smooth: bool) -> Self {
        Self { point, r#in: in_handle, out: out_handle, smooth, id: next_id() }
    }

    /// The anchor's identity (see the type's notes).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The same anchor as a new object (`Clone()`): another id.
    pub fn duplicate(&self) -> Self {
        Self { id: next_id(), ..*self }
    }

    pub fn has_in(&self) -> bool {
        self.r#in != self.point
    }

    pub fn has_out(&self) -> bool {
        self.out != self.point
    }

    pub fn offset(&mut self, delta: Point) {
        self.point = self.point + delta;
        self.r#in = self.r#in + delta;
        self.out = self.out + delta;
    }

    pub fn transform(&mut self, matrix: &Matrix) {
        self.point = matrix.map_point(self.point);
        self.r#in = matrix.map_point(self.r#in);
        self.out = matrix.map_point(self.out);
    }
}

/// One open or closed run of anchors (`SubPath`). Like [`PathAnchor`], it has an id that copies keep and equality
/// leaves out.
#[derive(Clone, Debug)]
pub struct SubPath {
    pub anchors: Vec<PathAnchor>,
    pub closed: bool,
    id: u64,
}

impl Default for SubPath {
    fn default() -> Self {
        Self::new(Vec::new(), false)
    }
}

impl PartialEq for SubPath {
    fn eq(&self, other: &Self) -> bool {
        self.anchors == other.anchors && self.closed == other.closed
    }
}

impl SubPath {
    pub fn new(anchors: Vec<PathAnchor>, closed: bool) -> Self {
        Self { anchors, closed, id: next_id() }
    }

    /// The sub-path's identity.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The same sub-path as new objects (`SubPath.Clone()`): another id for it and for each anchor.
    pub fn duplicate(&self) -> Self {
        Self { anchors: self.anchors.iter().map(PathAnchor::duplicate).collect(), closed: self.closed, id: next_id() }
    }

    pub fn segment_count(&self) -> usize {
        match self.anchors.len() {
            0 | 1 => 0,
            n if self.closed => n,
            n => n - 1,
        }
    }

    /// Whether a segment is straight: neither of its ends has a handle on its side.
    pub fn is_line(&self, index: usize) -> bool {
        !self.anchors[index].has_out() && !self.anchors[(index + 1) % self.anchors.len()].has_in()
    }

    /// The bezier of a segment: start, its out handle, the next anchor's in handle, the next anchor (`GetSegment`).
    pub fn segment(&self, index: usize) -> (Point, Point, Point, Point) {
        let a = self.anchors[index];
        let b = self.anchors[(index + 1) % self.anchors.len()];
        (a.point, a.out, b.r#in, b.point)
    }
}

/// An editable bezier path (`VectorPath`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VectorPath {
    pub sub_paths: Vec<SubPath>,
    pub fill_type: FillType,
}

/// `VectorPath.FromSKPath`: an editable path from another path's verbs. Lines become corners and quadratics cubics,
/// and a closing anchor on top of the first one is merged into it.
pub(crate) struct PathMaker {
    path: VectorPath,
    /// Whether the last sub-path still takes segments.
    open: bool,
    last: Point,
}

impl PathMaker {
    pub(crate) fn new(fill_type: FillType) -> Self {
        Self { path: VectorPath { sub_paths: Vec::new(), fill_type }, open: false, last: Point::default() }
    }

    pub(crate) fn move_to(&mut self, p: Point) {
        self.path.sub_paths.push(SubPath::new(vec![PathAnchor::corner(p)], false));
        self.open = true;
        self.last = p;
    }

    /// The sub-path a segment goes to: the open one, or a new one from the last point.
    fn sub(&mut self) -> &mut SubPath {
        if !self.open {
            self.move_to(self.last);
        }
        self.path.sub_paths.last_mut().expect("an open sub-path")
    }

    pub(crate) fn line_to(&mut self, p: Point) {
        self.sub().anchors.push(PathAnchor::corner(p));
        self.last = p;
    }

    pub(crate) fn quad_to(&mut self, control: Point, p: Point) {
        self.bend_to(control, p, |d| d * 2.0 / 3.0);
    }

    /// A conic as C# turns it into a cubic: k = 4/3 · w / (1 + w).
    pub(crate) fn conic_to(&mut self, control: Point, p: Point, w: f32) {
        self.bend_to(control, p, |d| d * (4.0 / 3.0 * w / (1.0 + w)));
    }

    /// A cubic whose handles go `scaled` of the way from its ends to `control`.
    fn bend_to(&mut self, control: Point, p: Point, scaled: impl Fn(f32) -> f32) {
        let handle = |from: Point| from + Point::new(scaled(control.x - from.x), scaled(control.y - from.y));
        self.cubic_to(handle(self.last), handle(p), p);
    }

    pub(crate) fn cubic_to(&mut self, c0: Point, c1: Point, p: Point) {
        let anchors = &mut self.sub().anchors;
        anchors.last_mut().expect("anchor").out = c0;
        anchors.push(PathAnchor::new(p, c1, p, false));
        self.last = p;
    }

    pub(crate) fn close(&mut self) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let sub = self.path.sub_paths.last_mut().expect("an open sub-path");
        sub.closed = true;
        let n = sub.anchors.len();
        if n > 1 && Point::distance(sub.anchors[0].point, sub.anchors[n - 1].point) < 0.01 {
            sub.anchors[0].r#in = sub.anchors[n - 1].r#in;
            sub.anchors.pop();
        }
        self.last = sub.anchors[0].point;
    }

    pub(crate) fn finish(self) -> VectorPath {
        self.path
    }
}

/// Where a hit landed: a sub-path and an anchor or segment index in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathHit {
    pub sub_path: usize,
    pub index: usize,
    /// The bezier parameter of a segment hit.
    pub t: f32,
}

impl VectorPath {
    /// No anchors at all (`IsEmpty`).
    pub fn is_empty(&self) -> bool {
        self.sub_paths.iter().all(|s| s.anchors.is_empty())
    }

    pub fn anchors(&self) -> impl Iterator<Item = &PathAnchor> {
        self.sub_paths.iter().flat_map(|s| s.anchors.iter())
    }

    pub fn anchors_mut(&mut self) -> impl Iterator<Item = &mut PathAnchor> {
        self.sub_paths.iter_mut().flat_map(|s| s.anchors.iter_mut())
    }

    /// The path as tiny-skia's: straight segments where neither end has a handle, cubics otherwise (`ToSKPath`).
    /// `None` when there is nothing to draw.
    pub fn to_path(&self) -> Option<Path> {
        let mut pb = PathBuilder::new();
        for sub in &self.sub_paths {
            let Some(first) = sub.anchors.first() else { continue };
            pb.move_to(first.point.x, first.point.y);
            for i in 0..sub.segment_count() {
                let (_, c0, c1, p1) = sub.segment(i);
                if sub.is_line(i) {
                    pb.line_to(p1.x, p1.y);
                } else {
                    pb.cubic_to(c0.x, c0.y, c1.x, c1.y, p1.x, p1.y);
                }
            }
            if sub.closed {
                pb.close();
            }
        }
        pb.finish()
    }

    /// Builds an editable path from a tiny-skia path: quadratics become cubics, a closing anchor on top of the
    /// first one is merged into it (`FromSKPath`).
    pub fn from_path(source: &Path, fill_type: FillType) -> VectorPath {
        let p = |pt: tiny_skia::Point| Point::new(pt.x, pt.y);
        let mut maker = PathMaker::new(fill_type);
        for segment in source.segments() {
            match segment {
                PathSegment::MoveTo(pt) => maker.move_to(p(pt)),
                PathSegment::LineTo(pt) => maker.line_to(p(pt)),
                PathSegment::QuadTo(c, pt) => maker.quad_to(p(c), p(pt)),
                PathSegment::CubicTo(c0, c1, pt) => maker.cubic_to(p(c0), p(c1), p(pt)),
                PathSegment::Close => maker.close(),
            }
        }
        maker.finish()
    }

    pub fn transform(&mut self, matrix: &Matrix) {
        for anchor in self.anchors_mut() {
            anchor.transform(matrix);
        }
    }

    pub fn offset(&mut self, delta: Point) {
        for anchor in self.anchors_mut() {
            anchor.offset(delta);
        }
    }

    /// The tight bounds of the drawn curve (`GetBounds`, `SKPath.TightBounds`); empty for an empty path.
    pub fn bounds(&self) -> Rect {
        // tiny-skia drops a move followed by another move, where Skia keeps the lone point: add those points back.
        let lone = self.sub_paths.iter().filter(|s| s.anchors.len() == 1).map(|s| s.anchors[0].point);
        let drawn = self.to_path().and_then(|p| p.compute_tight_bounds());
        Rect::around(drawn.iter().flat_map(|r| [Point::new(r.left(), r.top()), Point::new(r.right(), r.bottom())]).chain(lone))
    }

    /// The cubic bezier at `t` (`EvalCubic`).
    pub fn eval_cubic(p0: Point, c0: Point, c1: Point, p1: Point, t: f32) -> Point {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        Point::new(a * p0.x + b * c0.x + c * c1.x + d * p1.x, a * p0.y + b * c0.y + c * c1.y + d * p1.y)
    }

    /// The anchor nearest a point within a tolerance; a later anchor at the same distance wins (`HitAnchor`).
    pub fn hit_anchor(&self, point: Point, tolerance: f32) -> Option<PathHit> {
        let mut best = None;
        let mut best_distance = tolerance;
        for (s, sub) in self.sub_paths.iter().enumerate() {
            for (i, anchor) in sub.anchors.iter().enumerate() {
                let d = Point::distance(anchor.point, point);
                if d <= best_distance {
                    best_distance = d;
                    best = Some(PathHit { sub_path: s, index: i, t: 0.0 });
                }
            }
        }
        best
    }

    /// The segment nearest a point within a tolerance, and the parameter of its nearest of 49 samples
    /// (`HitSegment`).
    pub fn hit_segment(&self, point: Point, tolerance: f32) -> Option<PathHit> {
        const STEPS: i32 = 48;
        let mut best = None;
        let mut best_distance = tolerance;
        for (s, sub) in self.sub_paths.iter().enumerate() {
            for segment in 0..sub.segment_count() {
                let (p0, c0, c1, p1) = sub.segment(segment);
                for i in 0..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let d = Point::distance(Self::eval_cubic(p0, c0, c1, p1, t), point);
                    if d <= best_distance {
                        best_distance = d;
                        best = Some(PathHit { sub_path: s, index: segment, t });
                    }
                }
            }
        }
        best
    }

    /// The sub-path under a point: near a segment, or inside a closed sub-path (`HitSubPath`).
    pub fn hit_sub_path(&self, point: Point, tolerance: f32) -> Option<usize> {
        if let Some(hit) = self.hit_segment(point, tolerance) {
            return Some(hit.sub_path);
        }
        (0..self.sub_paths.len()).find(|&s| {
            let sub = &self.sub_paths[s];
            sub.closed && VectorPath { sub_paths: vec![sub.clone()], fill_type: FillType::Winding }.contains(point)
        })
    }

    /// Whether a point is inside the filled path, with the path's fill type (`SKPath.Contains`). Curves are
    /// flattened into 64 lines each for the test.
    pub fn contains(&self, point: Point) -> bool {
        let mut winding = 0i32;
        let mut crossings = 0i32;
        let mut edge = |a: Point, b: Point| {
            if (a.y <= point.y) != (b.y <= point.y) {
                let x = a.x + (point.y - a.y) * (b.x - a.x) / (b.y - a.y);
                if x > point.x {
                    winding += if b.y > a.y { 1 } else { -1 };
                    crossings += 1;
                }
            }
        };
        for sub in &self.sub_paths {
            let Some(first) = sub.anchors.first() else { continue };
            let mut prev = first.point;
            for i in 0..sub.segment_count() {
                let (p0, c0, c1, p1) = sub.segment(i);
                for k in 1..=64 {
                    let q = Self::eval_cubic(p0, c0, c1, p1, k as f32 / 64.0);
                    edge(prev, q);
                    prev = q;
                }
            }
            // A fill closes every contour.
            edge(prev, first.point);
        }
        let inside = match self.fill_type.rule() {
            tiny_skia::FillRule::Winding => winding != 0,
            tiny_skia::FillRule::EvenOdd => crossings % 2 != 0,
        };
        inside != self.fill_type.is_inverse()
    }

    /// Inserts an anchor on a segment by de Casteljau subdivision, keeping the curve's shape (`InsertAnchor`).
    pub fn insert_anchor(&mut self, sub_path: usize, segment: usize, t: f32) -> usize {
        let sub = &mut self.sub_paths[sub_path];
        let next = (segment + 1) % sub.anchors.len();
        let (a, b) = (sub.anchors[segment], sub.anchors[next]);
        let (p0, c0, c1, p1) = (a.point, a.out, b.r#in, b.point);
        let lerp = |x: Point, y: Point| Point::new(x.x + (y.x - x.x) * t, x.y + (y.y - x.y) * t);
        let (q0, q1, q2) = (lerp(p0, c0), lerp(c0, c1), lerp(c1, p1));
        let (r0, r1) = (lerp(q0, q1), lerp(q1, q2));
        let m = lerp(r0, r1);
        let curved = a.has_out() || b.has_in();
        let inserted = if curved { PathAnchor::new(m, r0, r1, true) } else { PathAnchor::corner(m) };
        if curved {
            sub.anchors[segment].out = q0;
            sub.anchors[next].r#in = q2;
        }
        sub.anchors.insert(segment + 1, inserted);
        segment + 1
    }

    /// Free-hand points simplified and turned into a smooth sub-path (`FromFreehand`).
    pub fn from_freehand(points: &[Point], tolerance: f32, closed: bool) -> SubPath {
        Self::from_curvature_points(&Self::simplify(points, tolerance), closed)
    }

    /// A smooth sub-path through every point, as the curvature pen builds it (`FromCurvaturePoints`).
    pub fn from_curvature_points(points: &[Point], closed: bool) -> SubPath {
        let n = points.len();
        let mut sub = SubPath::new(Vec::with_capacity(n), closed);
        for (i, &p) in points.iter().enumerate() {
            if n < 3 {
                sub.anchors.push(PathAnchor::corner(p));
                continue;
            }
            let prev = if i > 0 {
                points[i - 1]
            } else if closed {
                points[n - 1]
            } else {
                p
            };
            let next = if i < n - 1 {
                points[i + 1]
            } else if closed {
                points[0]
            } else {
                p
            };
            let tangent = Point::new((next.x - prev.x) / 6.0, (next.y - prev.y) / 6.0);
            let endpoint = !closed && (i == 0 || i == n - 1);
            sub.anchors.push(if endpoint {
                PathAnchor::new(p, if i == 0 { p } else { p - tangent }, if i == 0 { p + tangent } else { p }, false)
            } else {
                PathAnchor::new(p, p - tangent, p + tangent, true)
            });
        }
        sub
    }

    /// Ramer-Douglas-Peucker simplification, with the C# explicit stack's order (`Simplify`).
    pub fn simplify(points: &[Point], tolerance: f32) -> Vec<Point> {
        if points.len() < 3 {
            return points.to_vec();
        }
        let mut keep = vec![false; points.len()];
        keep[0] = true;
        keep[points.len() - 1] = true;
        let mut stack = vec![(0usize, points.len() - 1)];
        while let Some((start, end)) = stack.pop() {
            let mut max_distance = 0f32;
            let mut index = None;
            for i in start + 1..end {
                let d = Self::distance_to_segment(points[i], points[start], points[end]);
                if d > max_distance {
                    max_distance = d;
                    index = Some(i);
                }
            }
            if let Some(index) = index
                && max_distance > tolerance
            {
                keep[index] = true;
                stack.push((start, index));
                stack.push((index, end));
            }
        }
        points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
    }

    /// Distance from a point to a line segment (`DistanceToSegment`).
    pub fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
        let ab = b - a;
        let length_squared = ab.x * ab.x + ab.y * ab.y;
        if length_squared < 1e-9 {
            return Point::distance(p, a);
        }
        let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / length_squared).clamp(0.0, 1.0);
        Point::distance(p, Point::new(a.x + ab.x * t, a.y + ab.y * t))
    }
}

/// A path saved in the document, or the work path (`NamedPath`).
#[derive(Clone, Debug, PartialEq)]
pub struct NamedPath {
    pub name: String,
    pub path: VectorPath,
}
