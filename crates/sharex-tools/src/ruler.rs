//! Ruler (`ShareX.Tools/Tools/Ruler`, `RulerOverlayControl`, `ScreenPixelBuffer`): measures what is on screen from a
//! frozen copy of it. Hovering measures the run of similar colored pixels through the pointer along one axis; a click
//! keeps that line, a drag keeps a rectangle snapped to the content inside it. The mouse wheel changes the color
//! tolerance.
//!
//! Everything here works in desktop pixels. The window draws [`Ruler`]'s state and feeds it the pointer and keys.

/// A rectangle in desktop pixels (`System.Drawing.Rectangle`): `right` and `bottom` are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { x: left, y: top, width: right - left, height: bottom - top }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    /// `Rectangle.IsEmpty`: all four values are zero.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn offset(self, dx: i32, dy: i32) -> Self {
        Self { x: self.x + dx, y: self.y + dy, ..self }
    }

    /// `Rectangle.Intersect`: the shared part, empty when there is none.
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (left, top) = (self.x.max(o.x), self.y.max(o.y));
        let (right, bottom) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        if right <= left || bottom <= top { Rect::default() } else { Rect::from_ltrb(left, top, right, bottom) }
    }

    /// `Rectangle.Union`: the smallest rectangle around both.
    pub fn union(&self, o: &Rect) -> Rect {
        Rect::from_ltrb(self.x.min(o.x), self.y.min(o.y), self.right().max(o.right()), self.bottom().max(o.bottom()))
    }

    /// `CreateRectangle`: both corner pixels included.
    pub fn spanning(a: Point, b: Point) -> Self {
        Self { x: a.x.min(b.x), y: a.y.min(b.y), width: (b.x - a.x).abs() + 1, height: (b.y - a.y).abs() + 1 }
    }
}

/// A desktop pixel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// `ScreenPixelBuffer`: the frozen screen, one `0xRRGGBB` value per pixel.
#[derive(Clone, Debug)]
pub struct ScreenPixels {
    bounds: Rect,
    pixels: Vec<u32>,
}

impl ScreenPixels {
    /// The screen at `origin` from RGBA bytes, `width * height * 4` long. Alpha is ignored.
    pub fn from_rgba(origin: Point, width: u32, height: u32, rgba: &[u8]) -> Self {
        assert_eq!(rgba.len(), width as usize * height as usize * 4, "pixel data does not match the size");
        let pixels = rgba.chunks_exact(4).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
        Self { bounds: Rect::new(origin.x, origin.y, width as i32, height as i32), pixels }
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    fn pixel(&self, x: i32, y: i32) -> u32 {
        let (x, y) = ((x - self.bounds.x) as usize, (y - self.bounds.y) as usize);
        self.pixels[x + y * self.bounds.width as usize]
    }

    /// `FindColorRun`: the pixels on the row (or column) through `p` whose color is within `tolerance` of the color at
    /// `p`, without a gap. Empty when `p` is off screen.
    pub fn color_run(&self, p: Point, horizontal: bool, tolerance: i32) -> Rect {
        if !self.bounds.contains(p) {
            return Rect::default();
        }
        let reference = self.pixel(p.x, p.y);
        let close = |x: i32, y: i32| colors_are_close(reference, self.pixel(x, y), tolerance);
        let b = self.bounds;
        if horizontal {
            let mut left = p.x;
            while left > b.x && close(left - 1, p.y) {
                left -= 1;
            }
            let mut right = p.x + 1;
            while right < b.right() && close(right, p.y) {
                right += 1;
            }
            Rect::new(left, p.y, right - left, 1)
        } else {
            let mut top = p.y;
            while top > b.y && close(p.x, top - 1) {
                top -= 1;
            }
            let mut bottom = p.y + 1;
            while bottom < b.bottom() && close(p.x, bottom) {
                bottom += 1;
            }
            Rect::new(p.x, top, 1, bottom - top)
        }
    }

    /// `FindContentBounds`: `selection` shrunk to what differs from its background. The left and top edges compare
    /// with the top-left pixel, the right and bottom edges with the bottom-right pixel. A selection with no content is
    /// returned unchanged.
    pub fn content_bounds(&self, selection: Rect, tolerance: i32) -> Rect {
        let s = self.clamp(selection);
        if s.width <= 1 || s.height <= 1 {
            return s;
        }
        let top_left = self.pixel(s.x, s.y);
        let bottom_right = self.pixel(s.right() - 1, s.bottom() - 1);
        let content = |background: u32, x: i32, y: i32| !colors_are_close(background, self.pixel(x, y), tolerance);
        let column = |background: u32, x: i32| (s.y..s.bottom()).any(|y| content(background, x, y));
        let row = |background: u32, y: i32| (s.x..s.right()).any(|x| content(background, x, y));

        let Some(left) = (s.x..s.right()).find(|&x| column(top_left, x)) else { return s };
        let top = (s.y..s.bottom()).find(|&y| row(top_left, y));
        let right = (s.x..s.right()).rev().find(|&x| column(bottom_right, x));
        let bottom = (s.y..s.bottom()).rev().find(|&y| row(bottom_right, y));
        match (top, right, bottom) {
            (Some(top), Some(right), Some(bottom)) if right >= left && bottom >= top => Rect::from_ltrb(left, top, right + 1, bottom + 1),
            _ => s,
        }
    }

    /// `Clamp(Rectangle)`: the part of `r` on screen.
    pub fn clamp(&self, r: Rect) -> Rect {
        let b = self.bounds;
        let left = r.x.clamp(b.x, b.right());
        let top = r.y.clamp(b.y, b.bottom());
        let right = r.right().clamp(b.x, b.right());
        let bottom = r.bottom().clamp(b.y, b.bottom());
        Rect::from_ltrb(left.min(right), top.min(bottom), left.max(right), top.max(bottom))
    }

    /// `ClampPreservingSize`: `r` moved back on screen, keeping its size where it fits.
    pub fn clamp_preserving_size(&self, r: Rect) -> Rect {
        let b = self.bounds;
        let width = r.width.min(b.width);
        let height = r.height.min(b.height);
        Rect::new(r.x.clamp(b.x, b.right() - width), r.y.clamp(b.y, b.bottom() - height), width, height)
    }

    /// `Clamp(PixelPoint)`: the nearest screen pixel.
    pub fn clamp_point(&self, p: Point) -> Point {
        let b = self.bounds;
        Point::new(p.x.clamp(b.x, b.right() - 1), p.y.clamp(b.y, b.bottom() - 1))
    }
}

/// `ColorsAreClose`: the sum of the channel differences is at most `tolerance` (0 to 765).
fn colors_are_close(a: u32, b: u32, tolerance: i32) -> bool {
    let channel = |shift: u32| (((a >> shift) & 0xFF) as i32 - ((b >> shift) & 0xFF) as i32).abs();
    channel(16) + channel(8) + channel(0) <= tolerance
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

impl Axis {
    pub fn toggled(self) -> Self {
        match self {
            Axis::Horizontal => Axis::Vertical,
            Axis::Vertical => Axis::Horizontal,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasurementKind {
    Line,
    Rectangle,
}

/// A kept (or hovered) measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub kind: MeasurementKind,
    /// The measured pixels: a run one pixel thick for a line, the snapped content for a rectangle.
    pub bounds: Rect,
    pub axis: Axis,
    /// The pixel the line was measured through (the release point for a rectangle).
    pub sample: Point,
    /// The rectangle the user dragged, before it was snapped to the content.
    pub source: Rect,
}

impl Measurement {
    /// `GetMeasurementText`.
    pub fn text(&self) -> String {
        match (self.kind, self.axis) {
            (MeasurementKind::Rectangle, _) => format!("{} × {} px", self.bounds.width, self.bounds.height),
            (MeasurementKind::Line, Axis::Horizontal) => format!("{} px", self.bounds.width),
            (MeasurementKind::Line, Axis::Vertical) => format!("{} px", self.bounds.height),
        }
    }

    /// `GetLineEndpoints`: the line through the sample pixel, from the run's first pixel edge to its last.
    pub fn line_endpoints(&self) -> ((i32, i32), (i32, i32)) {
        match self.axis {
            Axis::Horizontal => ((self.bounds.x, self.sample.y), (self.bounds.right(), self.sample.y)),
            Axis::Vertical => ((self.sample.x, self.bounds.y), (self.sample.x, self.bounds.bottom())),
        }
    }
}

/// Moving this many pixels with the left button held starts a rectangle (`DragThreshold`).
pub const DRAG_THRESHOLD: i32 = 4;
/// Shorter runs are not measured (`MinimumLineLength`).
pub const MINIMUM_LINE_LENGTH: i32 = 2;
/// `MaximumColorTolerance`: 100% tolerance.
pub const MAXIMUM_COLOR_TOLERANCE: i32 = 255;

/// The ruler's state (`RulerOverlayControl`).
#[derive(Debug)]
pub struct Ruler {
    screen: ScreenPixels,
    measurements: Vec<Measurement>,
    axis: Axis,
    tolerance_percentage: i32,
    pointer: Option<Point>,
    press: Point,
    drag: Rect,
    hover: Option<Measurement>,
    left_pressed: bool,
    dragging: bool,
}

impl Ruler {
    pub fn new(screen: ScreenPixels) -> Self {
        Self {
            screen,
            measurements: Vec::new(),
            axis: Axis::Horizontal,
            tolerance_percentage: 0,
            pointer: None,
            press: Point::default(),
            drag: Rect::default(),
            hover: None,
            left_pressed: false,
            dragging: false,
        }
    }

    pub fn screen(&self) -> &ScreenPixels {
        &self.screen
    }

    pub fn measurements(&self) -> &[Measurement] {
        &self.measurements
    }

    pub fn axis(&self) -> Axis {
        self.axis
    }

    pub fn pointer(&self) -> Option<Point> {
        self.pointer
    }

    pub fn tolerance_percentage(&self) -> i32 {
        self.tolerance_percentage
    }

    /// The rectangle being dragged, while dragging.
    pub fn drag_selection(&self) -> Option<Rect> {
        (self.dragging && !self.drag.is_empty()).then_some(self.drag)
    }

    /// The measurement under the pointer, drawn when no rectangle is being dragged.
    pub fn hover(&self) -> Option<Measurement> {
        if self.drag_selection().is_some() {
            None
        } else {
            self.hover
        }
    }

    /// `MeasurementText`: what Ctrl+C copies, the last kept measurement.
    pub fn measurement_text(&self) -> Option<String> {
        self.measurements.last().map(Measurement::text)
    }

    /// `ColorTolerance`: the percentage as a channel difference sum.
    pub fn color_tolerance(&self) -> i32 {
        // `Math.Round` rounds halves to even: 30% is 76, not 77.
        (self.tolerance_percentage as f64 * MAXIMUM_COLOR_TOLERANCE as f64 / 100.0).round_ties_even() as i32
    }

    fn line_at(&self, p: Point, axis: Axis) -> Option<Measurement> {
        if !self.screen.bounds.contains(p) {
            return None;
        }
        let bounds = self.screen.color_run(p, axis == Axis::Horizontal, self.color_tolerance());
        let length = if axis == Axis::Horizontal { bounds.width } else { bounds.height };
        (length >= MINIMUM_LINE_LENGTH).then_some(Measurement { kind: MeasurementKind::Line, bounds, axis, sample: p, source: Rect::default() })
    }

    /// The left button went down at `p`.
    pub fn left_down(&mut self, p: Point) {
        self.pointer = Some(p);
        self.left_pressed = true;
        self.dragging = false;
        self.press = p;
        self.drag = Rect::default();
    }

    /// The middle button went down at `p`: switches the axis.
    pub fn middle_down(&mut self, p: Point) {
        self.pointer = Some(p);
        self.set_axis_at(self.axis.toggled(), Some(p));
    }

    /// The pointer moved to `p`. Returns whether anything to draw changed.
    pub fn pointer_moved(&mut self, p: Point) -> bool {
        let moved = self.pointer != Some(p);
        self.pointer = Some(p);
        if self.left_pressed {
            self.dragging |= (p.x - self.press.x).abs() >= DRAG_THRESHOLD || (p.y - self.press.y).abs() >= DRAG_THRESHOLD;
            if self.dragging {
                self.drag = self.screen.clamp(Rect::spanning(self.press, p));
                return true;
            }
            return false;
        }
        if moved {
            self.hover = self.line_at(p, self.axis);
        }
        moved
    }

    /// The left button went up at `p`: keeps the line under it, or the rectangle dragged.
    pub fn left_up(&mut self, p: Point) {
        if !self.left_pressed {
            return;
        }
        self.pointer = Some(p);
        if self.dragging {
            let source = self.screen.clamp(Rect::spanning(self.press, p));
            let snapped = self.screen.content_bounds(source, self.color_tolerance());
            if !snapped.is_empty() {
                self.measurements.push(Measurement { kind: MeasurementKind::Rectangle, bounds: snapped, axis: self.axis, sample: p, source });
            }
        } else if let Some(line) = self.line_at(p, self.axis) {
            self.measurements.push(line);
        }
        self.hover = None;
        self.cancel_press();
    }

    /// The press ended without a release (`OnPointerCaptureLost`).
    pub fn cancel_press(&mut self) {
        self.drag = Rect::default();
        self.left_pressed = false;
        self.dragging = false;
    }

    /// The mouse wheel turned at `p`: `direction` above zero raises the tolerance by one percent, below lowers it.
    pub fn wheel(&mut self, p: Point, direction: i32) {
        if direction == 0 {
            return;
        }
        self.pointer = Some(p);
        self.tolerance_percentage = (self.tolerance_percentage + direction.signum()).clamp(0, 100);
        self.hover = self.line_at(p, self.axis);
    }

    /// Removes the measurement at `index` (a right click on it).
    pub fn remove(&mut self, index: usize) {
        if index < self.measurements.len() {
            self.measurements.remove(index);
        }
    }

    /// `Clear` (Delete).
    pub fn clear(&mut self) {
        self.measurements.clear();
        if let Some(p) = self.pointer {
            self.hover = self.line_at(p, self.axis);
        }
    }

    /// `Nudge` (arrow keys): moves the last measurement. A line is measured again at its moved sample pixel, a
    /// rectangle's dragged area moves and snaps again.
    pub fn nudge(&mut self, dx: i32, dy: i32) {
        let Some(&last) = self.measurements.last() else { return };
        let index = self.measurements.len() - 1;
        match last.kind {
            MeasurementKind::Line => {
                let p = self.screen.clamp_point(Point::new(last.sample.x + dx, last.sample.y + dy));
                if let Some(line) = self.line_at(p, last.axis) {
                    self.measurements[index] = line;
                }
            }
            MeasurementKind::Rectangle => {
                let source = self.screen.clamp_preserving_size(last.source.offset(dx, dy));
                let bounds = self.screen.content_bounds(source, self.color_tolerance());
                self.measurements[index] = Measurement { bounds, source, ..last };
            }
        }
    }

    /// `SetHorizontal` (H) and `SetVertical` (V).
    pub fn set_axis(&mut self, axis: Axis) {
        self.set_axis_at(axis, None);
    }

    /// `ToggleAxis` (Space).
    pub fn toggle_axis(&mut self) {
        self.set_axis_at(self.axis.toggled(), None);
    }

    fn set_axis_at(&mut self, axis: Axis, p: Option<Point>) {
        self.axis = axis;
        if let Some(p) = p.or(self.pointer) {
            self.hover = self.line_at(p, axis);
        }
    }
}

/// Label placement and hit testing, in desktop pixels. `scale` turns the control's device independent sizes into
/// pixels, and labels stay inside `container` (the monitor the measurement is drawn on).
pub mod layout {
    use super::{Axis, Measurement, MeasurementKind, Rect};

    /// A rectangle with fractional pixels.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct RectF {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }

    impl RectF {
        pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
            Self { x, y, width, height }
        }

        pub fn right(&self) -> f64 {
            self.x + self.width
        }

        pub fn bottom(&self) -> f64 {
            self.y + self.height
        }

        pub fn union(&self, o: &RectF) -> RectF {
            let (l, t) = (self.x.min(o.x), self.y.min(o.y));
            RectF::new(l, t, self.right().max(o.right()) - l, self.bottom().max(o.bottom()) - t)
        }

        pub fn inflate(&self, d: f64) -> RectF {
            RectF::new(self.x - d, self.y - d, self.width + 2.0 * d, self.height + 2.0 * d)
        }

        pub fn contains(&self, x: f64, y: f64) -> bool {
            x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
        }
    }

    impl From<Rect> for RectF {
        fn from(r: Rect) -> Self {
            RectF::new(r.x as f64, r.y as f64, r.width as f64, r.height as f64)
        }
    }

    /// `EndCapSize`.
    pub const END_CAP_SIZE: f64 = 10.0;
    /// `RectangleCrossSize`.
    pub const RECTANGLE_CROSS_SIZE: f64 = 20.0;
    pub const LABEL_FONT_SIZE: f64 = 13.0;
    pub const LABEL_HORIZONTAL_PADDING: f64 = 10.0;
    pub const LABEL_VERTICAL_PADDING: f64 = 5.0;
    /// `MeasurementHitTestPadding`.
    pub const HIT_TEST_PADDING: f64 = 6.0;
    /// How far labels keep from the container's edges.
    pub const LABEL_MARGIN: f64 = 6.0;

    /// `GetLabelBounds`: the capsule of a label of `size` centered on `center`, kept inside `container`.
    pub fn label_bounds(size: (f64, f64), center: (f64, f64), container: RectF, scale: f64) -> RectF {
        let capsule = RectF::new(center.0 - size.0 / 2.0, center.1 - size.1 / 2.0, size.0, size.1);
        keep_inside(capsule, container, LABEL_MARGIN * scale)
    }

    /// `GetLineLabelCenter`: on the line when the label fits along it, otherwise beside it, below unless that leaves
    /// the container.
    pub fn line_label_center(m: &Measurement, size: (f64, f64), container: RectF, scale: f64) -> (f64, f64) {
        let ((sx, sy), (ex, ey)) = m.line_endpoints();
        let (sx, sy, ex, ey) = (sx as f64, sy as f64, ex as f64, ey as f64);
        let center = ((sx + ex) / 2.0, (sy + ey) / 2.0);
        let (length, covered) = match m.axis {
            Axis::Horizontal => ((ex - sx).abs(), size.0),
            Axis::Vertical => ((ey - sy).abs(), size.1),
        };
        if length >= covered {
            return center;
        }
        let gap = 8.0 * scale;
        let limit = container.bottom() - LABEL_MARGIN * scale;
        let (below, above) = match m.axis {
            Axis::Horizontal => {
                let offset = END_CAP_SIZE * scale / 2.0 + gap + size.1 / 2.0;
                (center.1 + offset, center.1 - offset)
            }
            Axis::Vertical => {
                let offset = gap + size.1 / 2.0;
                (sy.max(ey) + offset, sy.min(ey) - offset)
            }
        };
        (center.0, if below + size.1 / 2.0 <= limit { below } else { above })
    }

    /// `GetRectangleLabelCenter`: centered under the rectangle, or over it when there is no room below.
    pub fn rectangle_label_center(m: &Measurement, size: (f64, f64), container: RectF, scale: f64) -> (f64, f64) {
        let r = RectF::from(m.bounds);
        let gap = 10.0 * scale;
        let y = if r.bottom() + gap + size.1 <= container.bottom() { r.bottom() + gap + size.1 / 2.0 } else { r.y - gap - size.1 / 2.0 };
        (r.x + r.width / 2.0, y)
    }

    /// `GetMeasurementLabelBounds`.
    pub fn measurement_label_bounds(m: &Measurement, size: (f64, f64), container: RectF, scale: f64) -> RectF {
        let center = match m.kind {
            MeasurementKind::Line => line_label_center(m, size, container, scale),
            MeasurementKind::Rectangle => rectangle_label_center(m, size, container, scale),
        };
        label_bounds(size, center, container, scale)
    }

    /// The area a right click removes the measurement in (`HitTestMeasurement`): its shape and label, padded.
    pub fn hit_bounds(m: &Measurement, label: RectF, scale: f64) -> RectF {
        let shape = match m.kind {
            MeasurementKind::Rectangle => RectF::from(m.bounds),
            MeasurementKind::Line => {
                let ((sx, sy), (ex, ey)) = m.line_endpoints();
                RectF::new(sx.min(ex) as f64, sy.min(ey) as f64, (ex - sx).abs() as f64, (ey - sy).abs() as f64)
            }
        };
        shape.union(&label).inflate(HIT_TEST_PADDING * scale)
    }

    /// The tolerance label next to the pointer (`DrawStatus`): below right, flipped left or up where it would leave
    /// the container.
    pub fn status_label_center(pointer: (f64, f64), size: (f64, f64), container: RectF, scale: f64) -> (f64, f64) {
        let offset = 16.0 * scale;
        let margin = LABEL_MARGIN * scale;
        let mut x = pointer.0 + offset + size.0 / 2.0;
        let mut y = pointer.1 + offset + size.1 / 2.0;
        if x + size.0 / 2.0 > container.right() - margin {
            x = pointer.0 - offset - size.0 / 2.0;
        }
        if y + size.1 / 2.0 > container.bottom() - margin {
            y = pointer.1 - offset - size.1 / 2.0;
        }
        (x, y)
    }

    /// `KeepInside`.
    pub fn keep_inside(r: RectF, container: RectF, margin: f64) -> RectF {
        let x = r.x.clamp(container.x + margin, (container.x + margin).max(container.right() - margin - r.width));
        let y = r.y.clamp(container.y + margin, (container.y + margin).max(container.bottom() - margin - r.height));
        RectF { x, y, ..r }
    }
}

#[cfg(test)]
mod tests {
    use super::layout::*;
    use super::*;

    const BG: [u8; 4] = [255, 255, 255, 255];
    const FG: [u8; 4] = [0, 0, 0, 255];

    /// A `w` by `h` white screen at `origin` with black pixels where `ink` says.
    fn screen(origin: Point, w: u32, h: u32, ink: impl Fn(i32, i32) -> bool) -> ScreenPixels {
        let mut rgba = Vec::new();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                rgba.extend_from_slice(if ink(x, y) { &FG } else { &BG });
            }
        }
        ScreenPixels::from_rgba(origin, w, h, &rgba)
    }

    /// A white 100x60 screen at (-50, 10) with a black box from (10, 10) to (29, 19) in image pixels.
    fn boxed() -> ScreenPixels {
        screen(Point::new(-50, 10), 100, 60, |x, y| (10..30).contains(&x) && (10..20).contains(&y))
    }

    #[test]
    fn color_run_stops_at_other_colors_and_the_screen_edge() {
        let s = boxed();
        // Inside the box, image (15, 12) is desktop (-35, 22).
        assert_eq!(s.color_run(Point::new(-35, 22), true, 0), Rect::new(-40, 22, 20, 1));
        assert_eq!(s.color_run(Point::new(-35, 22), false, 0), Rect::new(-35, 20, 1, 10));
        // Left of the box, the white run reaches the screen's left edge.
        assert_eq!(s.color_run(Point::new(-45, 22), true, 0), Rect::new(-50, 22, 10, 1));
        assert_eq!(s.color_run(Point::new(100, 22), true, 0), Rect::default());
    }

    #[test]
    fn tolerance_joins_similar_colors() {
        let mut rgba = Vec::new();
        for v in [100u8, 101, 103, 110] {
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        let s = ScreenPixels::from_rgba(Point::new(0, 0), 4, 1, &rgba);
        assert_eq!(s.color_run(Point::new(0, 0), true, 0).width, 1);
        assert_eq!(s.color_run(Point::new(0, 0), true, 3).width, 2);
        assert_eq!(s.color_run(Point::new(0, 0), true, 9).width, 3);
        assert_eq!(s.color_run(Point::new(0, 0), true, 30).width, 4);
    }

    #[test]
    fn content_bounds_snaps_to_the_box() {
        let s = boxed();
        let selection = Rect::from_ltrb(-45, 15, 0, 40);
        assert_eq!(s.content_bounds(selection, 0), Rect::new(-40, 20, 20, 10));
        // Nothing but background: unchanged.
        let empty = Rect::new(-50, 50, 30, 10);
        assert_eq!(s.content_bounds(empty, 0), empty);
        // Off screen parts are dropped first.
        assert_eq!(s.content_bounds(Rect::new(-100, 0, 300, 300), 0), Rect::new(-40, 20, 20, 10));
    }

    #[test]
    fn clamping() {
        let s = boxed();
        assert_eq!(s.clamp(Rect::new(-60, 0, 30, 30)), Rect::new(-50, 10, 20, 20));
        assert_eq!(s.clamp_preserving_size(Rect::new(40, 60, 20, 20)), Rect::new(30, 50, 20, 20));
        assert_eq!(s.clamp_preserving_size(Rect::new(0, 0, 500, 5)), Rect::new(-50, 10, 100, 5));
        assert_eq!(s.clamp_point(Point::new(1000, -5)), Point::new(49, 10));
    }

    #[test]
    fn click_keeps_the_hovered_line_and_drag_keeps_a_snapped_rectangle() {
        let mut r = Ruler::new(boxed());
        assert!(r.pointer_moved(Point::new(-35, 22)));
        assert_eq!(r.hover().map(|m| m.text()), Some("20 px".into()));
        r.left_down(Point::new(-35, 22));
        r.pointer_moved(Point::new(-34, 23));
        assert_eq!(r.drag_selection(), None, "below the drag threshold");
        r.left_up(Point::new(-34, 23));
        assert_eq!(r.measurements().len(), 1);
        assert_eq!(r.measurements()[0].sample, Point::new(-34, 23));
        assert_eq!(r.measurement_text().as_deref(), Some("20 px"));

        r.left_down(Point::new(-45, 15));
        r.pointer_moved(Point::new(0, 40));
        assert_eq!(r.drag_selection(), Some(Rect::from_ltrb(-45, 15, 1, 41)));
        assert_eq!(r.hover(), None);
        r.left_up(Point::new(0, 40));
        let m = r.measurements()[1];
        assert_eq!((m.kind, m.bounds), (MeasurementKind::Rectangle, Rect::new(-40, 20, 20, 10)));
        assert_eq!(m.text(), "20 × 10 px");
        assert_eq!(r.drag_selection(), None);
    }

    #[test]
    fn short_runs_are_not_measured() {
        let mut r = Ruler::new(screen(Point::new(0, 0), 10, 10, |x, _| x == 5));
        r.pointer_moved(Point::new(5, 5));
        assert_eq!(r.hover(), None);
        r.left_down(Point::new(5, 5));
        r.left_up(Point::new(5, 5));
        assert!(r.measurements().is_empty());
        r.toggle_axis();
        assert_eq!(r.axis(), Axis::Vertical);
        assert_eq!(r.hover().map(|m| m.text()), Some("10 px".into()));
    }

    #[test]
    fn axis_keys_and_middle_click_switch_the_hovered_line() {
        let mut r = Ruler::new(boxed());
        r.pointer_moved(Point::new(-35, 22));
        r.set_axis(Axis::Vertical);
        assert_eq!(r.hover().map(|m| m.text()), Some("10 px".into()));
        r.middle_down(Point::new(-35, 22));
        assert_eq!(r.axis(), Axis::Horizontal);
        assert_eq!(r.hover().map(|m| m.text()), Some("20 px".into()));
    }

    #[test]
    fn wheel_steps_tolerance_by_one_percent() {
        let mut r = Ruler::new(boxed());
        r.wheel(Point::new(0, 20), -1);
        assert_eq!(r.tolerance_percentage(), 0);
        for _ in 0..3 {
            r.wheel(Point::new(0, 20), 1);
        }
        assert_eq!((r.tolerance_percentage(), r.color_tolerance()), (3, 8));
        for _ in 0..27 {
            r.wheel(Point::new(0, 20), 1);
        }
        assert_eq!((r.tolerance_percentage(), r.color_tolerance()), (30, 76), "76.5 rounds to even");
        for _ in 0..200 {
            r.wheel(Point::new(0, 20), 5);
        }
        assert_eq!((r.tolerance_percentage(), r.color_tolerance()), (100, 255));
    }

    #[test]
    fn nudge_moves_the_last_measurement() {
        let mut r = Ruler::new(boxed());
        r.left_down(Point::new(-35, 22));
        r.left_up(Point::new(-35, 22));
        // Down 10 leaves the box: the white row spans the screen.
        r.nudge(0, 10);
        assert_eq!(r.measurements()[0].bounds, Rect::new(-50, 32, 100, 1));
        assert_eq!(r.measurements()[0].sample, Point::new(-35, 32));

        r.left_down(Point::new(-45, 15));
        r.pointer_moved(Point::new(-30, 25));
        r.left_up(Point::new(-30, 25));
        let before = r.measurements()[1];
        assert_eq!(before.bounds, Rect::new(-40, 20, 11, 6));
        r.nudge(-100, 0);
        let after = r.measurements()[1];
        assert_eq!(after.source, Rect::new(-50, 15, 16, 11));
        assert_eq!(after.bounds, Rect::new(-40, 20, 6, 6));
    }

    #[test]
    fn remove_and_clear() {
        let mut r = Ruler::new(boxed());
        for x in [-35, -45] {
            r.left_down(Point::new(x, 22));
            r.left_up(Point::new(x, 22));
        }
        r.remove(5);
        assert_eq!(r.measurements().len(), 2);
        r.remove(0);
        assert_eq!(r.measurements()[0].text(), "10 px");
        r.clear();
        assert!(r.measurements().is_empty());
        assert_eq!(r.hover().map(|m| m.text()), Some("10 px".into()), "hover comes back at the pointer");
    }

    #[test]
    fn line_label_sits_on_long_lines_and_beside_short_ones() {
        let container = RectF::new(0.0, 0.0, 200.0, 100.0);
        let line = |x: i32, w: i32, y: i32| Measurement { kind: MeasurementKind::Line, bounds: Rect::new(x, y, w, 1), axis: Axis::Horizontal, sample: Point::new(x, y), source: Rect::default() };
        assert_eq!(line_label_center(&line(0, 100, 50), (40.0, 20.0), container, 1.0), (50.0, 50.0));
        // 5 + 8 + 10 below the line.
        assert_eq!(line_label_center(&line(0, 20, 50), (40.0, 20.0), container, 1.0), (10.0, 73.0));
        // No room below: above.
        assert_eq!(line_label_center(&line(0, 20, 80), (40.0, 20.0), container, 1.0), (10.0, 57.0));
        // Scaled sizes.
        assert_eq!(line_label_center(&line(0, 20, 20), (80.0, 40.0), RectF::new(0.0, 0.0, 400.0, 200.0), 2.0), (10.0, 66.0));

        let label = measurement_label_bounds(&line(0, 20, 50), (40.0, 20.0), container, 1.0);
        assert_eq!(label, RectF::new(6.0, 63.0, 40.0, 20.0), "kept 6 px inside the left edge");
        let hit = hit_bounds(&line(0, 20, 50), label, 1.0);
        assert!(hit.contains(-5.0, 50.0) && hit.contains(30.0, 88.0) && !hit.contains(53.0, 50.0));
    }

    #[test]
    fn rectangle_label_goes_below_or_above() {
        let container = RectF::new(0.0, 0.0, 200.0, 100.0);
        let rect = |y: i32| Measurement { kind: MeasurementKind::Rectangle, bounds: Rect::new(20, y, 40, 20), axis: Axis::Horizontal, sample: Point::default(), source: Rect::default() };
        assert_eq!(rectangle_label_center(&rect(10), (50.0, 20.0), container, 1.0), (40.0, 50.0));
        assert_eq!(rectangle_label_center(&rect(70), (50.0, 20.0), container, 1.0), (40.0, 50.0));
    }

    #[test]
    fn status_label_flips_at_the_edges() {
        let container = RectF::new(0.0, 0.0, 200.0, 100.0);
        assert_eq!(status_label_center((10.0, 10.0), (40.0, 20.0), container, 1.0), (46.0, 36.0));
        assert_eq!(status_label_center((190.0, 95.0), (40.0, 20.0), container, 1.0), (154.0, 69.0));
    }
}
