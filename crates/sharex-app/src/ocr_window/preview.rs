//! The OCR window's image preview (`ShareX.Tools/Controls/OCRPreview.cs`) without the window: where the image goes for
//! a zoom and pan, zooming around the pointer, and which recognized region is under a point. Sizes are in window units;
//! one image pixel is one unit at 100% zoom, as for a 96 DPI bitmap.

/// The fitted image keeps clear of this space (left, top, right, bottom): the toolbar sits over the bottom edge.
/// A zoomed image can fill it. `Padding="28,28,28,84"`.
pub const PADDING: [f32; 4] = [28.0, 28.0, 28.0, 84.0];
/// Small captures such as a single button are enlarged so they are readable, but not so much they turn to blocks.
const MAX_FIT_ZOOM: f32 = 4.0;
/// Zooming in stops when one image pixel is this many units wide.
const MAX_ZOOM_SCALE: f32 = 32.0;
pub const WHEEL_ZOOM_FACTOR: f32 = 1.25;
/// A press that moves further than this is a drag, not a click.
pub const CLICK_MOVE_TOLERANCE: f32 = 4.0;
pub const IMAGE_CORNER_RADIUS: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.width && y <= self.y + self.height
    }
}

/// Where the image is drawn and at what scale, and the pan that gives that position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub image: Rect,
    pub scale: f32,
    pub pan: (f32, f32),
}

/// The zoom relative to the fitted size and how far the image is moved from the centre of the content area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub pan: (f32, f32),
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, pan: (0.0, 0.0) }
    }
}

fn content(bounds: (f32, f32)) -> Rect {
    let [l, t, r, b] = PADDING;
    Rect { x: l, y: t, width: bounds.0 - l - r, height: bounds.1 - t - b }
}

fn centered_top_left(bounds: (f32, f32), size: (f32, f32)) -> (f32, f32) {
    let c = content(bounds);
    (c.x + (c.width - size.0) / 2.0, c.y + (c.height - size.1) / 2.0)
}

/// An image smaller than the content area is centred in it; a larger one is kept covering it, so dragging stops at
/// the image edges.
fn clamp_axis(position: f32, length: f32, start: f32, end: f32) -> f32 {
    if length <= end - start { start + (end - start - length) / 2.0 } else { position.clamp(end - length, start) }
}

/// `TryGetLayout`: places an `image` sized image in a control of `bounds` for a zoom and pan.
pub fn layout(image: (f32, f32), bounds: (f32, f32), zoom: f32, pan: (f32, f32)) -> Option<Layout> {
    let c = content(bounds);
    if image.0 <= 0.0 || image.1 <= 0.0 || c.width <= 0.0 || c.height <= 0.0 {
        return None;
    }
    let fit = (c.width / image.0).min(c.height / image.1).min(MAX_FIT_ZOOM);
    let scale = fit * zoom;
    let size = (image.0 * scale, image.1 * scale);
    let centered = centered_top_left(bounds, size);
    let x = clamp_axis(centered.0 + pan.0, size.0, c.x, c.x + c.width);
    let y = clamp_axis(centered.1 + pan.1, size.1, c.y, c.y + c.height);
    Some(Layout { image: Rect { x, y, width: size.0, height: size.1 }, scale, pan: (x - centered.0, y - centered.1) })
}

impl View {
    pub fn layout(&self, image: (f32, f32), bounds: (f32, f32)) -> Option<Layout> {
        layout(image, bounds, self.zoom, self.pan)
    }

    /// `ZoomAt`: zooms by `factor` while the image point under `point` stays where it is, between the fitted size and
    /// 32 units a pixel. Returns whether anything changed.
    pub fn zoom_at(&mut self, image: (f32, f32), bounds: (f32, f32), point: (f32, f32), factor: f32) -> bool {
        let Some(current) = self.layout(image, bounds) else { return false };
        let fit = current.scale / self.zoom;
        let zoom = (self.zoom * factor).clamp(1.0, (MAX_ZOOM_SCALE / fit).max(1.0));
        if zoom == self.zoom {
            return false;
        }
        let scale = fit * zoom;
        let image_point = ((point.0 - current.image.x) / current.scale, (point.1 - current.image.y) / current.scale);
        let top_left = (point.0 - image_point.0 * scale, point.1 - image_point.1 * scale);
        let centered = centered_top_left(bounds, (image.0 * scale, image.1 * scale));
        let pan = (top_left.0 - centered.0, top_left.1 - centered.1);
        let Some(next) = layout(image, bounds, zoom, pan) else { return false };
        self.zoom = zoom;
        self.pan = next.pan;
        true
    }

    /// The pan for a drag that started at `start_pan` and moved by `delta`, kept inside the image edges.
    pub fn drag(&mut self, image: (f32, f32), bounds: (f32, f32), start_pan: (f32, f32), delta: (f32, f32)) {
        if let Some(next) = layout(image, bounds, self.zoom, (start_pan.0 + delta.0, start_pan.1 + delta.1)) {
            self.pan = next.pan;
        }
    }
}

/// `HitTestRegion`: the first region whose bounds hold the point, in image pixels.
pub fn hit_test(regions: &[sharex_ocr::OcrTextRegion], layout: &Layout, point: (f32, f32)) -> Option<usize> {
    if !layout.image.contains(point.0, point.1) {
        return None;
    }
    let x = (point.0 - layout.image.x) / layout.scale;
    let y = (point.1 - layout.image.y) / layout.scale;
    regions.iter().position(|r| r.bounds.contains(x, y))
}

/// `UpdateCursor`: a hand shows that the image can be dragged or that the region under the pointer can be clicked.
/// While dragging, the move cursor shows, as C#'s `SizeAll` ([`sharex_ui::cursor::size_all`]).
pub fn cursor(dragging: bool, zoomed: bool, over_region: bool) -> gpui::CursorStyle {
    if dragging {
        sharex_ui::cursor::size_all()
    } else if zoomed || over_region {
        gpui::CursorStyle::PointingHand
    } else {
        gpui::CursorStyle::Arrow
    }
}

/// `IsClickDistance`.
pub fn is_click_distance(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= CLICK_MOVE_TOLERANCE && (a.1 - b.1).abs() <= CLICK_MOVE_TOLERANCE
}

/// The scan line's place, 0 at the top and 1 at the bottom: 1.4 s each way, back and forth, eased in and out
/// (`Duration="0:0:1.4"`, `PlaybackDirection="Alternate"`, `SineEaseInOut`).
pub fn scan_position(elapsed_seconds: f32) -> f32 {
    let cycle = elapsed_seconds / 1.4;
    let t = cycle.fract();
    let t = if (cycle as u64) % 2 == 1 { 1.0 - t } else { t };
    (1.0 - (t * std::f32::consts::PI).cos()) / 2.0
}

/// The height of the scan line's glow: a quarter of the image, from 8 to 56.
pub fn scan_glow(image_height: f32) -> f32 {
    (image_height / 4.0).clamp(8.0, 56.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_ocr::{OcrTextRegion, Point};

    const BOUNDS: (f32, f32) = (656.0, 584.0);

    #[test]
    fn a_small_image_is_enlarged_up_to_four_times_and_centred() {
        // Content 600 x 472; a 100 x 50 image fits 4x.
        let l = layout((100.0, 50.0), BOUNDS, 1.0, (0.0, 0.0)).unwrap();
        assert_eq!(l.scale, 4.0);
        assert_eq!(l.image, Rect { x: 128.0, y: 164.0, width: 400.0, height: 200.0 });
        // A large image fits the content; a pan does nothing to an image that fits.
        let l = layout((1200.0, 472.0), BOUNDS, 1.0, (50.0, 50.0)).unwrap();
        assert_eq!(l.scale, 0.5);
        assert_eq!(l.pan, (0.0, 0.0));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_stops_at_the_limits() {
        let image = (600.0, 472.0);
        let mut view = View::default();
        let before = view.layout(image, BOUNDS).unwrap();
        let point = (100.0, 100.0);
        let image_point = ((point.0 - before.image.x) / before.scale, (point.1 - before.image.y) / before.scale);
        assert!(view.zoom_at(image, BOUNDS, point, WHEEL_ZOOM_FACTOR));
        let after = view.layout(image, BOUNDS).unwrap();
        assert!((after.image.x + image_point.0 * after.scale - point.0).abs() < 1e-3);
        assert!((after.image.y + image_point.1 * after.scale - point.1).abs() < 1e-3);
        // Not below the fitted size, not past 32 units a pixel.
        let mut view = View::default();
        assert!(!view.zoom_at(image, BOUNDS, point, 0.8));
        for _ in 0..40 {
            view.zoom_at(image, BOUNDS, point, WHEEL_ZOOM_FACTOR);
        }
        assert_eq!(view.zoom, 32.0);
    }

    #[test]
    fn a_zoomed_image_drags_only_as_far_as_its_edges() {
        let image = (600.0, 472.0);
        let mut view = View { zoom: 2.0, pan: (0.0, 0.0) };
        view.drag(image, BOUNDS, (0.0, 0.0), (10_000.0, 0.0));
        let l = view.layout(image, BOUNDS).unwrap();
        assert_eq!(l.image.x, PADDING[0]);
        view.drag(image, BOUNDS, (0.0, 0.0), (-10_000.0, 0.0));
        let l = view.layout(image, BOUNDS).unwrap();
        assert_eq!(l.image.x + l.image.width, BOUNDS.0 - PADDING[2]);
    }

    #[test]
    fn regions_are_found_in_image_pixels() {
        let region = |l: f32, t: f32, r: f32, b: f32| OcrTextRegion::new([Point::new(l, t), Point::new(r, t), Point::new(r, b), Point::new(l, b)], "x".into(), 1.0);
        let regions = [region(10.0, 10.0, 40.0, 20.0), region(50.0, 10.0, 90.0, 20.0)];
        let l = layout((100.0, 50.0), BOUNDS, 1.0, (0.0, 0.0)).unwrap();
        // Scale 4, image at (128, 164).
        assert_eq!(hit_test(&regions, &l, (128.0 + 60.0 * 4.0, 164.0 + 15.0 * 4.0)), Some(1));
        assert_eq!(hit_test(&regions, &l, (128.0 + 45.0 * 4.0, 164.0 + 15.0 * 4.0)), None);
        assert_eq!(hit_test(&regions, &l, (10.0, 10.0)), None);
    }

    #[test]
    fn the_scan_line_goes_down_and_back() {
        assert_eq!(scan_position(0.0), 0.0);
        assert!((scan_position(0.7) - 0.5).abs() < 1e-5);
        assert!((scan_position(1.4 - 1e-4) - 1.0).abs() < 1e-3);
        assert!((scan_position(2.1) - 0.5).abs() < 1e-4);
        assert!(scan_position(2.8 - 1e-4) < 1e-3);
        assert_eq!(scan_glow(10.0), 8.0);
        assert_eq!(scan_glow(1000.0), 56.0);
    }

    #[test]
    fn dragging_the_preview_shows_the_move_cursor() {
        assert_eq!(cursor(true, true, false), sharex_ui::cursor::size_all());
        assert_eq!(cursor(false, true, false), gpui::CursorStyle::PointingHand);
        assert_eq!(cursor(false, false, true), gpui::CursorStyle::PointingHand);
        assert_eq!(cursor(false, false, false), gpui::CursorStyle::Arrow);
    }

    #[test]
    fn clicks_allow_a_little_movement() {
        assert!(is_click_distance((0.0, 0.0), (4.0, -4.0)));
        assert!(!is_click_distance((0.0, 0.0), (4.5, 0.0)));
    }
}
