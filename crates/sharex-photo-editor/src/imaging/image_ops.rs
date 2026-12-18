//! General bitmap operations shared by commands and tools (`Imaging/ImageOps.cs`). The ones the core already had
//! (crop, resize, transform, quad mapping, opaque bounds, masks from images) are re-exported from where they live.
//!
//! `ImageOps.Convert` and `ToPremulArray`'s conversion have nothing to do here: every pixmap is already
//! premultiplied RGBA, the one format the C# code converts to.

use tiny_skia::Pixmap;

pub use crate::surface::{crop, opaque_bounds};
pub use crate::transforms::{quad_to_rect, rect_to_quad, resize_image_pixels as resize, transform_image as transform};

use crate::color::{self, Color, scale_pixel};
use crate::geometry::{Matrix, Point, PointI, RectI};
use crate::resample::{self, ResampleMethod};
use crate::surface::{Mask, new_pixmap};

/// `ImageOps.CreateBitmap`: a transparent pixmap of at least 1 x 1.
pub fn create_bitmap(width: i32, height: i32) -> Pixmap {
    new_pixmap(width, height)
}

/// `ImageOps.ToPremulArray`: the pixels as `0xAARRGGBB` values, row by row.
pub fn to_premul_array(pixmap: &Pixmap) -> Vec<u32> {
    pixmap.data().chunks_exact(4).map(color::load).collect()
}

/// `ImageOps.Flip`: the image mirrored left to right or top to bottom, at the same size.
pub fn flip(source: &Pixmap, horizontal: bool) -> Pixmap {
    let (w, h) = (source.width() as f32, source.height() as f32);
    let matrix = if horizontal {
        Matrix::new([-1.0, 0.0, w, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
    } else {
        Matrix::new([1.0, 0.0, 0.0, 0.0, -1.0, h, 0.0, 0.0, 1.0])
    };
    transform(source, &matrix, source.width() as i32, source.height() as i32, ResampleMethod::NearestNeighbor)
}

/// `ImageOps.ExtractMasked`: the pixels of `source` (placed at `source_offset` in the document) under the document
/// rectangle `rect`, each scaled by the mask's coverage. Pixels outside the source or the mask stay transparent.
pub fn extract_masked(source: &Pixmap, source_offset: PointI, mask: &Mask, rect: RectI) -> Pixmap {
    let mut result = new_pixmap(rect.width(), rect.height());
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let rw = result.width() as usize;
    for y in 0..rect.height() {
        let dy = rect.top + y;
        let sy = dy - source_offset.y;
        if dy < 0 || dy >= mask.height() || sy < 0 || sy >= sh {
            continue;
        }
        for x in 0..rect.width() {
            let dx = rect.left + x;
            let sx = dx - source_offset.x;
            if dx < 0 || dx >= mask.width() || sx < 0 || sx >= sw {
                continue;
            }
            let coverage = mask.get(dx, dy);
            if coverage == 0 {
                continue;
            }
            let si = (sy * sw + sx) as usize * 4;
            let p = scale_pixel(color::load(&source.data()[si..si + 4]), coverage as i32);
            let di = (y as usize * rw + x as usize) * 4;
            color::store(&mut result.data_mut()[di..di + 4], p);
        }
    }
    result
}

/// `ImageOps.EraseMasked`: erases the pixels of `target` (placed at `target_offset`) under the mask inside the
/// document rectangle `rect`, in proportion to the coverage.
pub fn erase_masked(target: &mut Pixmap, target_offset: PointI, mask: &Mask, rect: RectI) {
    let (tw, th) = (target.width() as i32, target.height() as i32);
    let data = target.data_mut();
    for dy in rect.top.max(0)..rect.bottom.min(mask.height()) {
        let ty = dy - target_offset.y;
        if ty < 0 || ty >= th {
            continue;
        }
        for dx in rect.left.max(0)..rect.right.min(mask.width()) {
            let tx = dx - target_offset.x;
            if tx < 0 || tx >= tw {
                continue;
            }
            let coverage = mask.get(dx, dy);
            if coverage == 0 {
                continue;
            }
            let i = (ty * tw + tx) as usize * 4;
            let p = scale_pixel(color::load(&data[i..i + 4]), 255 - coverage as i32);
            color::store(&mut data[i..i + 4], p);
        }
    }
}

/// `ImageOps.GetPixel`: the premultiplied pixel at a position, transparent outside.
pub fn get_pixel(pixmap: &Pixmap, x: i32, y: i32) -> u32 {
    if x < 0 || y < 0 || x >= pixmap.width() as i32 || y >= pixmap.height() as i32 {
        return 0;
    }
    let i = (y as usize * pixmap.width() as usize + x as usize) * 4;
    color::load(&pixmap.data()[i..i + 4])
}

/// `ImageOps.SampleAverage`: the average of a `size` x `size` square around a point (the premultiplied average,
/// returned straight), the Eyedropper's "3 by 3 Average" and so on. Transparent when nothing is under it.
pub fn sample_average(pixmap: &Pixmap, cx: i32, cy: i32, size: i32) -> Color {
    let half = size / 2;
    let (mut r, mut g, mut b, mut a) = (0f32, 0f32, 0f32, 0f32);
    let mut count = 0;
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    for y in cy - half..=cy - half + size - 1 {
        for x in cx - half..=cx - half + size - 1 {
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let p = get_pixel(pixmap, x, y);
            a += (p >> 24) as f32;
            r += ((p >> 16) & 0xFF) as f32;
            g += ((p >> 8) & 0xFF) as f32;
            b += (p & 0xFF) as f32;
            count += 1;
        }
    }
    if count == 0 || a <= 0.0 {
        return Color::TRANSPARENT;
    }
    // `(byte)Math.Clamp(x, 0, 255)` truncates.
    let ch = |c: f32| (c / a * 255.0).clamp(0.0, 255.0) as u8;
    Color::rgba(ch(r), ch(g), ch(b), (a / count as f32).clamp(0.0, 255.0) as u8)
}

/// `ImageOps.Rotate`: the image rotated about its centre into a canvas just large enough, antialiased and resampled
/// with Catmull-Rom, over `background` (transparent by default). Also returns where the old image's top-left corner
/// moved, as the offset of the new canvas.
pub fn rotate(source: &Pixmap, degrees: f32, background: Option<Color>) -> (Pixmap, Point) {
    let radians = degrees * std::f32::consts::PI / 180.0;
    let (cos, sin) = (radians.cos().abs(), radians.sin().abs());
    let (sw, sh) = (source.width() as f32, source.height() as f32);
    let width = (sw * cos + sh * sin - 0.001).ceil() as i32;
    let height = (sw * sin + sh * cos - 0.001).ceil() as i32;
    let matrix = Matrix::translation(-sw / 2.0, -sh / 2.0)
        .post_concat(&Matrix::rotation_degrees(degrees))
        .post_concat(&Matrix::translation(width as f32 / 2.0, height as f32 / 2.0));
    let offset = Point::new((width as f32 - sw) / 2.0, (height as f32 - sh) / 2.0);
    let mut result = create_bitmap(width, height);
    resample::clear(&mut result, background.unwrap_or(Color::TRANSPARENT));
    resample::draw_image(&mut result, source, &matrix, ResampleMethod::Bicubic.sampling(), true);
    (result, offset)
}

/// `ImageOps.ToMask`: alpha, or straight luminance times alpha, of every pixel.
pub fn to_mask(source: &Pixmap, use_alpha: bool) -> Mask {
    Mask::from_pixmap(source, use_alpha)
}

/// `ImageOps.MaskToGray`: a mask as an opaque grey image.
pub fn mask_to_gray(mask: &Mask) -> Pixmap {
    let mut result = create_bitmap(mask.width(), mask.height());
    for (px, &v) in result.data_mut().chunks_exact_mut(4).zip(mask.data()) {
        px.copy_from_slice(&[v, v, v, 255]);
    }
    result
}
