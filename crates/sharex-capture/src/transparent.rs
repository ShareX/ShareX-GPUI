//! Transparent window capture (`ShareX.ScreenCaptureLib/Screenshot_Transparent.cs`): the window is captured three
//! times over a background window put right under it, white, black and white again. Where the two whites agree, the
//! white and black captures give every pixel's alpha and colour ([`create_transparent_image`]), so the rounded corners
//! and, with Capture shadow, the window's shadow come out transparent. The result is cropped to what is not
//! transparent ([`auto_crop`]) and, without the shadow, the corners' shadow is cleared ([`trim_shadow`]).
//!
//! The platform part (the background window and the captures) is in `sys`; this is the pixel work, tested without a
//! screen.

use crate::PixelRect;
use image::{Rgba, RgbaImage};

/// `CreateTransparentImage`: each pixel's alpha from how much of the background shows through (the red channel over
/// black against over white), its colour from the black capture over that alpha. Pixels with no alpha stay transparent
/// black. `None` when the two captures are not the same size.
pub fn create_transparent_image(white: &RgbaImage, black: &RgbaImage) -> Option<RgbaImage> {
    if white.dimensions() != black.dimensions() {
        return None;
    }
    let mut result = RgbaImage::new(white.width(), white.height());
    for ((w, b), out) in white.pixels().zip(black.pixels()).zip(result.pixels_mut()) {
        let alpha = (b[0] as f64 - w[0] as f64 + 255.0) / 255.0;
        if alpha == 1.0 {
            *out = *w;
        } else if alpha > 0.0 {
            // `(byte)` truncates, as here.
            let c = |v: u8| (v as f64 / alpha) as u8;
            *out = Rgba([c(b[0]), c(b[1]), c(b[2]), (255.0 * alpha) as u8]);
        }
    }
    Some(result)
}

/// `FindAutoCropRectangle` (every side, not the same colour): the rectangle left once the border of the top left
/// pixel's colour (left and top) and of the bottom right pixel's (right and bottom) is cut away; a transparent pixel
/// matches any transparent pixel. The whole image when it is all one colour.
pub fn auto_crop_rect(image: &RgbaImage) -> PixelRect {
    let (w, h) = image.dimensions();
    let full = PixelRect { x: 0, y: 0, width: w, height: h };
    if w == 0 || h == 0 {
        return full;
    }
    let matcher = |x: u32, y: u32| {
        let c = *image.get_pixel(x, y);
        move |p: &Rgba<u8>| if c[3] == 0 { p[3] == 0 } else { *p == c }
    };
    let same = matcher(0, 0);
    let Some(left) = (0..w).find(|&x| (0..h).any(|y| !same(image.get_pixel(x, y)))) else { return full };
    let top = (0..h).find(|&y| (0..w).any(|x| !same(image.get_pixel(x, y)))).unwrap_or(0);
    let same = matcher(w - 1, h - 1);
    let right = (0..w).rev().find(|&x| (0..h).any(|y| !same(image.get_pixel(x, y)))).map_or(w, |x| x + 1);
    let bottom = (0..h).rev().find(|&y| (0..w).any(|x| !same(image.get_pixel(x, y)))).map_or(h, |y| y + 1);
    PixelRect { x: left as i32, y: top as i32, width: right.saturating_sub(left).max(1), height: bottom.saturating_sub(top).max(1) }
}

/// `AutoCropImage`: the image cut to [`auto_crop_rect`].
pub fn auto_crop(image: RgbaImage) -> RgbaImage {
    let r = auto_crop_rect(&image);
    if (r.x, r.y, r.width, r.height) == (0, 0, image.width(), image.height()) {
        return image;
    }
    image::imageops::crop_imm(&image, r.x as u32, r.y as u32, r.width, r.height).to_image()
}

/// `TrimShadow`: in each 10 x 10 corner, the pixels fainter than the shadow's edge are cleared, row by row from the
/// outside in, up to the first one that is not. Windows 11's corners are rounder and fainter (`windows11`).
pub fn trim_shadow(image: &mut RgbaImage, windows11: bool) {
    let (w, h) = image.dimensions();
    let corner = 10.min(w).min(h);
    if corner == 0 {
        return;
    }
    let (top_offset, bottom_offset) = if windows11 { (75, 123) } else { (200, 200) };
    let clear_run = |image: &mut RgbaImage, y: u32, xs: &mut dyn Iterator<Item = u32>, offset: u8| {
        for x in xs {
            if image.get_pixel(x, y)[3] < offset {
                image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            } else {
                break;
            }
        }
    };
    for i in 0..corner {
        clear_run(image, i, &mut (0..corner), top_offset);
        clear_run(image, i, &mut (w - corner..w).rev(), top_offset);
        let y = h - i - 1;
        clear_run(image, y, &mut (0..corner), bottom_offset);
        clear_run(image, y, &mut (w - corner..w).rev(), bottom_offset);
    }
}

/// `CopyOpaquePixels`: `source` (an earlier capture of the window, such as an annotated region) put onto `destination`
/// at `offset` as opaque pixels, except in its corner squares and its outer 2 px where `destination` is not opaque, so
/// the rounded corners and the translucent border keep their transparency.
pub fn copy_opaque_pixels(source: &RgbaImage, destination: &mut RgbaImage, offset: (i32, i32)) {
    const MAX_CORNER: u32 = 32;
    const EDGE: u32 = 2;
    let (sw, sh) = source.dimensions();
    let corner = MAX_CORNER.min(sw.min(sh) / 2);
    let area = PixelRect { x: offset.0, y: offset.1, width: sw, height: sh }.intersect(&PixelRect {
        x: 0,
        y: 0,
        width: destination.width(),
        height: destination.height(),
    });
    let Some(area) = area else { return };
    for y in area.y..area.bottom() {
        let sy = (y - offset.1) as u32;
        let corner_row = sy < corner || sy >= sh - corner;
        let edge_row = sy < EDGE || sy >= sh.saturating_sub(EDGE);
        for x in area.x..area.right() {
            let sx = (x - offset.0) as u32;
            let keep = edge_row || sx < EDGE || sx >= sw.saturating_sub(EDGE) || (corner_row && (sx < corner || sx >= sw - corner));
            let (dx, dy) = (x as u32, y as u32);
            if !keep || destination.get_pixel(dx, dy)[3] == 255 {
                let mut c = *source.get_pixel(sx, sy);
                c[3] = 255;
                destination.put_pixel(dx, dy, c);
            }
        }
    }
}

/// The rectangle captured for a window at `window` (`CaptureWindowTransparentCore`): with its shadow, grown by
/// `shadow_offset` on every side and kept to the monitors it then crosses.
pub fn capture_rect(window: PixelRect, shadow: bool, shadow_offset: i32, monitors: &[PixelRect]) -> PixelRect {
    if !shadow {
        return window;
    }
    let grown = PixelRect {
        x: window.x - shadow_offset,
        y: window.y - shadow_offset,
        width: (window.width as i64 + 2 * shadow_offset as i64).max(0) as u32,
        height: (window.height as i64 + 2 * shadow_offset as i64).max(0) as u32,
    };
    let screens = monitors.iter().filter(|m| m.intersect(&grown).is_some()).copied().reduce(|a, b| a.union(&b));
    screens.and_then(|s| grown.intersect(&s)).unwrap_or(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32, px: &[[u8; 4]]) -> RgbaImage {
        RgbaImage::from_raw(w, h, px.iter().flatten().copied().collect()).unwrap()
    }

    #[test]
    fn alpha_comes_from_white_against_black() {
        // Opaque red; a 50% black shadow (white shows 128, black shows 0); nothing (white 255, black 0).
        let white = img(3, 1, &[[255, 0, 0, 255], [128, 128, 128, 255], [255, 255, 255, 255]]);
        let black = img(3, 1, &[[255, 0, 0, 255], [0, 0, 0, 255], [0, 0, 0, 255]]);
        let t = create_transparent_image(&white, &black).unwrap();
        assert_eq!(t.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(t.get_pixel(1, 0).0, [0, 0, 0, 127]);
        assert_eq!(t.get_pixel(2, 0).0, [0, 0, 0, 0]);
        // Translucent blue at about 50%: over white (127, 127, 255), over black (0, 0, 128).
        let t = create_transparent_image(&img(1, 1, &[[127, 127, 255, 255]]), &img(1, 1, &[[0, 0, 128, 255]])).unwrap();
        assert_eq!(t.get_pixel(0, 0).0, [0, 0, 255, 128]);
        assert!(create_transparent_image(&img(1, 1, &[[0; 4]]), &RgbaImage::new(2, 1)).is_none());
    }

    #[test]
    fn auto_crop_cuts_the_transparent_border() {
        let mut image = RgbaImage::new(6, 5);
        image.put_pixel(2, 1, Rgba([1, 2, 3, 255]));
        image.put_pixel(4, 3, Rgba([1, 2, 3, 40]));
        assert_eq!(auto_crop_rect(&image), PixelRect { x: 2, y: 1, width: 3, height: 3 });
        assert_eq!(auto_crop(image).dimensions(), (3, 3));
        // All one colour: kept whole.
        assert_eq!(auto_crop_rect(&RgbaImage::new(4, 4)), PixelRect { x: 0, y: 0, width: 4, height: 4 });
        // An opaque border of the corner's colour is cut too.
        let mut image = RgbaImage::from_pixel(5, 5, Rgba([9, 9, 9, 255]));
        image.put_pixel(2, 2, Rgba([1, 1, 1, 255]));
        assert_eq!(auto_crop_rect(&image), PixelRect { x: 2, y: 2, width: 1, height: 1 });
    }

    #[test]
    fn trim_shadow_clears_faint_corner_pixels_up_to_the_window() {
        let mut image = RgbaImage::from_pixel(12, 12, Rgba([0, 0, 0, 255]));
        for x in 0..3 {
            image.put_pixel(x, 0, Rgba([0, 0, 0, 60]));
        }
        image.put_pixel(3, 0, Rgba([0, 0, 0, 100]));
        image.put_pixel(11, 11, Rgba([0, 0, 0, 100]));
        trim_shadow(&mut image, true);
        assert_eq!(image.get_pixel(2, 0)[3], 0);
        assert_eq!(image.get_pixel(3, 0)[3], 100, "the first pixel at least 75 stops the run");
        assert_eq!(image.get_pixel(11, 11)[3], 0, "bottom corners clear below 123 on Windows 11");
        let mut image = RgbaImage::from_pixel(12, 12, Rgba([0, 0, 0, 255]));
        image.put_pixel(0, 0, Rgba([0, 0, 0, 150]));
        trim_shadow(&mut image, false);
        assert_eq!(image.get_pixel(0, 0)[3], 0, "below 200 before Windows 11");
    }

    #[test]
    fn opaque_pixels_keep_the_transparent_corners_and_edge() {
        // 80 px: 32 px corner squares, an interior past them.
        let source = RgbaImage::from_pixel(80, 80, Rgba([200, 0, 0, 255]));
        let mut destination = RgbaImage::from_pixel(90, 90, Rgba([0, 0, 0, 0]));
        destination.put_pixel(1, 1, Rgba([5, 5, 5, 255]));
        copy_opaque_pixels(&source, &mut destination, (1, 1));
        // The edge stays transparent where the destination was; where it was opaque, the source's colour goes in.
        assert_eq!(destination.get_pixel(2, 1)[3], 0);
        assert_eq!(destination.get_pixel(1, 1).0, [200, 0, 0, 255]);
        // Inside, past the corner squares, the source is copied as opaque, transparent destination or not.
        assert_eq!(destination.get_pixel(41, 41).0, [200, 0, 0, 255]);
        assert_eq!(destination.get_pixel(41, 5).0, [200, 0, 0, 255], "a corner row between the corner squares");
        // Within a corner square but inside the edge, transparency is kept.
        assert_eq!(destination.get_pixel(10, 10)[3], 0);
    }

    #[test]
    fn the_shadow_grows_the_rectangle_within_the_monitors() {
        let window = PixelRect { x: 50, y: 50, width: 100, height: 100 };
        let monitors = [PixelRect { x: 0, y: 0, width: 1920, height: 1080 }];
        assert_eq!(capture_rect(window, false, 100, &monitors), window);
        assert_eq!(capture_rect(window, true, 100, &monitors), PixelRect { x: 0, y: 0, width: 250, height: 250 });
        let far = PixelRect { x: 5000, y: 0, width: 10, height: 10 };
        assert_eq!(capture_rect(far, true, 20, &monitors), far);
    }
}
