//! Pure Linux video pixel conversion, cropping and cursor compositing helpers.

use crate::PixelRect;

/// Pixel memory layout of a captured frame buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFormat {
    /// Bytes `[B, G, R, A]` (Wayland LE `ARGB8888`, PipeWire `BGRA`, X11 little-endian 32bpp).
    Bgra8,
    /// Bytes `[B, G, R, X]` (Wayland LE `XRGB8888`, PipeWire `BGRx`).
    Bgrx8,
    /// Bytes `[R, G, B, A]` (Wayland LE `ABGR8888`, PipeWire `RGBA`).
    Rgba8,
    /// Bytes `[R, G, B, X]` (Wayland LE `XBGR8888`, PipeWire `RGBx`).
    Rgbx8,
    /// Bytes `[A, R, G, B]` (PipeWire `ARGB`).
    Argb8,
    /// Bytes `[X, R, G, B]` (PipeWire `xRGB`).
    Xrgb8,
    /// Bytes `[A, B, G, R]` (PipeWire `ABGR`).
    Abgr8,
    /// Bytes `[X, B, G, R]` (PipeWire `xBGR`).
    Xbgr8,
    /// A little-endian word of 2 unused, 10 red, 10 green and 10 blue bits (Wayland `XRGB2101010`, X11 depth 30).
    Xrgb2101010,
    /// A little-endian word of 2 unused, 10 blue, 10 green and 10 red bits (Wayland `XBGR2101010`).
    Xbgr2101010,
    /// Bytes `[R, G, B]` packed 24-bit.
    Rgb24,
    /// Bytes `[B, G, R]` packed 24-bit.
    Bgr24,
}

impl FrameFormat {
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb24 | Self::Bgr24 => 3,
            _ => 4,
        }
    }
}

/// Ensures even dimensions (`>= 2`) required by YUV420 H.264 encoders.
pub const fn even_dimensions(width: u32, height: u32) -> (u32, u32) {
    (crate::even_size(width), crate::even_size(height))
}

/// Converts and crops a source buffer into tightly-packed opaque BGRA8888 (`dst_w * dst_h * 4`).
///
/// Pixels outside the source rectangle are filled with opaque black so moved regions
/// near monitor edges never panic or leave stale pixels behind.
#[allow(clippy::too_many_arguments)]
pub fn convert_and_crop_to_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: FrameFormat,
    y_invert: bool,
    crop_x: i32,
    crop_y: i32,
    dst_w: u32,
    dst_h: u32,
    dst_bgra: &mut [u8],
) {
    let expected_dst = (dst_w as usize) * (dst_h as usize) * 4;
    debug_assert!(dst_bgra.len() >= expected_dst);
    let dst = &mut dst_bgra[..expected_dst];

    // Fast clear to opaque black for any out-of-bounds areas.
    let fully_covered = crop_x >= 0
        && crop_y >= 0
        && (crop_x as u64) + (dst_w as u64) <= (src_w as u64)
        && (crop_y as u64) + (dst_h as u64) <= (src_h as u64);
    if !fully_covered {
        fill_opaque_black(dst);
    }

    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }

    let bpp = format.bytes_per_pixel();
    let dst_row_bytes = (dst_w as usize) * 4;

    let x_start_dst = (-crop_x).max(0) as u32;
    let y_start_dst = (-crop_y).max(0) as u32;
    let x_end_dst = (src_w as i64 - crop_x as i64).clamp(0, dst_w as i64) as u32;
    let y_end_dst = (src_h as i64 - crop_y as i64).clamp(0, dst_h as i64) as u32;

    if x_start_dst >= x_end_dst || y_start_dst >= y_end_dst {
        return;
    }

    let copy_cols = (x_end_dst - x_start_dst) as usize;
    let src_x0 = (crop_x + x_start_dst as i32) as usize;

    for dy in y_start_dst..y_end_dst {
        let logical_sy = (crop_y + dy as i32) as u32;
        let sy = if y_invert {
            src_h - 1 - logical_sy
        } else {
            logical_sy
        } as usize;

        let src_row_start = sy.saturating_mul(src_stride).saturating_add(src_x0 * bpp);
        let src_row_end = src_row_start.saturating_add(copy_cols * bpp);
        if src_row_end > src.len() {
            continue;
        }

        let dst_row_start = (dy as usize) * dst_row_bytes + (x_start_dst as usize) * 4;
        let src_slice = &src[src_row_start..src_row_end];
        let dst_slice = &mut dst[dst_row_start..dst_row_start + copy_cols * 4];

        convert_row_to_bgra(src_slice, dst_slice, format);
    }
}

/// Blits a source image located at `(src_origin_x, src_origin_y)` in desktop coordinates
/// onto a destination BGRA canvas located at `dst_rect` without clearing untouched canvas pixels.
#[allow(clippy::too_many_arguments)]
pub fn blit_desktop_source_to_bgra(
    src: &[u8],
    src_origin_x: i32,
    src_origin_y: i32,
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: FrameFormat,
    y_invert: bool,
    dst_rect: PixelRect,
    dst_bgra: &mut [u8],
) {
    if src_w == 0 || src_h == 0 || dst_rect.is_empty() {
        return;
    }
    let inter_left = dst_rect.x.max(src_origin_x);
    let inter_top = dst_rect.y.max(src_origin_y);
    let inter_right = dst_rect
        .right()
        .min(src_origin_x.saturating_add(src_w as i32));
    let inter_bottom = dst_rect
        .bottom()
        .min(src_origin_y.saturating_add(src_h as i32));
    if inter_left >= inter_right || inter_top >= inter_bottom {
        return;
    }

    let copy_cols = (inter_right - inter_left) as usize;
    let copy_rows = (inter_bottom - inter_top) as usize;
    let src_x0 = (inter_left - src_origin_x) as usize;
    let src_y0 = (inter_top - src_origin_y) as u32;
    let dst_x0 = (inter_left - dst_rect.x) as usize;
    let dst_y0 = (inter_top - dst_rect.y) as usize;

    let bpp = format.bytes_per_pixel();
    let dst_row_bytes = (dst_rect.width as usize) * 4;

    for row in 0..copy_rows {
        let logical_sy = src_y0 + row as u32;
        let sy = if y_invert {
            src_h - 1 - logical_sy
        } else {
            logical_sy
        } as usize;
        let src_start = sy.saturating_mul(src_stride).saturating_add(src_x0 * bpp);
        let src_end = src_start.saturating_add(copy_cols * bpp);
        let dst_start = (dst_y0 + row) * dst_row_bytes + dst_x0 * 4;
        let dst_end = dst_start + copy_cols * 4;
        if src_end > src.len() || dst_end > dst_bgra.len() {
            continue;
        }
        convert_row_to_bgra(&src[src_start..src_end], &mut dst_bgra[dst_start..dst_end], format);
    }
}

/// [`blit_desktop_source_to_bgra`] for a source drawn at another size: the whole `src_w` x `src_h` image covers
/// `place` on the desktop, nearest pixel.
#[allow(clippy::too_many_arguments)]
pub fn blit_scaled_to_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: FrameFormat,
    y_invert: bool,
    place: PixelRect,
    dst_rect: PixelRect,
    dst_bgra: &mut [u8],
) {
    if src_w == 0 || src_h == 0 || place.is_empty() || dst_rect.is_empty() {
        return;
    }
    let left = dst_rect.x.max(place.x);
    let top = dst_rect.y.max(place.y);
    let right = dst_rect.right().min(place.right());
    let bottom = dst_rect.bottom().min(place.bottom());
    if left >= right || top >= bottom {
        return;
    }
    let bpp = format.bytes_per_pixel();
    let mut line = vec![0u8; src_w as usize * 4];
    let mut converted = None;
    for y in top..bottom {
        let from_y = ((y - place.y) as u64 * src_h as u64 / place.height as u64) as u32;
        if converted != Some(from_y) {
            let sy = if y_invert { src_h - 1 - from_y } else { from_y } as usize;
            let start = sy.saturating_mul(src_stride);
            let Some(row) = src.get(start..start.saturating_add(src_w as usize * bpp)) else { continue };
            convert_row_to_bgra(row, &mut line, format);
            converted = Some(from_y);
        }
        let row = (y - dst_rect.y) as usize * dst_rect.width as usize;
        for x in left..right {
            let from_x = ((x - place.x) as u64 * src_w as u64 / place.width as u64) as usize;
            let to = (row + (x - dst_rect.x) as usize) * 4;
            if let Some(pixel) = dst_bgra.get_mut(to..to + 4) {
                pixel.copy_from_slice(&line[from_x * 4..from_x * 4 + 4]);
            }
        }
    }
}

/// What a frame needs to stand upright: frames come the way the monitor hangs, the desktop is upright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Clockwise90,
    Clockwise180,
    Clockwise270,
    FlipHorizontal,
    FlipVertical,
}

impl Rotation {
    /// The size of an upright frame that comes as `width` x `height`.
    const fn upright_size(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Clockwise90 | Self::Clockwise270 => (height, width),
            Self::Clockwise180 | Self::FlipHorizontal | Self::FlipVertical => (width, height),
        }
    }

    /// Where the pixel `x`, `y` of the upright frame is in the `width` x `height` one that came.
    const fn source_of(self, x: usize, y: usize, width: usize, height: usize) -> (usize, usize) {
        match self {
            Self::Clockwise90 => (y, height - 1 - x),
            Self::Clockwise180 => (width - 1 - x, height - 1 - y),
            Self::Clockwise270 => (width - 1 - y, x),
            Self::FlipHorizontal => (width - 1 - x, y),
            Self::FlipVertical => (x, height - 1 - y),
        }
    }
}

/// [`blit_scaled_to_bgra`] for a source that has to be turned upright first.
#[allow(clippy::too_many_arguments)]
pub fn blit_turned_to_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: FrameFormat,
    y_invert: bool,
    rotation: Rotation,
    place: PixelRect,
    dst_rect: PixelRect,
    dst_bgra: &mut [u8],
) {
    /// The pixels are read down the source's columns, so in blocks, whose rows stay in the cache.
    const BLOCK: usize = 32;
    if src_w == 0 || src_h == 0 || place.is_empty() || dst_rect.is_empty() {
        return;
    }
    let left = dst_rect.x.max(place.x);
    let top = dst_rect.y.max(place.y);
    let right = dst_rect.right().min(place.right());
    let bottom = dst_rect.bottom().min(place.bottom());
    if left >= right || top >= bottom {
        return;
    }
    let bpp = format.bytes_per_pixel();
    let (upright_w, upright_h) = rotation.upright_size(src_w, src_h);
    for block_y in (top..bottom).step_by(BLOCK) {
        for block_x in (left..right).step_by(BLOCK) {
            for y in block_y..bottom.min(block_y + BLOCK as i32) {
                let from_y = ((y - place.y) as u64 * upright_h as u64 / place.height as u64) as usize;
                let row = (y - dst_rect.y) as usize * dst_rect.width as usize;
                for x in block_x..right.min(block_x + BLOCK as i32) {
                    let from_x = ((x - place.x) as u64 * upright_w as u64 / place.width as u64) as usize;
                    let (sx, sy) = rotation.source_of(from_x, from_y, src_w as usize, src_h as usize);
                    let sy = if y_invert { src_h as usize - 1 - sy } else { sy };
                    let from = sy.saturating_mul(src_stride).saturating_add(sx * bpp);
                    let to = (row + (x - dst_rect.x) as usize) * 4;
                    if let (Some(src), Some(dst)) = (src.get(from..from + bpp), dst_bgra.get_mut(to..to + 4)) {
                        convert_row_to_bgra(src, dst, format);
                    }
                }
            }
        }
    }
}

/// Fills an entire BGRA buffer with opaque black (`[0, 0, 0, 255]`).
pub fn fill_opaque_black(dst_bgra: &mut [u8]) {
    for px in dst_bgra.as_chunks_mut::<4>().0 {
        px[0] = 0;
        px[1] = 0;
        px[2] = 0;
        px[3] = 255;
    }
}

fn convert_row_to_bgra(src: &[u8], dst: &mut [u8], format: FrameFormat) {
    match format {
        FrameFormat::Bgra8 | FrameFormat::Bgrx8 => {
            dst.copy_from_slice(src);
            for px in dst.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        FrameFormat::Rgba8 | FrameFormat::Rgbx8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        FrameFormat::Argb8 | FrameFormat::Xrgb8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                d[0] = s[3];
                d[1] = s[2];
                d[2] = s[1];
                d[3] = 255;
            }
        }
        FrameFormat::Abgr8 | FrameFormat::Xbgr8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                d[0] = s[1];
                d[1] = s[2];
                d[2] = s[3];
                d[3] = 255;
            }
        }
        FrameFormat::Xrgb2101010 | FrameFormat::Xbgr2101010 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                let word = u32::from_le_bytes(*s);
                // The upper 8 of each 10 bits.
                let [low, green, high] = [2, 12, 22].map(|shift| (word >> shift) as u8);
                *d = if format == FrameFormat::Xrgb2101010 { [low, green, high, 255] } else { [high, green, low, 255] };
            }
        }
        FrameFormat::Rgb24 => {
            for (s, d) in src.as_chunks::<3>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        FrameFormat::Bgr24 => {
            for (s, d) in src.as_chunks::<3>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
                d[3] = 255;
            }
        }
    }
}

/// Alpha-blends a premultiplied XFixes `0xAARRGGBB` cursor image onto a BGRA8888 frame.
#[allow(clippy::too_many_arguments)]
pub fn composite_xfixes_cursor_bgra(
    dst_bgra: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    cursor_argb: &[u32],
    cursor_w: u32,
    cursor_h: u32,
    pos_x: i32,
    pos_y: i32,
) {
    if cursor_w == 0 || cursor_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    if cursor_argb.len() < (cursor_w as usize) * (cursor_h as usize) {
        return;
    }
    let dst_row_bytes = (dst_w as usize) * 4;
    for cy in 0..cursor_h as i32 {
        let dy = pos_y + cy;
        if dy < 0 || dy >= dst_h as i32 {
            continue;
        }
        for cx in 0..cursor_w as i32 {
            let dx = pos_x + cx;
            if dx < 0 || dx >= dst_w as i32 {
                continue;
            }
            let px = cursor_argb[(cy as usize) * (cursor_w as usize) + (cx as usize)];
            let a = (px >> 24) & 0xFF;
            if a == 0 {
                continue;
            }
            let r = (px >> 16) & 0xFF;
            let g = (px >> 8) & 0xFF;
            let b = px & 0xFF;
            let off = (dy as usize) * dst_row_bytes + (dx as usize) * 4;
            if off + 4 > dst_bgra.len() {
                continue;
            }
            if a == 255 {
                dst_bgra[off] = b as u8;
                dst_bgra[off + 1] = g as u8;
                dst_bgra[off + 2] = r as u8;
                dst_bgra[off + 3] = 255;
            } else {
                // XFixes cursor pixels are premultiplied ARGB.
                let inv_a = 255 - a;
                let db = dst_bgra[off] as u32;
                let dg = dst_bgra[off + 1] as u32;
                let dr = dst_bgra[off + 2] as u32;
                dst_bgra[off] = (b + (db * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[off + 1] = (g + (dg * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[off + 2] = (r + (dr * inv_a + 127) / 255).min(255) as u8;
                dst_bgra[off + 3] = 255;
            }
        }
    }
}

/// Converts V4L2 YUYV 4:2:2 (`[Y0, U, Y1, V]`) with rows `stride` bytes apart to packed opaque BGRA8888. `None` when `yuyv`
/// doesn't hold the whole picture.
pub fn yuyv_to_bgra(yuyv: &[u8], stride: usize, width: u32, height: u32) -> Option<Vec<u8>> {
    let (width, height) = (width as usize, height as usize);
    // A row has whole pairs of pixels.
    let row = width.div_ceil(2) * 4;
    let stride = stride.max(row);
    if width == 0 || height == 0 || yuyv.len() < stride * (height - 1) + row {
        return None;
    }
    let mut bgra = vec![255u8; width * height * 4];
    for (src, dst) in yuyv.chunks(stride).zip(bgra.chunks_exact_mut(width * 4)) {
        for (&[y0, u, y1, v], pixels) in src.as_chunks::<4>().0.iter().zip(dst.chunks_mut(8)) {
            let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
            for (pixel, y) in pixels.as_chunks_mut::<4>().0.iter_mut().zip([y0, y1]) {
                let (r, g, b) = yuv_to_rgb(i32::from(y), u, v);
                *pixel = [b, g, r, 255];
            }
        }
    }
    Some(bgra)
}

#[inline]
fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let c = (y - 16).max(0);
    let r = (298 * c + 409 * v + 128) >> 8;
    let g = (298 * c - 100 * u - 208 * v + 128) >> 8;
    let b = (298 * c + 516 * u + 128) >> 8;
    (r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_dimensions_rounds_down_and_clamps_to_two() {
        assert_eq!(even_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(even_dimensions(1921, 1081), (1920, 1080));
        assert_eq!(even_dimensions(3, 1), (2, 2));
        assert_eq!(even_dimensions(0, 0), (2, 2));
    }

    #[test]
    fn ten_bit_colours_keep_their_upper_eight_bits() {
        // Red 1023, green 512, blue 3, with the unused bits set.
        let word = |high: u32, green: u32, low: u32| (3 << 30 | high << 20 | green << 10 | low).to_le_bytes();
        let mut dst = [0u8; 4];
        convert_row_to_bgra(&word(1023, 512, 3), &mut dst, FrameFormat::Xrgb2101010);
        assert_eq!(dst, [0, 128, 255, 255]);
        convert_row_to_bgra(&word(3, 512, 1023), &mut dst, FrameFormat::Xbgr2101010);
        assert_eq!(dst, [0, 128, 255, 255]);
        assert_eq!(FrameFormat::Xrgb2101010.bytes_per_pixel(), 4);
    }

    #[test]
    fn convert_and_crop_handles_stride_y_invert_and_swizzles() {
        // 4x2 source in RGBA8 with 4 bytes of row stride padding (20 bytes/row).
        let stride = 20;
        let mut src = vec![0x99u8; stride * 2];
        // Row 0: red pixels [255, 0, 0, 10]
        for x in 0..4 {
            src[x * 4..x * 4 + 4].copy_from_slice(&[255, 0, 0, 10]);
        }
        // Row 1: blue pixels [0, 0, 255, 20]
        for x in 0..4 {
            src[stride + x * 4..stride + x * 4 + 4].copy_from_slice(&[0, 0, 255, 20]);
        }

        // Crop 2x2 at (1, 0) with y_invert = true: row 0 becomes blue (BGRA = [255, 0, 0, 255]),
        // row 1 becomes red (BGRA = [0, 0, 255, 255]).
        let mut dst = vec![0u8; 2 * 2 * 4];
        convert_and_crop_to_bgra(
            &src,
            4,
            2,
            stride,
            FrameFormat::Rgba8,
            true,
            1,
            0,
            2,
            2,
            &mut dst,
        );

        assert_eq!(&dst[0..4], &[255, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[255, 0, 0, 255]);
        assert_eq!(&dst[8..12], &[0, 0, 255, 255]);
        assert_eq!(&dst[12..16], &[0, 0, 255, 255]);
    }

    #[test]
    fn convert_and_crop_fills_out_of_bounds_with_opaque_black() {
        let src = vec![10, 20, 30, 0, 40, 50, 60, 0]; // 2x1 Bgrx8
        let mut dst = vec![0x55u8; 4 * 2 * 4];
        // Crop starts at (-1, -1) so only dst(1, 1) and dst(2, 1) hit src.
        convert_and_crop_to_bgra(
            &src,
            2,
            1,
            8,
            FrameFormat::Bgrx8,
            false,
            -1,
            -1,
            4,
            2,
            &mut dst,
        );
        // Top-left (0, 0) is out of bounds -> opaque black.
        assert_eq!(&dst[0..4], &[0, 0, 0, 255]);
        // (1, 1) -> first source pixel with alpha forced to 255.
        let off = 4 * 4 + 4;
        assert_eq!(&dst[off..off + 4], &[10, 20, 30, 255]);
        assert_eq!(&dst[off + 4..off + 8], &[40, 50, 60, 255]);
        // (3, 1) -> out of bounds -> opaque black.
        assert_eq!(&dst[off + 8..off + 12], &[0, 0, 0, 255]);
    }

    #[test]
    fn a_scaled_source_fills_its_place() {
        // Two BGRA pixels drawn four wide at 1,0 on a desktop of which 0..6 is wanted.
        let src = [1, 1, 1, 255, 2, 2, 2, 255];
        let mut dst = [0u8; 6 * 4];
        blit_scaled_to_bgra(&src, 2, 1, 8, FrameFormat::Bgra8, false, PixelRect::new(1, 0, 4, 1), PixelRect::new(0, 0, 6, 1), &mut dst);
        let blue: Vec<u8> = dst.chunks(4).map(|p| p[0]).collect();
        assert_eq!(blue, [0, 1, 1, 2, 2, 0]);
    }

    #[test]
    fn a_turned_source_is_drawn_upright() {
        // Three wide and two high, numbered row by row.
        let src: Vec<u8> = (1u8..=6).flat_map(|n| [n, 0, 0, 0]).collect();
        let turned = |rotation, y_invert, width: u32, height: u32| -> Vec<u8> {
            let place = PixelRect::new(100, -50, width, height);
            let mut dst = vec![0u8; (width * height * 4) as usize];
            blit_turned_to_bgra(&src, 3, 2, 12, FrameFormat::Bgrx8, y_invert, rotation, place, place, &mut dst);
            assert!(dst.chunks(4).all(|p| p[3] == 255));
            dst.chunks(4).map(|p| p[0]).collect()
        };
        assert_eq!(turned(Rotation::Clockwise90, false, 2, 3), [4, 1, 5, 2, 6, 3]);
        assert_eq!(turned(Rotation::Clockwise270, false, 2, 3), [3, 6, 2, 5, 1, 4]);
        assert_eq!(turned(Rotation::Clockwise180, false, 3, 2), [6, 5, 4, 3, 2, 1]);
        assert_eq!(turned(Rotation::FlipHorizontal, false, 3, 2), [3, 2, 1, 6, 5, 4]);
        assert_eq!(turned(Rotation::FlipVertical, false, 3, 2), [4, 5, 6, 1, 2, 3]);
        assert_eq!(turned(Rotation::FlipVertical, true, 3, 2), [1, 2, 3, 4, 5, 6]);
        // Twice as large, and only its right half is wanted.
        let mut dst = [0u8; 2 * 6 * 4];
        let (place, wanted) = (PixelRect::new(0, 0, 4, 6), PixelRect::new(2, 0, 2, 6));
        blit_turned_to_bgra(&src, 3, 2, 12, FrameFormat::Bgrx8, false, Rotation::Clockwise90, place, wanted, &mut dst);
        let blue: Vec<u8> = dst.chunks(4).map(|p| p[0]).collect();
        assert_eq!(blue, [1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]);
    }

    #[test]
    fn blit_desktop_source_composites_two_adjacent_monitors() {

        let left_mon = [0u8, 0, 255, 255].repeat(4); // 2x2 red BGRA at (0, 0)
        let right_mon = [0u8, 255, 0, 255].repeat(4); // 2x2 green BGRA at (2, 0)
        let mut canvas = vec![0u8; 2 * 2 * 4];
        fill_opaque_black(&mut canvas);

        let region = PixelRect::new(1, 0, 2, 2); // spans x=1 (left) and x=2 (right)
        blit_desktop_source_to_bgra(&left_mon, 0, 0, 2, 2, 8, FrameFormat::Bgra8, false, region, &mut canvas);
        blit_desktop_source_to_bgra(&right_mon, 2, 0, 2, 2, 8, FrameFormat::Bgra8, false, region, &mut canvas);

        // Col 0 is red, col 1 is green.
        assert_eq!(&canvas[0..4], &[0, 0, 255, 255]);
        assert_eq!(&canvas[4..8], &[0, 255, 0, 255]);
        assert_eq!(&canvas[8..12], &[0, 0, 255, 255]);
        assert_eq!(&canvas[12..16], &[0, 255, 0, 255]);
    }

    #[test]
    fn cursor_composite_blends_premultiplied_argb_onto_bgra() {
        let mut frame = [100u8, 100, 100, 255].repeat(4); // 2x2 gray
        // 1x1 50% red premultiplied cursor: A=128, R=128, G=0, B=0
        let cursor = [0x8080_0000u32];
        composite_xfixes_cursor_bgra(&mut frame, 2, 2, &cursor, 1, 1, 1, 0);
        // Pixel (0, 0) untouched
        assert_eq!(&frame[0..4], &[100, 100, 100, 255]);
        // Pixel (1, 0): B=100*127/255=50, G=50, R=128+50=178
        assert_eq!(&frame[4..8], &[50, 50, 178, 255]);
    }

    #[test]
    fn yuyv_to_bgra_converts_neutral_gray_accurately() {
        // Y=128, U=128, V=128 -> neutral gray (~130)
        let yuyv = [128u8, 128, 235, 128]; // 2x1: mid-gray then white
        let dst = yuyv_to_bgra(&yuyv, 4, 2, 1).unwrap();
        // Pixel 0: gray with R==G==B
        assert_eq!(dst[0], dst[1]);
        assert_eq!(dst[1], dst[2]);
        assert_eq!(dst[3], 255);
        // Pixel 1: Y=235 -> white (255, 255, 255, 255)
        assert_eq!(&dst[4..8], &[255, 255, 255, 255]);
    }

    #[test]
    fn yuyv_rows_can_have_unused_bytes_after_them() {
        let (white, black) = ([235u8, 128, 235, 128], [16u8, 128, 16, 128]);
        let picture = [white, black, [0; 4], black, white].concat();
        let rows = yuyv_to_bgra(&picture, 12, 4, 2).unwrap();
        let shades: Vec<u8> = rows.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        assert_eq!(shades, [255, 255, 0, 0, 0, 0, 255, 255]);
        // A driver that gives no row length has packed rows, and a picture that was cut off is none.
        assert_eq!(yuyv_to_bgra(&[white, black].concat(), 0, 2, 2).unwrap().len(), 16);
        assert!(yuyv_to_bgra(&picture[..19], 12, 4, 2).is_none());
        // The last pixel of an odd row has a pair to itself.
        assert_eq!(yuyv_to_bgra(&[white, black].concat(), 8, 3, 1).unwrap()[8..], [0, 0, 0, 255]);
    }
}
