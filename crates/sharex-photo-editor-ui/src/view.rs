//! `DocumentView`'s view state, without a window: zoom, pan, view rotation, the viewport, and the document to screen
//! transform (`DocToScreenMatrix`, with its pixel snapping), `ZoomAt`, `ZoomStep` and the fit commands.

/// `ZoomSteps`: the zoom levels Zoom In and Zoom Out step through.
pub use sharex_photo_editor::tools::view::ZOOM_STEPS;

/// A 2D affine transform in Avalonia's row-vector form: `x' = x*m11 + y*m21 + m31`, `y' = x*m12 + y*m22 + m32`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub m11: f64,
    pub m12: f64,
    pub m21: f64,
    pub m22: f64,
    pub m31: f64,
    pub m32: f64,
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, m31: 0.0, m32: 0.0 };

    pub fn translation(x: f64, y: f64) -> Self {
        Matrix { m31: x, m32: y, ..Self::IDENTITY }
    }

    pub fn scale(x: f64, y: f64) -> Self {
        Matrix { m11: x, m22: y, ..Self::IDENTITY }
    }

    /// `Matrix.CreateRotation(radians)`.
    pub fn rotation(radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Matrix { m11: c, m12: s, m21: -s, m22: c, m31: 0.0, m32: 0.0 }
    }

    /// `self * other`: `self` first, then `other`.
    pub fn then(self, o: Matrix) -> Matrix {
        Matrix {
            m11: self.m11 * o.m11 + self.m12 * o.m21,
            m12: self.m11 * o.m12 + self.m12 * o.m22,
            m21: self.m21 * o.m11 + self.m22 * o.m21,
            m22: self.m21 * o.m12 + self.m22 * o.m22,
            m31: self.m31 * o.m11 + self.m32 * o.m21 + o.m31,
            m32: self.m31 * o.m12 + self.m32 * o.m22 + o.m32,
        }
    }

    pub fn transform(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (x * self.m11 + y * self.m21 + self.m31, x * self.m12 + y * self.m22 + self.m32)
    }

    pub fn invert(&self) -> Option<Matrix> {
        let det = self.m11 * self.m22 - self.m12 * self.m21;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some(Matrix {
            m11: self.m22 / det,
            m12: -self.m12 / det,
            m21: -self.m21 / det,
            m22: self.m11 / det,
            m31: (self.m21 * self.m32 - self.m22 * self.m31) / det,
            m32: (self.m12 * self.m31 - self.m11 * self.m32) / det,
        })
    }

    /// `Rect.TransformToAABB`: the axis-aligned box around the transformed rectangle (x, y, width, height).
    pub fn transform_rect(&self, (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        let corners = [self.transform((x, y)), self.transform((x + w, y)), self.transform((x, y + h)), self.transform((x + w, y + h))];
        let (mut l, mut t, mut r, mut b) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (cx, cy) in corners {
            l = l.min(cx);
            t = t.min(cy);
            r = r.max(cx);
            b = b.max(cy);
        }
        (l, t, r - l, b - t)
    }
}

/// The view of one document (`DocumentView` without its bitmaps): where and how big it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewState {
    /// The document's size in pixels.
    pub doc_width: f64,
    pub doc_height: f64,
    pub zoom: f64,
    /// View rotation in degrees (the Rotate View tool); doesn't change pixels.
    pub rotation: f64,
    /// The document centre's offset from the viewport centre, in screen pixels.
    pub pan: (f64, f64),
    pub viewport: (f64, f64),
    /// Device pixels per layout unit of the window showing the view.
    pub render_scaling: f64,
    /// Fit on the first layout (`NeedsFit`).
    pub needs_fit: bool,
}

impl ViewState {
    pub fn new(doc_width: i32, doc_height: i32) -> Self {
        ViewState { doc_width: doc_width as f64, doc_height: doc_height as f64, zoom: 1.0, rotation: 0.0, pan: (0.0, 0.0), viewport: (800.0, 600.0), render_scaling: 1.0, needs_fit: true }
    }

    /// `DocToScreenMatrix`: centre the document, scale, rotate, then move to the viewport's centre plus the pan;
    /// snapped to device pixels when the rotation is a multiple of 90 degrees.
    pub fn doc_to_screen(&self) -> Matrix {
        let m = Matrix::translation(-self.doc_width / 2.0, -self.doc_height / 2.0)
            .then(Matrix::scale(self.zoom, self.zoom))
            .then(Matrix::rotation(self.rotation * std::f64::consts::PI / 180.0))
            .then(Matrix::translation(self.viewport.0 / 2.0 + self.pan.0, self.viewport.1 / 2.0 + self.pan.1));
        if self.rotation % 90.0 == 0.0 { self.snap_to_pixels(m) } else { m }
    }

    /// `SnapToPixels`: puts the document's edges on device pixels (`Math.Floor(v * scaling + 0.5) / scaling`), at least
    /// one device pixel wide.
    fn snap_to_pixels(&self, m: Matrix) -> Matrix {
        let s = self.render_scaling;
        let snap = |v: f64| (v * s + 0.5).floor() / s;
        let (bl, bt, bw, bh) = m.transform_rect((0.0, 0.0, self.doc_width, self.doc_height));
        let (left, top) = (snap(bl), snap(bt));
        let width = (snap(bl + bw) - left).max(1.0 / s);
        let height = (snap(bt + bh) - top).max(1.0 / s);
        m.then(Matrix::translation(-bl, -bt)).then(Matrix::scale(width / bw, height / bh)).then(Matrix::translation(left, top))
    }

    pub fn doc_to_screen_point(&self, p: (f64, f64)) -> (f64, f64) {
        self.doc_to_screen().transform(p)
    }

    pub fn screen_to_doc(&self, p: (f64, f64)) -> (f64, f64) {
        self.doc_to_screen().invert().map(|m| m.transform(p)).unwrap_or(p)
    }

    /// The middle of the viewport.
    pub fn centre(&self) -> (f64, f64) {
        (self.viewport.0 / 2.0, self.viewport.1 / 2.0)
    }

    /// `ZoomAt`: zooms to `zoom` (clamped to 0.5% to 6400%) keeping the document point under `anchor` where it is.
    pub fn zoom_at(&mut self, zoom: f64, anchor: (f64, f64)) {
        let zoom = zoom.clamp(0.005, 64.0);
        let doc = self.screen_to_doc(anchor);
        self.zoom = zoom;
        let after = self.doc_to_screen_point(doc);
        self.pan = (self.pan.0 + anchor.0 - after.0, self.pan.1 + anchor.1 - after.1);
    }

    /// `ZoomStep`: the next zoom step up or down from the current zoom. Past the last step (the wheel and Fill Screen go
    /// further) the zoom stays where it is, where C# goes back to that step.
    pub fn zoom_step(&mut self, zoom_in: bool, anchor: (f64, f64)) {
        let next = if zoom_in {
            ZOOM_STEPS.iter().copied().find(|&z| z > self.zoom * 1.001).unwrap_or(self.zoom)
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|&z| z < self.zoom / 1.001).unwrap_or(self.zoom)
        };
        self.zoom_at(next, anchor);
    }

    /// `FitOnScreen`: the whole document with 20px around it, centred, not rotated.
    pub fn fit_on_screen(&mut self) {
        let (vw, vh) = self.viewport;
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let zoom = ((vw - 40.0) / self.doc_width).min((vh - 40.0) / self.doc_height);
        self.zoom = zoom.clamp(0.005, 16.0);
        self.pan = (0.0, 0.0);
        self.rotation = 0.0;
        self.needs_fit = false;
    }

    /// Whether one document pixel is one device pixel at a display `scale`, upright: the display tiles can be drawn as
    /// they are.
    pub fn one_to_one(&self, scale: f64) -> bool {
        self.rotation == 0.0 && (self.zoom * scale - 1.0).abs() < 1e-9
    }

    /// `FitInitial`: a large document shrinks to fit, a small one stays at 100%.
    pub fn fit_initial(&mut self) {
        self.fit_on_screen();
        self.zoom = self.zoom.min(1.0);
    }

    /// `FillScreen`.
    pub fn fill_screen(&mut self) {
        let zoom = (self.viewport.0 / self.doc_width).max(self.viewport.1 / self.doc_height);
        self.zoom = zoom.clamp(0.005, 64.0);
        self.pan = (0.0, 0.0);
    }

    /// `ActualPixels`.
    pub fn actual_pixels(&mut self) {
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
    }

    /// `UpdateViewport`: the canvas's size and scaling; the first layout with a size fits the document.
    pub fn set_viewport(&mut self, width: f64, height: f64, scaling: f64) {
        self.viewport = (width, height);
        self.render_scaling = scaling;
        if self.needs_fit && width > 0.0 && height > 0.0 {
            self.fit_initial();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rotated_view_does_not_draw_the_tiles_as_they_are() {
        let mut view = ViewState::new(100, 80);
        view.zoom = 0.5;
        assert!(view.one_to_one(2.0) && !view.one_to_one(1.0));
        view.rotation = 30.0;
        assert!(!view.one_to_one(2.0));
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn the_document_is_centred_and_scaled() {
        let mut v = ViewState::new(200, 100);
        v.viewport = (1000.0, 600.0);
        v.zoom = 2.0;
        assert!(close(v.doc_to_screen_point((0.0, 0.0)), (300.0, 200.0)));
        assert!(close(v.doc_to_screen_point((200.0, 100.0)), (700.0, 400.0)));
        assert!(close(v.screen_to_doc((500.0, 300.0)), (100.0, 50.0)));
    }

    #[test]
    fn edges_snap_to_device_pixels() {
        // 101 px wide at 100%: its centre puts the left edge on x = 449.5, which snaps to 450 (Floor(v + 0.5)).
        let mut v = ViewState::new(101, 51);
        v.viewport = (1000.0, 600.0);
        let (x, y) = v.doc_to_screen_point((0.0, 0.0));
        assert_eq!((x, y), (450.0, 275.0));
        let (r, b) = v.doc_to_screen_point((101.0, 51.0));
        assert_eq!((r, b), (551.0, 326.0));
        // At 150% the edges land on whole device pixels too.
        v.render_scaling = 1.5;
        v.zoom = 0.37;
        let (x, _) = v.doc_to_screen_point((0.0, 0.0));
        assert!(((x * 1.5) - (x * 1.5).round()).abs() < 1e-9);
        // A rotated view is not snapped.
        v.rotation = 30.0;
        v.render_scaling = 1.0;
        let raw = Matrix::translation(-50.5, -25.5)
            .then(Matrix::scale(0.37, 0.37))
            .then(Matrix::rotation(30f64.to_radians()))
            .then(Matrix::translation(500.0, 300.0));
        assert_eq!(v.doc_to_screen(), raw);
    }

    #[test]
    fn zoom_at_keeps_the_anchor_in_place() {
        let mut v = ViewState::new(400, 300);
        v.viewport = (800.0, 600.0);
        let anchor = (123.0, 456.0);
        let before = v.screen_to_doc(anchor);
        v.zoom_at(3.0, anchor);
        assert_eq!(v.zoom, 3.0);
        let after = v.doc_to_screen_point(before);
        assert!((after.0 - anchor.0).abs() < 1.0 && (after.1 - anchor.1).abs() < 1.0, "{after:?}");
        v.zoom_at(1000.0, anchor);
        assert_eq!(v.zoom, 64.0);
    }

    #[test]
    fn zoom_steps_go_to_the_next_level() {
        let mut v = ViewState::new(100, 100);
        v.zoom = 1.0;
        v.zoom_step(true, (0.0, 0.0));
        assert_eq!(v.zoom, 2.0);
        v.zoom = 0.7;
        v.zoom_step(false, (0.0, 0.0));
        assert_eq!(v.zoom, 0.6667);
        v.zoom = 32.0;
        v.zoom_step(true, (0.0, 0.0));
        assert_eq!(v.zoom, 32.0);
        v.zoom = 0.01;
        v.zoom_step(false, (0.0, 0.0));
        assert_eq!(v.zoom, 0.01);
        for (zoom, zoom_in) in [(50.0, true), (0.006, false)] {
            v.zoom = zoom;
            v.zoom_step(zoom_in, (0.0, 0.0));
            assert_eq!(v.zoom, zoom, "zooming never goes the other way");
        }
    }

    #[test]
    fn the_first_fit_shrinks_large_documents_only() {
        let mut big = ViewState::new(4000, 3000);
        big.set_viewport(1040.0, 790.0, 1.0);
        assert_eq!((big.zoom, big.needs_fit), (0.25, false));
        let mut small = ViewState::new(200, 100);
        small.set_viewport(1040.0, 780.0, 1.0);
        assert_eq!(small.zoom, 1.0);
        // Only the first layout fits.
        small.zoom = 3.0;
        small.set_viewport(500.0, 500.0, 1.0);
        assert_eq!(small.zoom, 3.0);
    }

    #[test]
    fn fill_and_actual_pixels() {
        let mut v = ViewState::new(400, 100);
        v.viewport = (800.0, 600.0);
        v.pan = (10.0, 10.0);
        v.fill_screen();
        assert_eq!((v.zoom, v.pan), (6.0, (0.0, 0.0)));
        v.actual_pixels();
        assert_eq!(v.zoom, 1.0);
    }
}
