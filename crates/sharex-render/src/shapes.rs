//! Annotation outlines as tiny-skia paths, built the way the Avalonia visuals of ShareX build their geometry.

use sharex_annotate::{Annotation, ArrowStyle, BorderStyle, Curve, EditorTool, Kind, Point, Rect};
use tiny_skia::{LineCap, LineJoin, Path, PathBuilder, Stroke, StrokeDash};

/// A figure of a path: filled (closed) figures take the fill brush, every figure takes the stroke.
pub struct Figure {
    pub path: Path,
    pub filled: bool,
}

/// The pen of an annotation outline.
#[derive(Clone, Debug)]
pub struct Pen {
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub dash: Option<Vec<f32>>,
}

impl Pen {
    pub fn new(width: f32, cap: LineCap, join: LineJoin, border: BorderStyle) -> Self {
        let pattern = border.dash_pattern();
        let dash = (!pattern.is_empty()).then(|| pattern.iter().map(|d| d * width).collect());
        Pen { width, cap, join, dash }
    }

    pub fn to_stroke(&self) -> Stroke {
        Stroke {
            width: self.width,
            line_cap: self.cap,
            line_join: self.join,
            miter_limit: 10.0,
            dash: self.dash.as_ref().and_then(|d| StrokeDash::new(d.clone(), 0.0)),
        }
    }
}

/// A rectangle deflated by half the pen, as Avalonia's `Rectangle` and `Ellipse` shapes stroke inside bounds.
fn deflated(r: Rect, stroke: f32) -> Rect {
    let h = stroke / 2.0;
    let mut d = r.inflate(-h, -h);
    if d.width() < 0.0 {
        let c = r.center().x;
        d.left = c;
        d.right = c;
    }
    if d.height() < 0.0 {
        let c = r.center().y;
        d.top = c;
        d.bottom = c;
    }
    d
}

/// A rounded rectangle path (Avalonia `RectangleGeometry` with RadiusX/RadiusY).
pub fn rounded_rect(r: Rect, radius: f32) -> Option<Path> {
    if r.width() <= 0.0 && r.height() <= 0.0 {
        return None;
    }
    let rx = radius.min(r.width() / 2.0).max(0.0);
    let ry = radius.min(r.height() / 2.0).max(0.0);
    let mut pb = PathBuilder::new();
    if rx <= 0.0 || ry <= 0.0 {
        pb.push_rect(tiny_skia::Rect::from_ltrb(r.left, r.top, r.right.max(r.left + 0.001), r.bottom.max(r.top + 0.001))?);
        return pb.finish();
    }
    // Cubic approximation of quarter ellipses.
    const K: f32 = 0.552_284_8;
    let (l, t, rr, b) = (r.left, r.top, r.right, r.bottom);
    pb.move_to(l + rx, t);
    pb.line_to(rr - rx, t);
    pb.cubic_to(rr - rx + rx * K, t, rr, t + ry - ry * K, rr, t + ry);
    pb.line_to(rr, b - ry);
    pb.cubic_to(rr, b - ry + ry * K, rr - rx + rx * K, b, rr - rx, b);
    pb.line_to(l + rx, b);
    pb.cubic_to(l + rx - rx * K, b, l, b - ry + ry * K, l, b - ry);
    pb.line_to(l, t + ry);
    pb.cubic_to(l, t + ry - ry * K, l + rx - rx * K, t, l + rx, t);
    pb.close();
    pb.finish()
}

/// `r` for tiny-skia, `None` when its sides aren't finite or in order.
pub(crate) fn skia_rect(r: Rect) -> Option<tiny_skia::Rect> {
    tiny_skia::Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn ellipse(r: Rect) -> Option<Path> {
    if r.width() <= 0.0 || r.height() <= 0.0 {
        return None;
    }
    PathBuilder::from_oval(skia_rect(r)?)
}

fn dot(center: Point) -> Option<Path> {
    PathBuilder::from_circle(center.x, center.y, 2.0)
}

/// Builds the figures and pen of an outline annotation. Effects and steps are drawn elsewhere.
pub fn outline(a: &Annotation) -> Option<(Vec<Figure>, Pen)> {
    let w = a.stroke_width;
    match &a.kind {
        Kind::Rectangle { corner_radius, border_style } => {
            let r = deflated(a.rect(), w);
            let path = rounded_rect(r, corner_radius.max(0.0))?;
            let pen = Pen::new(w, cap_for(*border_style), LineJoin::Miter, *border_style);
            Some((vec![Figure { path, filled: true }], pen))
        }
        Kind::Ellipse { border_style } => {
            let r = deflated(a.rect(), w);
            let path = ellipse(r).or_else(|| line_path(r.top_left(), r.bottom_right()))?;
            let pen = Pen::new(w, cap_for(*border_style), LineJoin::Miter, *border_style);
            Some((vec![Figure { path, filled: true }], pen))
        }
        Kind::Line { border_style, .. } => {
            let path = segment_path(a)?;
            let pen = Pen::new(w, cap_for(*border_style), LineJoin::Round, *border_style);
            Some((vec![Figure { path, filled: false }], pen))
        }
        Kind::Arrow { style, rounded_corners, .. } => {
            let (cap, join) = if *rounded_corners { (LineCap::Round, LineJoin::Round) } else { (LineCap::Butt, LineJoin::Miter) };
            let pen = Pen { width: w, cap, join, dash: None };
            Some((arrow_figures(a, *style, w * style.head_width_multiplier()), pen))
        }
        Kind::Freehand { points, border_style, arrow_head } => {
            let mut figures = Vec::new();
            figures.push(Figure { path: smoothed_path(points)?, filled: false });
            if *arrow_head
                && let Some(head) = freehand_head(points, w)
            {
                figures.push(head);
            }
            let pen = Pen::new(w, cap_for(*border_style), LineJoin::Round, *border_style);
            Some((figures, pen))
        }
        _ => None,
    }
}

fn cap_for(border: BorderStyle) -> LineCap {
    if border.round_cap() { LineCap::Round } else { LineCap::Butt }
}

fn line_path(a: Point, b: Point) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(a.x, a.y);
    pb.line_to(b.x, b.y);
    pb.finish()
}

fn segment_path(a: &Annotation) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(a.start.x, a.start.y);
    if a.has_curve() {
        let c = a.quadratic_control();
        pb.quad_to(c.x, c.y, a.end.x, a.end.y);
    } else {
        pb.line_to(a.end.x, a.end.y);
    }
    pb.finish()
}

/// `FreehandAnnotation.CreateSmoothedGeometry`: quadratic segments through the midpoints.
pub fn smoothed_path(points: &[Point]) -> Option<Path> {
    if points.len() < 2 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].x, points[0].y);
    if points.len() == 2 {
        pb.line_to(points[1].x, points[1].y);
    } else {
        let mid = points[0].midpoint(points[1]);
        pb.line_to(mid.x, mid.y);
        for i in 1..points.len() - 1 {
            let c = points[i];
            let next_mid = c.midpoint(points[i + 1]);
            pb.quad_to(c.x, c.y, next_mid.x, next_mid.y);
        }
        let last = points[points.len() - 1];
        pb.line_to(last.x, last.y);
    }
    pb.finish()
}

fn freehand_head(points: &[Point], width: f32) -> Option<Figure> {
    let half = width * 2.0;
    let tip = *points.last()?;
    let head_length = half * 3.0;
    let mut from = points[0];
    let mut travelled = 0.0;
    for i in (0..points.len() - 1).rev() {
        travelled += points[i + 1].distance(points[i]);
        if travelled >= head_length {
            from = points[i];
            break;
        }
    }
    let cap = cap_points(tip, tip - from, half)?;
    Some(Figure { path: cap_figure(tip, &cap)?, filled: true })
}

struct CapPoints {
    left: Point,
    right: Point,
    back_control: Point,
}

/// `ArrowAnnotation.ComputeArrowCapPointsFromTangent`.
fn cap_points(tip: Point, tangent: Point, half_width: f32) -> Option<CapPoints> {
    let len = tangent.length();
    if len <= 0.0 {
        return None;
    }
    let u = tangent * (1.0 / len);
    let perp = Point::new(-u.y, u.x);
    let head_length = half_width * 3.0;
    let base = tip - u * head_length;
    Some(CapPoints {
        left: base + perp * half_width,
        right: base - perp * half_width,
        back_control: tip - u * (half_width * 2.0),
    })
}

fn cap_figure(tip: Point, cap: &CapPoints) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(tip.x, tip.y);
    pb.line_to(cap.left.x, cap.left.y);
    pb.quad_to(cap.back_control.x, cap.back_control.y, cap.right.x, cap.right.y);
    pb.close();
    pb.finish()
}

/// Head with straight back (`Basic` and `Line` styles): left and right base points.
fn straight_head(tip: Point, tangent: Point, half_width: f32) -> Option<(Point, Point)> {
    let len = tangent.length();
    if len <= 0.0 {
        return None;
    }
    let u = tangent * (1.0 / len);
    let perp = Point::new(-u.y, u.x);
    let base = tip - u * (half_width * 3.0);
    Some((base + perp * half_width, base - perp * half_width))
}

fn tangent_at_end(a: &Annotation) -> Point {
    let t = if a.has_curve() { a.end - a.quadratic_control() } else { a.end - a.start };
    if t.x.abs() < 0.001 && t.y.abs() < 0.001 { a.end - a.start } else { t }
}

fn tangent_at_start(a: &Annotation) -> Point {
    let t = if a.has_curve() { a.quadratic_control() - a.start } else { a.end - a.start };
    if t.x.abs() < 0.001 && t.y.abs() < 0.001 { a.end - a.start } else { t }
}

fn arrow_figures(a: &Annotation, style: ArrowStyle, head: f32) -> Vec<Figure> {
    let (start, end) = (a.start, a.end);
    let shaft = |figures: &mut Vec<Figure>| {
        if let Some(path) = segment_path(a) {
            figures.push(Figure { path, filled: false });
        }
    };
    let mut figures = Vec::new();
    let degenerate = start.distance(end) <= 0.0;
    if degenerate {
        if let Some(path) = dot(start) {
            figures.push(Figure { path, filled: true });
        }
        return figures;
    }
    match style {
        ArrowStyle::Classic | ArrowStyle::Double => {
            shaft(&mut figures);
            if style == ArrowStyle::Double
                && let Some(cap) = cap_points(start, Point::ZERO - tangent_at_start(a), head)
                && let Some(path) = cap_figure(start, &cap)
            {
                figures.push(Figure { path, filled: true });
            }
            if let Some(cap) = cap_points(end, tangent_at_end(a), head)
                && let Some(path) = cap_figure(end, &cap)
            {
                figures.push(Figure { path, filled: true });
            }
        }
        ArrowStyle::Basic => {
            shaft(&mut figures);
            if let Some((l, r)) = straight_head(end, tangent_at_end(a), head) {
                let mut pb = PathBuilder::new();
                pb.move_to(end.x, end.y);
                pb.line_to(l.x, l.y);
                pb.line_to(r.x, r.y);
                pb.close();
                if let Some(path) = pb.finish() {
                    figures.push(Figure { path, filled: true });
                }
            }
        }
        ArrowStyle::Line => {
            shaft(&mut figures);
            if let Some((l, r)) = straight_head(end, tangent_at_end(a), head) {
                let mut pb = PathBuilder::new();
                pb.move_to(l.x, l.y);
                pb.line_to(end.x, end.y);
                pb.line_to(r.x, r.y);
                if let Some(path) = pb.finish() {
                    figures.push(Figure { path, filled: false });
                }
            }
        }
        ArrowStyle::Modern => {
            // `ComputeArrowPoints`: a single closed outline of the tapered shaft and head.
            let d = end - start;
            let u = d * (1.0 / d.length());
            let perp = Point::new(-u.y, u.x);
            let head_height = head * 2.5;
            let base_width = head * 1.5;
            let wing = base_width * (std::f32::consts::PI / 5.14).tan();
            let shaft_width = base_width * 0.25;
            let base = end - u * head_height;
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            let p = |q: Point| (q.x, q.y);
            let (x, y) = p(base + perp * shaft_width);
            pb.line_to(x, y);
            let (x, y) = p(base + perp * wing);
            pb.line_to(x, y);
            pb.line_to(end.x, end.y);
            let (x, y) = p(base - perp * wing);
            pb.line_to(x, y);
            let (x, y) = p(base - perp * shaft_width);
            pb.line_to(x, y);
            pb.close();
            if let Some(path) = pb.finish() {
                figures.push(Figure { path, filled: true });
            }
        }
    }
    figures
}

/// The outline of an effect or highlight region (rectangle or ellipse), unrotated.
pub fn region_path(r: Rect, ellipse_shape: bool) -> Option<Path> {
    if ellipse_shape { ellipse(r) } else { rounded_rect(r, 0.0) }
}

/// The step circle with its optional tail as one outline, the union `StepControl` builds (`CombinedGeometry`): the
/// circle's far arc between the tangent points, then out to the tip and back. Filling and stroking it covers the
/// circle once and draws no line across it.
pub fn step_path(center: Point, radius: f32, tail: Option<Point>) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let r = radius.max(1.0);
    let Some(tip) = tail.filter(|t| (*t - center).length() > r + 0.001) else {
        pb.push_circle(center.x, center.y, r);
        return pb.finish();
    };
    let d = tip - center;
    let len = d.length();
    let n = d * (1.0 / len);
    let perp = Point::new(-n.y, n.x);
    let projection = r * r / len;
    let offset = r * (len * len - r * r).sqrt() / len;
    let tangent_center = center + n * projection;
    let a = tangent_center + perp * offset;
    let b = tangent_center - perp * offset;
    pb.move_to(a.x, a.y);
    pb.line_to(tip.x, tip.y);
    pb.line_to(b.x, b.y);
    // From b back to a the long way round, away from the tip.
    let angle = |p: Point| (p.y - center.y).atan2(p.x - center.x);
    let (from, to) = (angle(b), angle(a));
    let mut short = to - from;
    while short > std::f32::consts::PI {
        short -= 2.0 * std::f32::consts::PI;
    }
    while short <= -std::f32::consts::PI {
        short += 2.0 * std::f32::consts::PI;
    }
    let sweep = short - short.signum() * 2.0 * std::f32::consts::PI;
    push_arc(&mut pb, center, r, from, sweep);
    pb.close();
    pb.finish()
}

/// Appends a circular arc from angle `start` turning by `sweep` (radians) as cubic curves of at most 90 degrees.
fn push_arc(pb: &mut PathBuilder, c: Point, r: f32, start: f32, sweep: f32) {
    let parts = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = sweep / parts as f32;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    for i in 0..parts {
        let (t0, t1) = (start + step * i as f32, start + step * (i + 1) as f32);
        let (s0, c0) = t0.sin_cos();
        let (s1, c1) = t1.sin_cos();
        let p3 = (c.x + r * c1, c.y + r * s1);
        pb.cubic_to(c.x + r * (c0 - k * s0), c.y + r * (s0 + k * c0), c.x + r * (c1 + k * s1), c.y + r * (s1 - k * c1), p3.0, p3.1);
    }
}

/// The speech balloon outline (`SpeechBalloonControl`): the rounded body joined with the tail triangle as one figure,
/// so the stroke follows the outside only. `tail` is the body-centered tail triangle
/// ([`sharex_annotate::balloon::tail_from_center`]); the radius is clamped to half the shorter side.
pub fn balloon_path(body: Rect, corner_radius: f32, tail: Option<[Point; 3]>) -> Option<Path> {
    let radius = corner_radius.clamp(0.0, (body.width().min(body.height()) / 2.0).floor().max(0.0));
    let Some(tail) = tail else { return rounded_rect(body, radius) };
    let outline = rounded_rect_polygon(body, radius);
    let mut pb = PathBuilder::new();
    match union_with_triangle(&outline, tail) {
        Some(points) => push_polygon(&mut pb, &points),
        None => {
            push_polygon(&mut pb, &outline);
            push_polygon(&mut pb, &tail);
        }
    }
    pb.finish()
}

fn push_polygon(pb: &mut PathBuilder, points: &[Point]) {
    let Some((first, rest)) = points.split_first() else { return };
    pb.move_to(first.x, first.y);
    for p in rest {
        pb.line_to(p.x, p.y);
    }
    pb.close();
}

/// The rounded rectangle as a polygon, clockwise on screen, arcs flattened finely enough to stay smooth when zoomed.
fn rounded_rect_polygon(r: Rect, radius: f32) -> Vec<Point> {
    if radius <= 0.0 {
        return vec![Point::new(r.left, r.top), Point::new(r.right, r.top), Point::new(r.right, r.bottom), Point::new(r.left, r.bottom)];
    }
    let steps = ((radius * 0.5).ceil() as usize).clamp(2, 32);
    let corners = [
        (Point::new(r.right - radius, r.top + radius), -90.0f32),
        (Point::new(r.right - radius, r.bottom - radius), 0.0),
        (Point::new(r.left + radius, r.bottom - radius), 90.0),
        (Point::new(r.left + radius, r.top + radius), 180.0),
    ];
    let mut out = Vec::with_capacity(4 * (steps + 1));
    for (c, start) in corners {
        for i in 0..=steps {
            let a = (start + 90.0 * i as f32 / steps as f32).to_radians();
            out.push(Point::new(c.x + radius * a.cos(), c.y + radius * a.sin()));
        }
    }
    out
}

fn signed_area(points: &[Point]) -> f32 {
    let n = points.len();
    (0..n).map(|i| points[i].x * points[(i + 1) % n].y - points[(i + 1) % n].x * points[i].y).sum::<f32>() / 2.0
}

/// Where the segment `s`..`e` crosses the polygon's edges: the crossing nearest `s`, as (edge index, position along
/// that edge, the point). Each edge owns its start but not its end, so a crossing at a corner counts once.
fn crossing(polygon: &[Point], s: Point, e: Point) -> Option<(usize, f32, Point)> {
    let n = polygon.len();
    let d = e - s;
    let mut best: Option<(f32, usize, f32, Point)> = None;
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + 1) % n]);
        let f = b - a;
        let denom = d.x * f.y - d.y * f.x;
        if denom.abs() < 1e-9 {
            continue;
        }
        let w = a - s;
        let u = (w.x * f.y - w.y * f.x) / denom;
        let v = (w.x * d.y - w.y * d.x) / denom;
        if (0.0..=1.0).contains(&u) && (0.0..1.0).contains(&v) && best.is_none_or(|(bu, ..)| u < bu) {
            best = Some((u, i, v, s + d * u));
        }
    }
    best.map(|(_, i, v, p)| (i, v, p))
}

/// The outline of a convex polygon joined with a triangle whose base is inside it and whose tip is outside: from where
/// the first side leaves the polygon, out to the tip, back in where the second side crosses, then along the polygon.
fn union_with_triangle(polygon: &[Point], [mut base_start, tip, mut base_end]: [Point; 3]) -> Option<Vec<Point>> {
    if polygon.len() < 3 {
        return None;
    }
    // Walk both figures in the same direction.
    if signed_area(polygon).signum() != signed_area(&[base_start, tip, base_end]).signum() {
        std::mem::swap(&mut base_start, &mut base_end);
    }
    let (out_edge, out_t, out_point) = crossing(polygon, base_start, tip)?;
    let (in_edge, in_t, in_point) = crossing(polygon, tip, base_end)?;
    let n = polygon.len();
    let mut points = vec![out_point, tip, in_point];
    if !(in_edge == out_edge && out_t > in_t) {
        let mut k = (in_edge + 1) % n;
        loop {
            points.push(polygon[k]);
            if k == out_edge {
                break;
            }
            k = (k + 1) % n;
        }
    }
    Some(points)
}

/// SVG path data of an arrow from `start` to `end` drawn with `stroke`, as the arrow style previews draw it
/// (`ArrowStylePreviewGeometryConverter`): the filled figures and the stroked-only figures.
pub fn arrow_preview_paths(style: ArrowStyle, start: Point, end: Point, stroke: f32) -> (String, String) {
    let mut a = Annotation::new(EditorTool::Arrow, Kind::Arrow { style, rounded_corners: true, curve: Curve { point: (start + end) * 0.5, activated: false } }, start);
    a.end = end;
    a.stroke_width = stroke;
    let (mut filled, mut open) = (String::new(), String::new());
    for figure in arrow_figures(&a, style, stroke * style.head_width_multiplier()) {
        let out = if figure.filled { &mut filled } else { &mut open };
        for segment in figure.path.segments() {
            use std::fmt::Write as _;
            let _ = match segment {
                tiny_skia::PathSegment::MoveTo(p) => write!(out, "M{} {} ", p.x, p.y),
                tiny_skia::PathSegment::LineTo(p) => write!(out, "L{} {} ", p.x, p.y),
                tiny_skia::PathSegment::QuadTo(c, p) => write!(out, "Q{} {} {} {} ", c.x, c.y, p.x, p.y),
                tiny_skia::PathSegment::CubicTo(c1, c2, p) => write!(out, "C{} {} {} {} {} {} ", c1.x, c1.y, c2.x, c2.y, p.x, p.y),
                tiny_skia::PathSegment::Close => write!(out, "Z "),
            };
        }
    }
    (filled, open)
}

#[cfg(test)]
mod balloon_tests {
    use super::*;

    #[test]
    fn sharp_balloon_outline_goes_around_the_tail() {
        let body = Rect::new(0.0, 0.0, 100.0, 60.0);
        let tail = sharex_annotate::balloon::tail_from_center(body, Point::new(50.0, 90.0)).unwrap();
        let outline = union_with_triangle(&rounded_rect_polygon(body, 0.0), tail).unwrap();
        // Exit on the bottom edge, the tip, back on the bottom edge, then the four corners.
        assert_eq!(outline.len(), 7);
        assert_eq!(outline[1], Point::new(50.0, 90.0));
        assert!(outline.iter().all(|p| p.y <= 60.001 || *p == Point::new(50.0, 90.0)));
        let area = signed_area(&outline).abs();
        // Body 6000 plus the part of the tail below the body: base 12 at y 60, height 30.
        assert!((area - (6000.0 + 0.5 * 12.0 * 30.0)).abs() < 0.5, "{area}");
    }

    #[test]
    fn rounded_balloon_outline_is_one_figure() {
        let body = Rect::new(0.0, 0.0, 100.0, 60.0);
        let tail = sharex_annotate::balloon::tail_from_center(body, Point::new(-40.0, -40.0)).unwrap();
        assert!(union_with_triangle(&rounded_rect_polygon(body, 10.0), tail).is_some());
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn the_tail_does_not_cut_a_hole_in_the_circle() {
        let path = step_path(Point::new(50.0, 50.0), 20.0, Some(Point::new(110.0, 50.0))).unwrap();
        let mut pm = tiny_skia::Pixmap::new(120, 100).unwrap();
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(0, 0, 0, 255);
        pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        let alpha = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha();
        // Inside the circle where the tail starts, the circle center, the far side and the tail are filled.
        assert_eq!(alpha(60, 50), 255);
        assert_eq!(alpha(50, 50), 255);
        assert_eq!(alpha(35, 50), 255);
        assert_eq!(alpha(90, 50), 255);
        // Outside both.
        assert_eq!(alpha(90, 70), 0);
        assert_eq!(alpha(10, 10), 0);
        // One figure: the stroke follows the outside only.
        let figures = path.segments().filter(|s| matches!(s, tiny_skia::PathSegment::MoveTo(_))).count();
        assert_eq!(figures, 1);
    }
}
