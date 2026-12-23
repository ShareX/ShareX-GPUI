//! Lines a pen one pixel wide draws, for the canvases that draw grids, guides and rulers (the Photo and Pixel
//! editors), and filled polygons.

use gpui::{fill, point, px, size, Bounds, Hsla, PathBuilder, Pixels, Point, Window};
use sharex_theme::Rgba8;

/// A 1px line centred on `center` (window coordinates across the line) from `start` for `length` along it, as
/// Avalonia's `DrawLine` with a 1px pen antialiases it: each device pixel it overlaps gets the color at the part it
/// covers, so a line on a whole coordinate shows as two pixels at half strength.
pub fn line(window: &mut Window, vertical: bool, center: f32, start: f32, length: f32, color: Rgba8) {
    if length <= 0.0 {
        return;
    }
    let scale = window.scale_factor();
    for (pixel, cover) in coverage(center, scale) {
        let c = Rgba8 { a: (color.a as f32 * cover).round() as u8, ..color };
        let across = px(pixel / scale);
        let width = px(1.0 / scale);
        let b = if vertical {
            Bounds::new(point(across, px(start)), size(width, px(length)))
        } else {
            Bounds::new(point(px(start), across), size(px(length), width))
        };
        window.paint_quad(fill(b, crate::hsla(c)));
    }
}

/// Fills the polygon with these corners, in window coordinates.
pub fn fill_polygon(window: &mut Window, corners: &[Point<Pixels>], color: impl Into<Hsla>) {
    let mut path = PathBuilder::fill();
    path.add_polygon(corners, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, color.into());
    }
}

/// The device pixels a 1px line centred on `center` (logical) covers across, and how much of each.
fn coverage(center: f32, scale: f32) -> Vec<(f32, f32)> {
    let (lo, hi) = ((center - 0.5) * scale, (center + 0.5) * scale);
    let mut out = Vec::new();
    let mut pixel = lo.floor();
    while pixel < hi {
        let cover = (hi.min(pixel + 1.0) - lo.max(pixel)).clamp(0.0, 1.0);
        if cover > 0.0 {
            out.push((pixel, cover));
        }
        pixel += 1.0;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::coverage;

    #[test]
    fn a_line_covers_the_device_pixels_under_it() {
        // On a pixel centre at 100%: one whole pixel.
        assert_eq!(coverage(10.5, 1.0), vec![(10.0, 1.0)]);
        // On a whole coordinate: two halves.
        assert_eq!(coverage(10.0, 1.0), vec![(9.0, 0.5), (10.0, 0.5)]);
        // At 150% a line is a pixel and a half wide.
        assert_eq!(coverage(10.5, 1.5), vec![(15.0, 1.0), (16.0, 0.5)]);
    }
}
