//! The camera picture over a recording (`CameraOverlay.cs`): where it goes, and drawing it on the CPU, the same on every
//! system.

use crate::PixelRect;
use sharex_core::enums::{CameraOverlayPosition, CameraOverlayShape};

/// Computes the camera PiP overlay rectangle in canvas pixels (`CameraOverlay.GetBounds`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn camera_overlay_rect(
    recording_width: u32,
    recording_height: u32,
    camera_width: u32,
    camera_height: u32,
    position: CameraOverlayPosition,
    shape: CameraOverlayShape,
    width_percent: u32,
    margin: u32,
) -> PixelRect {
    let w = recording_width.max(2);
    let h = recording_height.max(2);
    let cam_w = camera_width.max(1) as u64;
    let cam_h = camera_height.max(1) as u64;

    let max_margin = (w.min(h) / 2).saturating_sub(1);
    let eff_margin = margin.min(max_margin);
    let avail_w = w - eff_margin * 2;
    let avail_h = h - eff_margin * 2;

    let circular = shape == CameraOverlayShape::Circle;
    let mut tile_w = ((w as u64 * width_percent as u64) / 100).clamp(2, avail_w as u64) as u32;
    let mut tile_h = if circular {
        tile_w
    } else {
        ((tile_w as u64 * cam_h) / cam_w).max(2) as u32
    };
    if tile_h > avail_h {
        tile_h = avail_h;
        tile_w = if circular {
            tile_h
        } else {
            ((tile_h as u64 * cam_w) / cam_h).clamp(2, avail_w as u64) as u32
        };
    }

    let x = match position {
        CameraOverlayPosition::TopRight | CameraOverlayPosition::BottomRight => {
            w - eff_margin - tile_w
        }
        CameraOverlayPosition::TopLeft | CameraOverlayPosition::BottomLeft => eff_margin,
    };
    let y = match position {
        CameraOverlayPosition::BottomLeft | CameraOverlayPosition::BottomRight => {
            h - eff_margin - tile_h
        }
        CameraOverlayPosition::TopLeft | CameraOverlayPosition::TopRight => eff_margin,
    };

    PixelRect::new(x as i32, y as i32, tile_w, tile_h)
}

/// Composites a BGRA camera frame into a BGRA output canvas with either rectangular
/// or antialiased circular masking.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(crate) fn composite_camera_bgra(
    dst: &mut [u8],
    dst_width: u32,
    dst_height: u32,
    dst_stride: usize,
    src: &[u8],
    src_width: u32,
    src_height: u32,
    src_stride: usize,
    rect: PixelRect,
    shape: CameraOverlayShape,
) {
    if src_width == 0 || src_height == 0 || rect.width == 0 || rect.height == 0 {
        return;
    }
    let circular = shape == CameraOverlayShape::Circle;
    let (left, top) = (rect.x.max(0) as u32, rect.y.max(0) as u32);

    // Center-crop camera to a square for circular overlays so faces aren't stretched.
    let (crop_x, crop_y, crop_w, crop_h) = if circular {
        let side = src_width.min(src_height);
        ((src_width - side) / 2, (src_height - side) / 2, side, side)
    } else {
        (0, 0, src_width, src_height)
    };

    let center_x = (rect.width as f32) * 0.5;
    let center_y = (rect.height as f32) * 0.5;
    let radius = (rect.width.min(rect.height) as f32) * 0.5;
    let inner_r = (radius - 1.0).max(0.0);

    let max_y = rect.height.min(dst_height.saturating_sub(top));
    let max_x = rect.width.min(dst_width.saturating_sub(left));

    for dy in 0..max_y {
        let sy = crop_y + ((dy as u64 * crop_h as u64) / rect.height as u64) as u32;
        let src_row = (sy as usize) * src_stride;
        let dst_row = ((top + dy) as usize) * dst_stride;

        for dx in 0..max_x {
            let alpha = if circular {
                let fx = (dx as f32 + 0.5) - center_x;
                let fy = (dy as f32 + 0.5) - center_y;
                let dist = (fx * fx + fy * fy).sqrt();
                if dist >= radius {
                    continue;
                } else if dist <= inner_r {
                    1.0f32
                } else {
                    let t = (radius - dist).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                }
            } else {
                1.0f32
            };

            let sx = crop_x + ((dx as u64 * crop_w as u64) / rect.width as u64) as u32;
            let s_off = src_row + (sx as usize) * 4;
            let d_off = dst_row + ((left + dx) as usize) * 4;
            if s_off + 4 > src.len() || d_off + 4 > dst.len() {
                continue;
            }

            if alpha >= 0.999 {
                dst[d_off] = src[s_off];
                dst[d_off + 1] = src[s_off + 1];
                dst[d_off + 2] = src[s_off + 2];
                dst[d_off + 3] = 255;
            } else {
                let inv = 1.0 - alpha;
                dst[d_off] = (src[s_off] as f32 * alpha + dst[d_off] as f32 * inv).round() as u8;
                dst[d_off + 1] =
                    (src[s_off + 1] as f32 * alpha + dst[d_off + 1] as f32 * inv).round() as u8;
                dst[d_off + 2] =
                    (src[s_off + 2] as f32 * alpha + dst[d_off + 2] as f32 * inv).round() as u8;
                dst[d_off + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_and_circles_are_drawn_where_they_go() {
        let mut frame = [0u8, 0, 0, 255].repeat(100 * 100);
        let cam = [255u8, 0, 0, 255].repeat(40 * 40); // solid blue BGRA

        let rect = camera_overlay_rect(100, 100, 40, 40, CameraOverlayPosition::BottomRight, CameraOverlayShape::Rectangle, 20, 5);
        composite_camera_bgra(&mut frame, 100, 100, 400, &cam, 40, 40, 160, rect, CameraOverlayShape::Rectangle);
        // Bottom-right box is x in 75..95, y in 75..95.
        let center_off = (85 * 100 + 85) * 4;
        assert_eq!(&frame[center_off..center_off + 4], &[255, 0, 0, 255]);
        // Top-left pixel remains black.
        assert_eq!(&frame[0..4], &[0, 0, 0, 255]);

        // Circle overlay at TopLeft: corner of the bounding box stays black, center is blue.
        let mut frame2 = [0u8, 0, 0, 255].repeat(100 * 100);
        let rect = camera_overlay_rect(100, 100, 40, 40, CameraOverlayPosition::TopLeft, CameraOverlayShape::Circle, 20, 0);
        composite_camera_bgra(&mut frame2, 100, 100, 400, &cam, 40, 40, 160, rect, CameraOverlayShape::Circle);
        // Corner (0, 0) of 20x20 circle is outside radius -> stays black.
        assert_eq!(&frame2[0..4], &[0, 0, 0, 255]);
        // Center (10, 10) is inside circle -> blue.
        let c2 = (10 * 100 + 10) * 4;
        assert_eq!(&frame2[c2..c2 + 4], &[255, 0, 0, 255]);
    }
}
