//! Image comparer (`ShareX.Tools/Tools/ImageComparer`): the pixel comparison of two images (`ImageComparisonService`)
//! with its difference preview, and the slider's geometry (`ImageComparisonSlider`). The window is in `sharex-app`.

use crate::image_resizer::size_within;
use image::RgbaImage;

/// `MaxPreviewDimension` and `maxDiffPreviewDimension`: previews are at most this many pixels on their long side.
pub const MAX_PREVIEW_DIMENSION: u32 = 2048;

/// `ImageComparisonResult`: the difference preview (white where any pixel differs or only one image has pixels, black
/// elsewhere), and how many of the larger area's pixels match.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub diff: RgbaImage,
    pub matching_pixels: u64,
    pub total_pixels: u64,
}

impl Comparison {
    /// `SimilarityPercentage`.
    pub fn similarity(&self) -> f64 {
        if self.total_pixels > 0 { self.matching_pixels as f64 * 100.0 / self.total_pixels as f64 } else { 100.0 }
    }

    /// Whether the images are the same (`Math.Abs(similarity - 100) < 0.0001`), shown in green.
    pub fn identical(&self) -> bool {
        (self.similarity() - 100.0).abs() < 0.0001
    }
}

/// A pixel as Skia keeps it in a decoded bitmap (premultiplied), which is what the C# comparison compares: fully
/// transparent pixels match whatever their color.
fn premultiplied(p: [u8; 4]) -> u32 {
    let c = tiny_skia::ColorU8::from_rgba(p[0], p[1], p[2], p[3]).premultiply();
    u32::from_le_bytes([c.red(), c.green(), c.blue(), c.alpha()])
}

/// `ImageComparisonService.Compare`: the images are laid over each other from the top-left corner on the larger of
/// both sizes; pixels outside either image never match.
pub fn compare(image1: &RgbaImage, image2: &RgbaImage, max_preview: u32) -> Comparison {
    let width = image1.width().max(image2.width());
    let height = image1.height().max(image2.height());
    if width == 0 || height == 0 {
        return Comparison { diff: RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])), matching_pixels: 1, total_pixels: 1 };
    }
    let common_width = image1.width().min(image2.width());
    let common_height = image1.height().min(image2.height());
    let (preview_width, preview_height) = size_within(width, height, max_preview.max(1));
    let mut diff = RgbaImage::from_pixel(preview_width, preview_height, image::Rgba([0, 0, 0, 255]));
    let white = image::Rgba([255, 255, 255, 255]);
    let preview_x: Vec<u32> = (0..common_width).map(|x| (u64::from(x) * u64::from(preview_width) / u64::from(width)) as u32).collect();
    let first_extra_x = if common_width < width { (u64::from(common_width) * u64::from(preview_width) / u64::from(width)) as u32 } else { preview_width };
    let mut matching = 0u64;
    for py in 0..preview_height {
        let y_start = (u64::from(py) * u64::from(height)).div_ceil(u64::from(preview_height)) as u32;
        let y_end = (u64::from(py + 1) * u64::from(height)).div_ceil(u64::from(preview_height)) as u32;
        if y_end > common_height {
            for x in 0..preview_width {
                diff.put_pixel(x, py, white);
            }
        } else {
            for x in first_extra_x..preview_width {
                diff.put_pixel(x, py, white);
            }
        }
        for y in y_start..y_end.min(common_height) {
            for x in 0..common_width {
                if premultiplied(image1.get_pixel(x, y).0) == premultiplied(image2.get_pixel(x, y).0) {
                    matching += 1;
                } else {
                    diff.put_pixel(preview_x[x as usize], py, white);
                }
            }
        }
    }
    Comparison { diff, matching_pixels: matching, total_pixels: u64::from(width) * u64::from(height) }
}

/// `CreatePreviewBitmap`: the image itself when it fits [`MAX_PREVIEW_DIMENSION`], else scaled down to fit (linear).
pub fn preview(image: &RgbaImage) -> RgbaImage {
    let (w, h) = size_within(image.width(), image.height(), MAX_PREVIEW_DIMENSION);
    if (w, h) == image.dimensions() {
        return image.clone();
    }
    image::imageops::resize(image, w, h, image::imageops::FilterType::Triangle)
}

/// A rectangle in device independent pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// `GetImageBounds`: the larger of both image sizes fitted into `bounds` (`StretchDirection.Both`), centred, its edges
/// rounded to whole pixels. Both images are drawn into this rectangle.
pub fn image_bounds(bounds: RectF, size1: Option<(u32, u32)>, size2: Option<(u32, u32)>) -> RectF {
    let w = f64::from(size1.map_or(0, |s| s.0).max(size2.map_or(0, |s| s.0)));
    let h = f64::from(size1.map_or(0, |s| s.1).max(size2.map_or(0, |s| s.1)));
    if w <= 0.0 || h <= 0.0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width / w).min(bounds.height / h);
    let (width, height) = (w * scale, h * scale);
    let round = |v: f64| v.round_ties_even();
    let left = round(bounds.x + (bounds.width - width) / 2.0);
    let top = round(bounds.y + (bounds.height - height) / 2.0);
    let right = round(bounds.x + (bounds.width + width) / 2.0);
    let bottom = round(bounds.y + (bounds.height + height) / 2.0);
    RectF { x: left, y: top, width: (right - left).max(1.0), height: (bottom - top).max(1.0) }
}

/// `GetSliderX`.
pub fn slider_x(image_bounds: RectF, position: f64) -> f64 {
    (image_bounds.x + image_bounds.width * position).round_ties_even()
}

/// `UpdateSliderPosition`: the position under the pointer, 0..1 across the images.
pub fn slider_position(image_bounds: RectF, pointer_x: f64) -> f64 {
    if image_bounds.width <= 0.0 { 0.5 } else { ((pointer_x - image_bounds.x) / image_bounds.width).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba(c))
    }

    #[test]
    fn identical_images_match_fully() {
        let a = solid(10, 8, [1, 2, 3, 255]);
        let r = compare(&a, &a.clone(), MAX_PREVIEW_DIMENSION);
        assert_eq!((r.matching_pixels, r.total_pixels), (80, 80));
        assert!(r.identical());
        assert!(r.diff.pixels().all(|p| p.0 == [0, 0, 0, 255]));
    }

    #[test]
    fn differing_and_missing_pixels_are_white() {
        let a = solid(4, 2, [10, 10, 10, 255]);
        let mut b = solid(3, 3, [10, 10, 10, 255]);
        b.put_pixel(1, 0, image::Rgba([11, 10, 10, 255]));
        let r = compare(&a, &b, MAX_PREVIEW_DIMENSION);
        // 4 x 3 overall; 3 x 2 in common, of which one differs.
        assert_eq!((r.matching_pixels, r.total_pixels), (5, 12));
        assert_eq!(r.diff.dimensions(), (4, 3));
        let white = |x, y| r.diff.get_pixel(x, y).0 == [255, 255, 255, 255];
        assert!(white(1, 0) && !white(0, 0));
        // The column only image 1 has, and the row only image 2 has.
        assert!(white(3, 0) && white(3, 1));
        assert!(white(0, 2) && white(3, 2));
        assert!((r.similarity() - 41.666).abs() < 0.01);
    }

    #[test]
    fn transparent_pixels_match_whatever_their_color() {
        let a = solid(2, 2, [255, 0, 0, 0]);
        let b = solid(2, 2, [0, 255, 0, 0]);
        assert!(compare(&a, &b, MAX_PREVIEW_DIMENSION).identical());
    }

    #[test]
    fn large_images_get_a_scaled_difference_preview() {
        let a = solid(5000, 100, [0, 0, 0, 255]);
        let mut b = a.clone();
        b.put_pixel(4999, 99, image::Rgba([1, 0, 0, 255]));
        let r = compare(&a, &b, 2048);
        assert_eq!(r.diff.dimensions(), (2048, 41));
        assert_eq!(r.diff.get_pixel(2047, 40).0, [255, 255, 255, 255]);
        assert_eq!(r.matching_pixels, 499_999);
    }

    #[test]
    fn the_slider_fits_the_larger_image() {
        let bounds = RectF { x: 0.0, y: 0.0, width: 400.0, height: 300.0 };
        let b = image_bounds(bounds, Some((200, 100)), Some((100, 200)));
        assert_eq!(b, RectF { x: 50.0, y: 0.0, width: 300.0, height: 300.0 });
        assert_eq!(slider_x(b, 0.5), 200.0);
        assert_eq!(slider_position(b, 0.0), 0.0);
        assert_eq!(slider_position(b, 125.0), 0.25);
    }
}
