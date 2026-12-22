//! Image combiner (`legacy/ShareX.Tools/Tools/ImageCombiner`): put several images side by side or one under
//! another into one image.
//!
//! Only the tool's logic lives here; the window is built on top. The layout follows
//! `SkiaImageHelpers.CombineImages` (`legacy/ShareX.HelpersLib/Helpers/SkiaImageHelpers.Operations.cs`), which both
//! the window and the main window's "Combine images" menu call:
//!
//! - Images are placed in list order along the orientation, `space` pixels apart.
//! - With `wrap_after > 0`, a new row (horizontal) or column (vertical) starts after every `wrap_after` images, `space`
//!   pixels after the tallest (widest) image of the previous one. Without it, all images share one row or column.
//! - Alignment works across the orientation, inside the row's (column's) largest size: top/left, centre (`size / 2 -
//!   image / 2`, both halves truncated as in C# integer division) or bottom/right.
//! - The output is the union of the placed rectangles. It starts transparent; with `auto_fill_background`, it is
//!   first cleared to the bottom-right pixel of the first image. Each image is then drawn at its own size with
//!   source-over blending.
//! - Files that cannot be decoded are skipped. Fewer than two decoded images give no output.

use std::path::Path;

use image::RgbaImage;

/// `ImageCombinerOrientation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    #[default]
    Vertical,
}

/// `ImageCombinerAlignment`: across the orientation, so `LeftOrTop` is top for a horizontal combine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    LeftOrTop,
    Center,
    RightOrBottom,
}

impl Alignment {
    pub const ALL: [Alignment; 3] = [Alignment::LeftOrTop, Alignment::Center, Alignment::RightOrBottom];

    /// The combo box index (`SelectedAlignmentIndex`), clamped to 0..=2 like `Math.Clamp`.
    pub fn from_index(index: usize) -> Self {
        Self::ALL[index.min(2)]
    }
}

/// `ImageCombinerOptions`, with legacy's defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CombineOptions {
    pub orientation: Orientation,
    pub alignment: Alignment,
    pub space: u32,
    pub wrap_after: u32,
    pub auto_fill_background: bool,
}

impl Default for CombineOptions {
    fn default() -> Self {
        Self { orientation: Orientation::Vertical, alignment: Alignment::LeftOrTop, space: 0, wrap_after: 0, auto_fill_background: true }
    }
}

/// The window's `NumericUpDown` limit for Spacing and for Wrap after, which share it.
pub const MAX_SPACE: u32 = 1000;

/// Where each image goes: its top-left corner in the output, and the output's size.
pub fn layout(sizes: &[(u32, u32)], options: &CombineOptions) -> (Vec<(i64, i64)>, (u32, u32)) {
    let space = options.space as i64;
    let wrap = options.wrap_after as usize;
    let horizontal = options.orientation == Orientation::Horizontal;
    // The size across the orientation: height for a horizontal combine, width for a vertical one.
    let across = |s: &(u32, u32)| if horizontal { s.1 as i64 } else { s.0 as i64 };
    let along = |s: &(u32, u32)| if horizontal { s.0 as i64 } else { s.1 as i64 };

    let mut positions = Vec::with_capacity(sizes.len());
    // (along, across) of the next image's slot.
    let (mut pos_along, mut pos_across) = (0i64, 0i64);
    let mut current = 0i64;
    for (i, size) in sizes.iter().enumerate() {
        if wrap > 0 {
            if i % wrap == 0 {
                if i > 0 {
                    pos_along = 0;
                    pos_across += current + space;
                }
                current = sizes[i..].iter().take(wrap).map(across).max().unwrap_or(0);
            }
        } else if i == 0 {
            current = sizes.iter().map(across).max().unwrap_or(0);
        }
        let offset = match options.alignment {
            Alignment::LeftOrTop => 0,
            Alignment::Center => current / 2 - across(size) / 2,
            Alignment::RightOrBottom => current - across(size),
        };
        let (a, b) = (pos_along, pos_across + offset);
        positions.push(if horizontal { (a, b) } else { (b, a) });
        pos_along += along(size) + space;
    }

    // `Rectangle.Combine`: the union of the placed rectangles.
    if sizes.is_empty() {
        return (positions, (0, 0));
    }
    let left = positions.iter().map(|p| p.0).min().unwrap_or(0);
    let top = positions.iter().map(|p| p.1).min().unwrap_or(0);
    let right = positions.iter().zip(sizes).map(|(p, s)| p.0 + s.0 as i64).max().unwrap_or(0);
    let bottom = positions.iter().zip(sizes).map(|(p, s)| p.1 + s.1 as i64).max().unwrap_or(0);
    (positions, ((right - left).max(0) as u32, (bottom - top).max(0) as u32))
}

/// `CombineImages(List<SKBitmap>, ...)`. Returns nothing for fewer than two images, as the file overload does.
pub fn combine(images: &[RgbaImage], options: &CombineOptions) -> Option<RgbaImage> {
    if images.len() < 2 {
        return None;
    }
    let sizes: Vec<(u32, u32)> = images.iter().map(|i| i.dimensions()).collect();
    let (positions, (width, height)) = layout(&sizes, options);
    if width == 0 || height == 0 {
        return None;
    }
    let mut output = RgbaImage::new(width, height);
    if options.auto_fill_background {
        let first = &images[0];
        if first.width() > 0 && first.height() > 0 {
            // `SKCanvas.Clear` replaces the pixels, so a translucent colour stays translucent.
            let colour = *first.get_pixel(first.width() - 1, first.height() - 1);
            output.pixels_mut().for_each(|p| *p = colour);
        }
    }
    // The canvas is drawn in the bitmap's own space, so rectangles left or above the union are clipped as in legacy.
    for (image, &(x, y)) in images.iter().zip(&positions) {
        draw_over(&mut output, image, x, y);
    }
    Some(output)
}

/// Source-over drawing of `src` at `(x, y)`, clipped to `dst`. An opaque pixel is copied; a translucent one is
/// blended in straight alpha and rounded, so an opaque background stays fully opaque.
fn draw_over(dst: &mut RgbaImage, src: &RgbaImage, x: i64, y: i64) {
    for (sx, sy, s) in src.enumerate_pixels() {
        let (dx, dy) = (x + sx as i64, y + sy as i64);
        if dx < 0 || dy < 0 || dx >= dst.width() as i64 || dy >= dst.height() as i64 {
            continue;
        }
        let d = dst.get_pixel_mut(dx as u32, dy as u32);
        *d = blend(*d, *s);
    }
}

fn blend(d: image::Rgba<u8>, s: image::Rgba<u8>) -> image::Rgba<u8> {
    let sa = s[3] as u32;
    if sa == 255 {
        return s;
    }
    if sa == 0 {
        return d;
    }
    let da = d[3] as u32;
    // Alpha times 255, so the sums stay in integers until the final rounding.
    let out_a255 = sa * 255 + da * (255 - sa);
    if out_a255 == 0 {
        return image::Rgba([0, 0, 0, 0]);
    }
    let channel = |i: usize| {
        let c = s[i] as u32 * sa * 255 + d[i] as u32 * da * (255 - sa);
        ((c + out_a255 / 2) / out_a255) as u8
    };
    image::Rgba([channel(0), channel(1), channel(2), ((out_a255 + 127) / 255) as u8])
}

/// `CombineImages(IEnumerable<string>, ...)`: decode each file, skip the ones that fail, and combine the rest.
pub fn combine_files(files: &[impl AsRef<Path>], options: &CombineOptions) -> Option<RgbaImage> {
    let images: Vec<RgbaImage> = files.iter().filter_map(|f| crate::image_converter::load_image(f.as_ref())).collect();
    combine(&images, options)
}

/// `CanCombine`: two or more images and nothing running.
pub fn can_combine(count: usize, busy: bool) -> bool {
    count > 1 && !busy
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(c))
    }

    fn opts(orientation: Orientation, alignment: Alignment, space: u32, wrap_after: u32) -> CombineOptions {
        CombineOptions { orientation, alignment, space, wrap_after, auto_fill_background: false }
    }

    #[test]
    fn defaults_match_legacy() {
        let o = CombineOptions::default();
        assert_eq!(o.orientation, Orientation::Vertical);
        assert_eq!(o.alignment, Alignment::LeftOrTop);
        assert_eq!((o.space, o.wrap_after), (0, 0));
        assert!(o.auto_fill_background);
    }

    #[test]
    fn vertical_stacks_with_spacing_and_alignment() {
        let sizes = [(10, 4), (6, 3), (7, 2)];
        let (p, size) = layout(&sizes, &opts(Orientation::Vertical, Alignment::LeftOrTop, 2, 0));
        assert_eq!(p, vec![(0, 0), (0, 6), (0, 11)]);
        assert_eq!(size, (10, 13));
        let (p, _) = layout(&sizes, &opts(Orientation::Vertical, Alignment::Center, 0, 0));
        // 10 / 2 - 6 / 2 = 2 and 10 / 2 - 7 / 2 = 2 (C# integer division).
        assert_eq!(p, vec![(0, 0), (2, 4), (2, 7)]);
        let (p, _) = layout(&sizes, &opts(Orientation::Vertical, Alignment::RightOrBottom, 0, 0));
        assert_eq!(p, vec![(0, 0), (4, 4), (3, 7)]);
    }

    #[test]
    fn horizontal_lays_out_a_row() {
        let sizes = [(4, 10), (3, 5)];
        let (p, size) = layout(&sizes, &opts(Orientation::Horizontal, Alignment::RightOrBottom, 1, 0));
        assert_eq!(p, vec![(0, 0), (5, 5)]);
        assert_eq!(size, (8, 10));
    }

    #[test]
    fn wrap_after_starts_new_rows_sized_by_their_own_tallest() {
        let sizes = [(4, 3), (4, 5), (4, 2), (4, 1), (4, 4)];
        let (p, size) = layout(&sizes, &opts(Orientation::Horizontal, Alignment::LeftOrTop, 1, 2));
        // Row 1 is 5 tall, row 2 is 2 tall, row 3 holds the last image.
        assert_eq!(p, vec![(0, 0), (5, 0), (0, 6), (5, 6), (0, 9)]);
        assert_eq!(size, (9, 13));
        let (p, size) = layout(&sizes, &opts(Orientation::Vertical, Alignment::LeftOrTop, 0, 3));
        assert_eq!(p, vec![(0, 0), (0, 3), (0, 8), (4, 0), (4, 1)]);
        assert_eq!(size, (8, 10));
    }

    #[test]
    fn combine_draws_each_image_and_fills_from_the_first_ones_corner() {
        let mut first = solid(2, 2, [255, 0, 0, 255]);
        first.put_pixel(1, 1, Rgba([0, 0, 255, 255]));
        let second = solid(1, 1, [0, 255, 0, 255]);
        let mut o = opts(Orientation::Horizontal, Alignment::LeftOrTop, 1, 0);
        let out = combine(&[first.clone(), second.clone()], &o).unwrap();
        assert_eq!(out.dimensions(), (4, 2));
        assert_eq!(*out.get_pixel(0, 0), Rgba([255, 0, 0, 255]));
        assert_eq!(*out.get_pixel(3, 0), Rgba([0, 255, 0, 255]));
        assert_eq!(*out.get_pixel(2, 0), TRANSPARENT);
        assert_eq!(*out.get_pixel(3, 1), TRANSPARENT);
        o.auto_fill_background = true;
        let out = combine(&[first, second], &o).unwrap();
        assert_eq!(*out.get_pixel(2, 0), Rgba([0, 0, 255, 255]));
        assert_eq!(*out.get_pixel(3, 1), Rgba([0, 0, 255, 255]));
    }

    #[test]
    fn translucent_images_blend_over_the_background() {
        let first = solid(1, 1, [255, 255, 255, 255]);
        let second = solid(1, 1, [0, 0, 0, 128]);
        let mut o = opts(Orientation::Vertical, Alignment::LeftOrTop, 0, 0);
        o.auto_fill_background = true;
        let out = combine(&[first, second], &o).unwrap();
        let p = out.get_pixel(0, 1);
        assert_eq!(p[3], 255);
        assert!((126..=128).contains(&p[0]), "{p:?}");
    }

    #[test]
    fn translucent_over_transparent_keeps_its_colour() {
        assert_eq!(blend(TRANSPARENT, Rgba([10, 20, 30, 40])), Rgba([10, 20, 30, 40]));
        assert_eq!(blend(Rgba([1, 2, 3, 4]), TRANSPARENT), Rgba([1, 2, 3, 4]));
    }

    #[test]
    fn fewer_than_two_images_give_nothing() {
        assert!(combine(&[solid(1, 1, [0; 4])], &CombineOptions::default()).is_none());
        assert!(combine(&[], &CombineOptions::default()).is_none());
    }

    #[test]
    fn unreadable_files_are_skipped() {
        let dir = sharex_test_support::temp_dir("combiner");
        let a = dir.join("a.png");
        let b = dir.join("b.png");
        let bad = dir.join("bad.png");
        solid(2, 1, [1, 2, 3, 255]).save(&a).unwrap();
        solid(3, 1, [4, 5, 6, 255]).save(&b).unwrap();
        std::fs::write(&bad, b"not an image").unwrap();
        let out = combine_files(&[&a, &bad, &b], &CombineOptions::default()).unwrap();
        assert_eq!(out.dimensions(), (3, 2));
        assert!(combine_files(&[&a, &bad], &CombineOptions::default()).is_none());
    }

    #[test]
    fn alignment_index_is_clamped() {
        assert_eq!(Alignment::from_index(1), Alignment::Center);
        assert_eq!(Alignment::from_index(9), Alignment::RightOrBottom);
        assert!(can_combine(2, false) && !can_combine(1, false) && !can_combine(3, true));
    }
}
