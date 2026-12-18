//! GPU-side pieces of the editor canvas: the base image split into tiles, and the CPU-rendered annotation
//! layer uploaded as an image.

use gpui::{Bounds, Pixels, RenderImage, Window};
use image::RgbaImage;
use std::mem::MaybeUninit;
use std::sync::Arc;

/// Tile size for the base image. Tiles keep each texture well under GPU limits (8192+ on desktop GPUs) while letting
/// single-monitor 4K captures upload as one texture without splitting or copying pre-built BGRA bytes.
pub const TILE: u32 = 4096;

pub struct ImageTile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub image: Arc<RenderImage>,
}

/// Checks that `(x, y, w, h)` fits within `(src_w, src_h)` and returns `(row_bytes, total_bytes)` without overflow.
fn checked_bgra_rect_len(src_w: u32, src_h: u32, x: u32, y: u32, w: u32, h: u32) -> Option<(usize, usize)> {
    let end_x = x.checked_add(w)?;
    let end_y = y.checked_add(h)?;
    if end_x > src_w || end_y > src_h {
        return None;
    }
    let row_len = (w as usize).checked_mul(4)?;
    let len = row_len.checked_mul(h as usize)?;
    Some((row_len, len))
}

/// Converts a straight RGBA image region to a GPUI image (BGRA), returning `None` if the rectangle is out of bounds
/// or its byte count overflows.
pub fn try_render_image(rgba: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let (_, len) = checked_bgra_rect_len(rgba.width(), rgba.height(), x, y, w, h)?;
    let mut data = Vec::with_capacity(len);
    if len > 0 {
        to_bgra_rows_uninit(rgba, x, y, w, &mut data.spare_capacity_mut()[..len]);
        // SAFETY: `checked_bgra_rect_len` verified the bounds and `len = w * h * 4`, and `to_bgra_rows_uninit` writes
        // every byte in `0..len`.
        unsafe { data.set_len(len) };
    }
    Some(bgra_image(w, h, data))
}

/// Converts a straight RGBA image region to a GPUI image (BGRA).
pub fn render_image(rgba: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Arc<RenderImage> {
    try_render_image(rgba, x, y, w, h).expect("render_image: rectangle out of bounds or byte count overflow")
}

/// Wraps `w` x `h` BGRA pixels as a GPUI image.
pub fn bgra_image(w: u32, h: u32, data: Vec<u8>) -> Arc<RenderImage> {
    let buffer = RgbaImage::from_raw(w, h, data).unwrap();
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

/// Writes the BGRA pixels of the `w` pixels wide rectangle of `rgba` whose top-left is `(x, y)` into `out`, as many
/// rows as `out` holds, without requiring `out` to be zero-initialized first.
fn to_bgra_rows_uninit(rgba: &RgbaImage, x: u32, y: u32, w: u32, out: &mut [MaybeUninit<u8>]) {
    if w == 0 || out.is_empty() {
        return;
    }
    let row_len = (w as usize).checked_mul(4).expect("row byte count overflow");
    assert_eq!(out.len() % row_len, 0, "output slice must hold whole rows");
    let rows = out.len() / row_len;
    let end_x = x.checked_add(w).expect("source x + width overflow");
    let end_y = (y as usize).checked_add(rows).expect("source y + rows overflow");
    assert!(end_x <= rgba.width() && end_y <= rgba.height() as usize, "source rectangle out of bounds");
    let stride = (rgba.width() as usize).checked_mul(4).expect("source stride overflow");
    let x_off = (x as usize).checked_mul(4).expect("source x offset overflow");
    let raw = rgba.as_raw();
    for (row, out_row) in (y as usize..).zip(out.chunks_exact_mut(row_len)) {
        let start = row * stride + x_off;
        // SAFETY: `out_row.len() == row_len == w * 4` and `[MaybeUninit<u8>; 4]` has the same layout as 4 `MaybeUninit<u8>`s.
        let dst_px = unsafe { std::slice::from_raw_parts_mut(out_row.as_mut_ptr() as *mut [MaybeUninit<u8>; 4], w as usize) };
        for (src, dst) in raw[start..start + row_len].chunks_exact(4).zip(dst_px) {
            dst[0].write(src[2]);
            dst[1].write(src[1]);
            dst[2].write(src[0]);
            dst[3].write(src[3]);
        }
    }
}

/// Splits an image into GPU tiles. The conversion to BGRA runs in bands of rows on the render thread pool without
/// pre-zeroing the tile allocations.
pub fn tiles(image: &RgbaImage) -> Vec<ImageTile> {
    tiles_of(image, TILE)
}

/// Builds GPU tiles directly from straight-BGRA bytes (`width * height * 4`), moving the buffer without copying when
/// the image fits in one [`TILE`].
pub fn tiles_from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Vec<ImageTile> {
    tiles_from_bgra_of(width, height, bgra, TILE)
}

fn tiles_from_bgra_of(width: u32, height: u32, bgra: Vec<u8>, tile: u32) -> Vec<ImageTile> {
    let Some((_, expected_len)) = checked_bgra_rect_len(width, height, 0, 0, width, height) else {
        return Vec::new();
    };
    if width == 0 || height == 0 || tile == 0 || bgra.len() != expected_len {
        return Vec::new();
    }
    if width <= tile && height <= tile {
        return vec![ImageTile { x: 0, y: 0, width, height, image: bgra_image(width, height, bgra) }];
    }
    let src_stride = (width as usize).checked_mul(4).expect("source stride overflow");
    let mut out = Vec::new();
    let mut y = 0;
    while y < height {
        let h = tile.min(height - y);
        let mut x = 0;
        while x < width {
            let w = tile.min(width - x);
            let px_count = (w as usize).checked_mul(h as usize).expect("tile pixel count overflow");
            let row_len = (w as usize).checked_mul(4).expect("tile row byte count overflow");
            let len = row_len.checked_mul(h as usize).expect("tile byte count overflow");
            let mut data = Vec::with_capacity(len);
            if len > 0 {
                let spare = &mut data.spare_capacity_mut()[..len];
                sharex_render::effects::par_bands(spare, row_len, h as usize, px_count, |first, band| {
                    for (row, dst_row) in (y as usize + first..).zip(band.chunks_exact_mut(row_len)) {
                        let start = row * src_stride + x as usize * 4;
                        let src_bytes = &bgra[start..start + row_len];
                        // SAFETY: `[u8]` and `[MaybeUninit<u8>]` have identical representation for writing.
                        let src_uninit = unsafe { std::slice::from_raw_parts(src_bytes.as_ptr() as *const MaybeUninit<u8>, row_len) };
                        dst_row.copy_from_slice(src_uninit);
                    }
                });
                // SAFETY: `par_bands` visited every row of `0..h` and copied every byte.
                unsafe { data.set_len(len) };
            }
            out.push(ImageTile { x, y, width: w, height: h, image: bgra_image(w, h, data) });
            x += w;
        }
        y += h;
    }
    out
}

fn tiles_of(image: &RgbaImage, tile: u32) -> Vec<ImageTile> {
    if tile == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut y = 0;
    while y < image.height() {
        let h = tile.min(image.height() - y);
        let mut x = 0;
        while x < image.width() {
            let w = tile.min(image.width() - x);
            let px_count = (w as usize).checked_mul(h as usize).expect("tile pixel count overflow");
            let (row_len, len) = checked_bgra_rect_len(image.width(), image.height(), x, y, w, h)
                .expect("tile bounds and byte count overflow");
            let mut data = Vec::with_capacity(len);
            if len > 0 {
                let spare = &mut data.spare_capacity_mut()[..len];
                sharex_render::effects::par_bands(spare, row_len, h as usize, px_count, |first, band| {
                    to_bgra_rows_uninit(image, x, y + first as u32, w, band);
                });
                // SAFETY: `to_bgra_rows_uninit` writes every byte in every band of `0..len`.
                unsafe { data.set_len(len) };
            }
            out.push(ImageTile { x, y, width: w, height: h, image: bgra_image(w, h, data) });
            x += w;
        }
        y += h;
    }
    out
}

/// A premultiplied tiny-skia pixmap to a GPUI image (straight BGRA).
pub fn pixmap_image(pixmap: &tiny_skia::Pixmap) -> Arc<RenderImage> {
    pixmap_region_image(pixmap, PixelRect { x: 0, y: 0, width: pixmap.width(), height: pixmap.height() })
}

/// A rectangle of pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The smallest rectangle holding every pixel of `pixmap` that is not fully transparent, if any. An annotation layer
/// is mostly empty, so only this part is converted and uploaded.
pub fn content_rect(pixmap: &tiny_skia::Pixmap) -> Option<PixelRect> {
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data = pixmap.data();
    let row = |y: usize| &data[y * w * 4..(y + 1) * w * 4];
    let opaque = |px: &[u8]| px[3] != 0;
    let top = (0..h).find(|&y| row(y).chunks_exact(4).any(opaque))?;
    let bottom = (top..h).rev().find(|&y| row(y).chunks_exact(4).any(opaque))?;
    let first = row(top);
    let mut left = first.chunks_exact(4).position(opaque)?;
    let mut right = first.chunks_exact(4).rposition(opaque)?;
    // Each further row only needs to look left of `left` and right of `right`.
    for y in top + 1..=bottom {
        let r = row(y);
        if let Some(l) = r[..left * 4].chunks_exact(4).position(opaque) {
            left = l;
        }
        if let Some(rr) = r[(right + 1) * 4..].chunks_exact(4).rposition(opaque) {
            right += 1 + rr;
        }
    }
    Some(PixelRect { x: left as u32, y: top as u32, width: (right - left + 1) as u32, height: (bottom - top + 1) as u32 })
}

/// Part of a premultiplied pixmap to a GPUI image (straight BGRA), in bands of rows on the render thread pool.
/// Transparent and opaque pixels are copied; the others are divided by their alpha through a table, as a spotlight's
/// layer is all half-transparent (a 1920 x 1080 one took 4.4 ms dividing).
pub fn pixmap_region_image(pixmap: &tiny_skia::Pixmap, r: PixelRect) -> Arc<RenderImage> {
    let (w, h) = (r.width.max(1) as usize, r.height.max(1) as usize);
    let mut data = vec![0u8; w * h * 4];
    let stride = pixmap.width() as usize * 4;
    let src = pixmap.data();
    let table = unpremultiply_table();
    sharex_render::effects::par_bands(&mut data, w * 4, h, w * h, |first, rows| {
        for (y, out) in (r.y as usize + first..).zip(rows.chunks_exact_mut(w * 4)) {
            let start = y * stride + r.x as usize * 4;
            for (p, d) in src[start..start + w * 4].chunks_exact(4).zip(out.chunks_exact_mut(4)) {
                match p[3] {
                    0 => {}
                    255 => d.copy_from_slice(&[p[2], p[1], p[0], 255]),
                    a => {
                        let un = &table[a as usize];
                        d.copy_from_slice(&[un[p[2] as usize], un[p[1] as usize], un[p[0] as usize], a]);
                    }
                }
            }
        }
    });
    bgra_image(w as u32, h as u32, data)
}

/// `table[a][c]`: premultiplied channel `c` of alpha `a` made straight, rounded (`(c * 255 + a / 2) / a`, at most 255).
pub fn unpremultiply_table() -> &'static [[u8; 256]; 256] {
    static TABLE: std::sync::OnceLock<Box<[[u8; 256]; 256]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = Box::new([[0u8; 256]; 256]);
        for (a, row) in t.iter_mut().enumerate().skip(1) {
            for (c, v) in row.iter_mut().enumerate() {
                *v = ((c * 255 + a / 2) / a).min(255) as u8;
            }
        }
        t
    })
}

/// Frees GPU memory of images that are no longer painted.
pub fn drop_images(window: &mut Window, images: impl IntoIterator<Item = Arc<RenderImage>>) {
    for image in images {
        let _ = window.drop_image(image);
    }
}

/// The annotation layer: an image covering `bounds` (window pixels).
#[derive(Clone)]
pub struct Layer {
    pub image: Arc<RenderImage>,
    pub bounds: Bounds<Pixels>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_rect_finds_the_drawn_pixels() {
        let mut p = tiny_skia::Pixmap::new(50, 40).unwrap();
        assert_eq!(content_rect(&p), None);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(255, 0, 0, 255);
        p.fill_rect(tiny_skia::Rect::from_xywh(10.0, 5.0, 3.0, 2.0).unwrap(), &paint, tiny_skia::Transform::identity(), None);
        p.fill_rect(tiny_skia::Rect::from_xywh(30.0, 20.0, 4.0, 4.0).unwrap(), &paint, tiny_skia::Transform::identity(), None);
        assert_eq!(content_rect(&p), Some(PixelRect { x: 10, y: 5, width: 24, height: 19 }));
        // A pixel in the first column.
        p.fill_rect(tiny_skia::Rect::from_xywh(0.0, 39.0, 1.0, 1.0).unwrap(), &paint, tiny_skia::Transform::identity(), None);
        assert_eq!(content_rect(&p), Some(PixelRect { x: 0, y: 5, width: 34, height: 35 }));
    }

    #[test]
    fn tiles_cover_the_image_in_bgra() {
        let image = RgbaImage::from_fn(300, 290, |x, y| image::Rgba([x as u8, y as u8, (x * 7 + y) as u8, (x ^ y) as u8]));
        let tiles = tiles_of(&image, 256);
        let rects: Vec<_> = tiles.iter().map(|t| (t.x, t.y, t.width, t.height)).collect();
        assert_eq!(rects, [(0, 0, 256, 256), (256, 0, 44, 256), (0, 256, 256, 34), (256, 256, 44, 34)]);
        for t in &tiles {
            let bytes = t.image.as_bytes(0).unwrap();
            assert_eq!(bytes.len(), t.width as usize * t.height as usize * 4);
            for (i, px) in bytes.chunks_exact(4).enumerate() {
                let (x, y) = (t.x + i as u32 % t.width, t.y + i as u32 / t.width);
                let [r, g, b, a] = image.get_pixel(x, y).0;
                assert_eq!(px, [b, g, r, a], "pixel ({x}, {y})");
            }
            assert_eq!(bytes, render_image(&image, t.x, t.y, t.width, t.height).as_bytes(0).unwrap());
        }
        assert!(tiles_of(&RgbaImage::new(0, 0), 256).is_empty());
    }

    #[test]
    fn tiles_from_bgra_reuses_single_tile_and_splits_large_images() {
        let image = RgbaImage::from_fn(300, 290, |x, y| image::Rgba([x as u8, y as u8, (x * 7 + y) as u8, 255]));
        let mut bgra = Vec::with_capacity(300 * 290 * 4);
        for p in image.pixels() {
            bgra.extend_from_slice(&[p.0[2], p.0[1], p.0[0], p.0[3]]);
        }
        // Fits in one tile -> returned directly as a single tile without copying.
        let single = tiles_from_bgra_of(300, 290, bgra.clone(), 512);
        assert_eq!(single.len(), 1);
        assert_eq!((single[0].x, single[0].y, single[0].width, single[0].height), (0, 0, 300, 290));
        assert_eq!(single[0].image.as_bytes(0).unwrap(), bgra.as_slice());

        // Exceeds tile size -> splits into matching BGRA tiles.
        let split = tiles_from_bgra_of(300, 290, bgra, 256);
        let expected = tiles_of(&image, 256);
        assert_eq!(split.len(), expected.len());
        for (a, b) in split.iter().zip(&expected) {
            assert_eq!((a.x, a.y, a.width, a.height), (b.x, b.y, b.width, b.height));
            assert_eq!(a.image.as_bytes(0).unwrap(), b.image.as_bytes(0).unwrap());
        }
        assert!(tiles_from_bgra_of(300, 290, vec![0; 4], 256).is_empty());
    }

    #[test]
    fn render_image_handles_zero_width_and_zero_height_without_panicking() {
        let image = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        assert!(render_image(&image, 0, 0, 0, 4).as_bytes(0).unwrap().is_empty());
        assert!(render_image(&image, 0, 0, 4, 0).as_bytes(0).unwrap().is_empty());
        assert!(render_image(&RgbaImage::new(0, 0), 0, 0, 0, 0).as_bytes(0).unwrap().is_empty());
    }

    #[test]
    fn unpremultiply_table_matches_dividing() {
        for (a, row) in unpremultiply_table().iter().enumerate().skip(1) {
            for (c, &v) in row.iter().enumerate().take(a + 1) {
                assert_eq!(v as usize, ((c * 255 + a / 2) / a).min(255), "{c} of {a}");
            }
        }
    }

    #[test]
    fn region_image_unpremultiplies() {
        let mut p = tiny_skia::Pixmap::new(2, 1).unwrap();
        p.pixels_mut()[1] = tiny_skia::PremultipliedColorU8::from_rgba(64, 32, 0, 128).unwrap();
        let img = pixmap_region_image(&p, PixelRect { x: 1, y: 0, width: 1, height: 1 });
        let bytes = img.as_bytes(0).unwrap();
        assert_eq!(bytes, &[0, 64, 128, 128]);
    }

    #[test]
    fn checked_bounds_and_overflow_are_rejected() {
        // 64-bit multiplication `2147437309 * 2147529988 * 4` wraps `usize` to 537,552 bytes; must be rejected.
        assert_eq!(checked_bgra_rect_len(u32::MAX, u32::MAX, 0, 0, 2_147_437_309, 2_147_529_988), None);
        assert_eq!(checked_bgra_rect_len(10, 10, u32::MAX, 0, 2, 2), None);
        assert_eq!(checked_bgra_rect_len(10, 10, 0, u32::MAX, 2, 2), None);
        assert_eq!(checked_bgra_rect_len(10, 10, 8, 0, 3, 2), None);
        assert_eq!(checked_bgra_rect_len(10, 10, 0, 8, 2, 3), None);
        assert_eq!(checked_bgra_rect_len(10, 10, 2, 3, 4, 5), Some((16, 80)));

        let image = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        assert!(try_render_image(&image, 3, 0, 2, 2).is_none());
        assert!(try_render_image(&image, 0, 3, 2, 2).is_none());
        assert!(try_render_image(&image, 0, 0, 2_147_437_309, 2_147_529_988).is_none());
        assert!(tiles_from_bgra_of(2_147_437_309, 2_147_529_988, vec![0; 537_552], 2048).is_empty());
    }

    #[test]
    #[should_panic(expected = "rectangle out of bounds or byte count overflow")]
    fn render_image_panics_cleanly_on_overflow_bounds() {
        let image = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        let _ = render_image(&image, 0, 0, 2_147_437_309, 2_147_529_988);
    }

    #[test]
    fn tiles_from_bgra_matches_tiles_of_across_4k_seams() {
        let (w, h) = (3840u32, 2160u32);
        let image = RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (x ^ (y >> 4)) as u8,
                (y ^ (x >> 3)) as u8,
                (x.wrapping_mul(7).wrapping_add(y.wrapping_mul(13))) as u8,
                255,
            ])
        });
        let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
        for p in image.pixels() {
            bgra.extend_from_slice(&[p.0[2], p.0[1], p.0[0], p.0[3]]);
        }

        let actual = tiles_from_bgra_of(w, h, bgra, 2048);
        let expected = tiles_of(&image, 2048);
        assert_eq!(actual.len(), 4);
        assert_eq!(expected.len(), 4);
        let rects: Vec<_> = actual.iter().map(|t| (t.x, t.y, t.width, t.height)).collect();
        assert_eq!(rects, [(0, 0, 2048, 2048), (2048, 0, 1792, 2048), (0, 2048, 2048, 112), (2048, 2048, 1792, 112)]);

        for (a, b) in actual.iter().zip(&expected) {
            assert_eq!((a.x, a.y, a.width, a.height), (b.x, b.y, b.width, b.height));
            assert_eq!(a.image.as_bytes(0).unwrap(), b.image.as_bytes(0).unwrap());
        }

        let pixel_at = |tiles: &[ImageTile], px: u32, py: u32| -> [u8; 4] {
            let t = tiles
                .iter()
                .find(|t| px >= t.x && px < t.x + t.width && py >= t.y && py < t.y + t.height)
                .expect("tile for seam pixel");
            let off = ((py - t.y) as usize * t.width as usize + (px - t.x) as usize) * 4;
            t.image.as_bytes(0).unwrap()[off..off + 4].try_into().unwrap()
        };
        for seam in [(2047, 2047), (2048, 2047), (2047, 2048), (2048, 2048)] {
            let [r, g, b, a] = image.get_pixel(seam.0, seam.1).0;
            assert_eq!(pixel_at(&actual, seam.0, seam.1), [b, g, r, a], "seam {seam:?}");
        }
    }

    #[test]
    #[ignore = "manual 4K timing benchmark"]
    fn tiles_4k_timing() {
        let image = RgbaImage::from_pixel(3840, 2160, image::Rgba([10, 20, 30, 255]));
        let bgra = vec![30u8; 3840 * 2160 * 4];
        // Warm up the render thread pool first.
        let _ = tiles(&image);
        let t0 = std::time::Instant::now();
        let t_swizzle = tiles(&image);
        let swizzle_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t1 = std::time::Instant::now();
        let t_zero_copy = tiles_from_bgra(3840, 2160, bgra);
        let zero_copy_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(t_swizzle.len(), 1);
        assert_eq!(t_zero_copy.len(), 1);
        println!("4K tiles (RGBA->BGRA, uninit par_bands): {swizzle_ms:.3} ms");
        println!("4K tiles_from_bgra (zero-copy):          {zero_copy_ms:.3} ms");
    }
}
