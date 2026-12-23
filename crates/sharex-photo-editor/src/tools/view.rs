//! The canvas view's geometry (`UI/DocumentView.cs` without its bitmaps): zoom, view rotation and pan, and the
//! mapping between document and screen coordinates. Screen coordinates are the canvas control's layout units. The
//! maths is Avalonia's `Matrix` and `Rect` in doubles, in the same order, so points land where C# puts them.

use crate::geometry::Point;

/// A screen point or vector in layout units (Avalonia's `Point` and `Vector`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenPoint {
    pub x: f64,
    pub y: f64,
}

impl ScreenPoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// The straight-line distance between two screen points.
    pub fn distance(a: ScreenPoint, b: ScreenPoint) -> f64 {
        ((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y)).sqrt()
    }
}

impl std::ops::Add for ScreenPoint {
    type Output = ScreenPoint;
    fn add(self, o: ScreenPoint) -> ScreenPoint {
        ScreenPoint::new(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for ScreenPoint {
    type Output = ScreenPoint;
    fn sub(self, o: ScreenPoint) -> ScreenPoint {
        ScreenPoint::new(self.x - o.x, self.y - o.y)
    }
}

impl std::ops::AddAssign for ScreenPoint {
    fn add_assign(&mut self, o: ScreenPoint) {
        *self = *self + o;
    }
}

/// Avalonia's `Matrix`: 3 x 3, row vectors (`p * M`), so `a * b` applies `a` first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewMatrix {
    pub m: [[f64; 3]; 3],
}

impl ViewMatrix {
    fn affine(m11: f64, m12: f64, m21: f64, m22: f64, m31: f64, m32: f64) -> Self {
        Self { m: [[m11, m12, 0.0], [m21, m22, 0.0], [m31, m32, 1.0]] }
    }

    pub fn translation(x: f64, y: f64) -> Self {
        Self::affine(1.0, 0.0, 0.0, 1.0, x, y)
    }

    pub fn scale(x: f64, y: f64) -> Self {
        Self::affine(x, 0.0, 0.0, y, 0.0, 0.0)
    }

    pub fn rotation(radians: f64) -> Self {
        let (c, s) = (radians.cos(), radians.sin());
        Self::affine(c, s, -s, c, 0.0, 0.0)
    }

    fn contains_perspective(&self) -> bool {
        self.m[0][2] != 0.0 || self.m[1][2] != 0.0 || self.m[2][2] != 1.0
    }

    /// `Matrix.Transform`. An inverse's M33 is rarely exactly 1, and Avalonia then counts the matrix as perspective
    /// and maps the point in single precision through .NET's `Vector3.Transform`, whose multiply-adds are fused.
    pub fn transform(&self, p: ScreenPoint) -> ScreenPoint {
        let m = &self.m;
        if self.contains_perspective() {
            let (x, y) = (p.x as f32, p.y as f32);
            let component = |c: usize| {
                let a = m[0][c] as f32 * x;
                let a = (m[1][c] as f32).mul_add(y, a);
                let a = (m[2][c] as f32).mul_add(1.0, a);
                a + 0.0
            };
            let num = 1.0f32 / component(2);
            return ScreenPoint::new((component(0) * num) as f64, (component(1) * num) as f64);
        }
        ScreenPoint::new(p.x * m[0][0] + p.y * m[1][0] + m[2][0], p.x * m[0][1] + p.y * m[1][1] + m[2][1])
    }

    fn determinant(&self) -> f64 {
        let m = &self.m;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// `Matrix.TryInvert`: `None` when the determinant is within 2.22e-15 of zero.
    pub fn invert(&self) -> Option<ViewMatrix> {
        let d = self.determinant();
        if d.abs() < 2.220446049250313E-15 {
            return None;
        }
        let n = 1.0 / d;
        let [[m11, m12, m13], [m21, m22, m23], [m31, m32, m33]] = self.m;
        Some(ViewMatrix {
            m: [
                [(m22 * m33 - m32 * m23) * n, (m13 * m32 - m12 * m33) * n, (m12 * m23 - m13 * m22) * n],
                [(m23 * m31 - m21 * m33) * n, (m11 * m33 - m13 * m31) * n, (m21 * m13 - m11 * m23) * n],
                [(m21 * m32 - m31 * m22) * n, (m31 * m12 - m11 * m32) * n, (m11 * m22 - m21 * m12) * n],
            ],
        })
    }
}

impl std::ops::Mul for ViewMatrix {
    type Output = ViewMatrix;
    fn mul(self, b: ViewMatrix) -> ViewMatrix {
        let (a, b) = (self.m, b.m);
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
            }
        }
        ViewMatrix { m }
    }
}

/// Avalonia's `Rect`: a position and a size, with `Right = X + Width`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LayoutRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl LayoutRect {
    fn right(&self) -> f64 {
        self.x + self.width
    }

    fn bottom(&self) -> f64 {
        self.y + self.height
    }

    /// `Rect.TransformToAABB`.
    fn transform_to_aabb(&self, m: &ViewMatrix) -> LayoutRect {
        let corners = [
            m.transform(ScreenPoint::new(self.x, self.y)),
            m.transform(ScreenPoint::new(self.right(), self.y)),
            m.transform(ScreenPoint::new(self.right(), self.bottom())),
            m.transform(ScreenPoint::new(self.x, self.bottom())),
        ];
        let (mut left, mut right, mut top, mut bottom) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for p in corners {
            if p.x < left {
                left = p.x;
            }
            if p.x > right {
                right = p.x;
            }
            if p.y < top {
                top = p.y;
            }
            if p.y > bottom {
                bottom = p.y;
            }
        }
        LayoutRect { x: left, y: top, width: right - left, height: bottom - top }
    }
}

/// The zoom steps the zoom commands and the Zoom tool's clicks go through (`DocumentView.ZoomSteps`).
pub const ZOOM_STEPS: [f64; 25] =
    [0.01, 0.02, 0.03, 0.04, 0.05, 0.0625, 0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 12.0, 16.0, 24.0, 32.0];

/// How one document is shown on the canvas (`DocumentView`). The window keeps the document's size, the viewport
/// and the render scaling up to date, and owns the composite and display bitmaps.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentView {
    /// The document's size in pixels.
    pub document_width: i32,
    pub document_height: i32,
    pub zoom: f64,
    /// View rotation in degrees (Rotate View); it does not change pixels.
    pub rotation: f64,
    /// Offset of the document's centre from the viewport's centre, in screen units.
    pub pan: ScreenPoint,
    /// The canvas's size in screen units.
    pub viewport_width: f64,
    pub viewport_height: f64,
    /// Device pixels per screen unit of the window showing this view.
    pub render_scaling: f64,
    /// The marching ants' dash offset.
    pub ants_phase: f64,
    pub needs_fit: bool,
}

impl DocumentView {
    pub fn new(document_width: i32, document_height: i32) -> Self {
        Self {
            document_width,
            document_height,
            zoom: 1.0,
            rotation: 0.0,
            pan: ScreenPoint::default(),
            viewport_width: 800.0,
            viewport_height: 600.0,
            render_scaling: 1.0,
            ants_phase: 0.0,
            needs_fit: true,
        }
    }

    /// `DocToScreenMatrix`: centre the document, zoom, rotate, then put it at the viewport's centre plus the pan.
    /// At right angles the document's edges are put on device pixels.
    pub fn doc_to_screen_matrix(&self) -> ViewMatrix {
        let matrix = ViewMatrix::translation(-self.document_width as f64 / 2.0, -self.document_height as f64 / 2.0)
            * ViewMatrix::scale(self.zoom, self.zoom)
            * ViewMatrix::rotation(self.rotation * std::f64::consts::PI / 180.0)
            * ViewMatrix::translation(self.viewport_width / 2.0 + self.pan.x, self.viewport_height / 2.0 + self.pan.y);
        if self.rotation % 90.0 == 0.0 { self.snap_to_pixels(matrix) } else { matrix }
    }

    /// `SnapToPixels`: edges between pixels get antialiased, which lets the checkerboard show through as a line.
    fn snap_to_pixels(&self, matrix: ViewMatrix) -> ViewMatrix {
        let scaling = self.render_scaling;
        let snap = |v: f64| (v * scaling + 0.5).floor() / scaling;
        let bounds = LayoutRect { x: 0.0, y: 0.0, width: self.document_width as f64, height: self.document_height as f64 }.transform_to_aabb(&matrix);
        let (left, top) = (snap(bounds.x), snap(bounds.y));
        let width = (snap(bounds.right()) - left).max(1.0 / scaling);
        let height = (snap(bounds.bottom()) - top).max(1.0 / scaling);
        matrix
            * ViewMatrix::translation(-bounds.x, -bounds.y)
            * ViewMatrix::scale(width / bounds.width, height / bounds.height)
            * ViewMatrix::translation(left, top)
    }

    pub fn doc_to_screen(&self, p: Point) -> ScreenPoint {
        self.doc_to_screen_matrix().transform(ScreenPoint::new(p.x as f64, p.y as f64))
    }

    /// `ScreenToDoc`. C# throws when the view cannot be inverted (a zero zoom); this gives the origin.
    pub fn screen_to_doc(&self, p: ScreenPoint) -> Point {
        let d = self.doc_to_screen_matrix().invert().map_or(ScreenPoint::default(), |m| m.transform(p));
        Point::new(d.x as f32, d.y as f32)
    }

    /// `ZoomAt`: zooms keeping the document point under `anchor` where it is.
    pub fn zoom_at(&mut self, new_zoom: f64, anchor: ScreenPoint) {
        let new_zoom = new_zoom.clamp(0.005, 64.0);
        let doc_point = self.screen_to_doc(anchor);
        self.zoom = new_zoom;
        let after = self.doc_to_screen(doc_point);
        self.pan += anchor - after;
    }

    /// `ZoomStep`: the next zoom step in or out. Past the last step (the wheel and Fill Screen go further) the zoom stays
    /// where it is, where C# goes back to that step.
    pub fn zoom_step(&mut self, zoom_in: bool, anchor: ScreenPoint) {
        let next = if zoom_in {
            ZOOM_STEPS.iter().copied().find(|&z| z > self.zoom * 1.001).unwrap_or(self.zoom)
        } else {
            ZOOM_STEPS.iter().copied().rev().find(|&z| z < self.zoom / 1.001).unwrap_or(self.zoom)
        };
        self.zoom_at(next, anchor);
    }

    /// `FitOnScreen`: the whole document with a 20 unit margin, unrotated and centred.
    pub fn fit_on_screen(&mut self) {
        if self.viewport_width <= 0.0 || self.viewport_height <= 0.0 {
            return;
        }
        let zoom = ((self.viewport_width - 40.0) / self.document_width as f64).min((self.viewport_height - 40.0) / self.document_height as f64);
        self.zoom = zoom.clamp(0.005, 16.0);
        self.pan = ScreenPoint::default();
        self.rotation = 0.0;
        self.needs_fit = false;
    }

    /// `FillScreen`.
    pub fn fill_screen(&mut self) {
        let zoom = (self.viewport_width / self.document_width as f64).max(self.viewport_height / self.document_height as f64);
        self.zoom = zoom.clamp(0.005, 64.0);
        self.pan = ScreenPoint::default();
    }

    /// `ActualPixels` (100%).
    pub fn actual_pixels(&mut self) {
        self.zoom = 1.0;
        self.pan = ScreenPoint::default();
    }
}
