//! The X11 overlay's pure parts: which X button is which highlighter button, and a frame's pixels as the X server
//! takes them (a 32-bit ARGB visual, or opaque spans for a window shape when no compositing manager runs).

use crate::mouse_highlighter::{Button, Rect};

/// Why the X11 highlighter doesn't start on a Wayland session, shown after `MouseHighlighter_StartFailed`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const WAYLAND_REFUSAL: &str = "Wayland doesn't let an app see the mouse or draw over other apps' windows; it works on X11.";

/// Whether the session is Wayland, where the highlighter refuses to start: GPUI draws on Wayland when `WAYLAND_DISPLAY`
/// is set and not empty, and Xwayland would show the X11 backend only the pointer over its own windows.
pub fn is_wayland_session(wayland_display: Option<&std::ffi::OsStr>) -> bool {
    wayland_display.is_some_and(|d| !d.is_empty())
}

/// Without a compositing manager an ARGB window is drawn opaque, so only the pixels at least this covered are shown,
/// in their own color (the ripple's ring and a circle; not the glow's faint edge).
pub const OPAQUE_ALPHA: u8 = 64;

/// The highlighter button of an X button number (1 to 3: left, middle, right) after the pointer's button mapping
/// (`map[physical - 1]` is the logical button, 0 when it is off): logical 1 is the primary button, 3 the secondary.
/// The wheel (4 to 7) and the rest are not highlighted.
pub fn logical_button(physical: u32, map: &[u8]) -> Option<Button> {
    let logical = match usize::try_from(physical).ok().and_then(|p| p.checked_sub(1)).and_then(|i| map.get(i)) {
        Some(&l) => u32::from(l),
        // A button past the map's end isn't mapped.
        None => physical,
    };
    match logical {
        1 => Some(Button::Primary),
        2 => Some(Button::Middle),
        3 => Some(Button::Secondary),
        _ => None,
    }
}

/// How the X server lays out a 32-bit pixel (`ImageByteOrder` of the connection setup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteOrder {
    LsbFirst,
    MsbFirst,
}

/// The pixels of `area` (window pixels) as a 32-bit Z image: the premultiplied RGBA `pixmap` drawn at `at` (window
/// pixels, `width` x `height` of it used), transparent elsewhere in `area`. `opaque` gives the colors of a window that
/// isn't composited: unpremultiplied, and fully transparent below [`OPAQUE_ALPHA`].
pub fn z_image(area: Rect, at: Option<(Rect, &[u8], usize)>, order: ByteOrder, opaque: bool, out: &mut Vec<u8>) {
    out.clear();
    out.resize(area.width.max(0) as usize * area.height.max(0) as usize * 4, 0);
    let Some((frame, data, stride)) = at else { return };
    let inside = frame.intersect(&area);
    let row_bytes = area.width as usize * 4;
    for y in inside.y..inside.y + inside.height {
        let src = &data[(y - frame.y) as usize * stride + (inside.x - frame.x) as usize * 4..][..inside.width as usize * 4];
        let dst = &mut out[(y - area.y) as usize * row_bytes + (inside.x - area.x) as usize * 4..][..inside.width as usize * 4];
        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
            let [r, g, b, a] = if opaque { unpremultiplied(*s) } else { *s };
            *d = match order {
                ByteOrder::LsbFirst => [b, g, r, a],
                ByteOrder::MsbFirst => [a, r, g, b],
            };
        }
    }
}

fn unpremultiplied([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a < OPAQUE_ALPHA {
        return [0; 4];
    }
    let un = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
    [un(r), un(g), un(b), 255]
}

/// The runs of pixels at least [`OPAQUE_ALPHA`] covered in `frame` (window pixels) of the premultiplied RGBA `data`,
/// one rectangle per run and row, top to bottom and left to right: the window shape that shows them.
pub fn opaque_spans(frame: Rect, data: &[u8], stride: usize) -> Vec<Rect> {
    let mut spans = Vec::new();
    for y in 0..frame.height.max(0) as usize {
        let row = &data[y * stride..][..frame.width.max(0) as usize * 4];
        let mut start = None;
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate().chain(std::iter::once((frame.width as usize, &[0u8; 4]))) {
            match (start, px[3] >= OPAQUE_ALPHA) {
                (None, true) => start = Some(x),
                (Some(s), false) => {
                    spans.push(Rect::new(frame.x + s as i32, frame.y + y as i32, (x - s) as i32, 1));
                    start = None;
                }
                _ => {}
            }
        }
    }
    spans
}

/// How many rows of a `width` pixel wide 32-bit image fit in one `PutImage` request of at most `max_bytes` (its 24
/// byte header included); at least one.
pub fn rows_per_request(width: i32, max_bytes: usize) -> i32 {
    let row = (width.max(1) as usize) * 4;
    (max_bytes.saturating_sub(24) / row).clamp(1, i32::MAX as usize) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highlighter_refuses_wayland_sessions_only() {
        use std::ffi::OsStr;
        assert!(is_wayland_session(Some(OsStr::new("wayland-0"))));
        assert!(!is_wayland_session(Some(OsStr::new(""))));
        assert!(!is_wayland_session(None));
    }

    #[test]
    fn x_buttons_follow_the_pointer_mapping() {
        let normal = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        assert_eq!(logical_button(1, &normal), Some(Button::Primary));
        assert_eq!(logical_button(2, &normal), Some(Button::Middle));
        assert_eq!(logical_button(3, &normal), Some(Button::Secondary));
        // The wheel and the side buttons aren't highlighted.
        for b in [0, 4, 5, 6, 7, 8, 9] {
            assert_eq!(logical_button(b, &normal), None);
        }
        // Left-handed (`xmodmap -e "pointer = 3 2 1"`): the right button is the primary one.
        let left_handed = [3, 2, 1, 4, 5];
        assert_eq!(logical_button(1, &left_handed), Some(Button::Secondary));
        assert_eq!(logical_button(3, &left_handed), Some(Button::Primary));
        // A button turned off, and one past a short map.
        assert_eq!(logical_button(2, &[1, 0, 3]), None);
        assert_eq!(logical_button(3, &[1]), Some(Button::Secondary));
        assert_eq!(logical_button(1, &[]), Some(Button::Primary));
    }

    #[test]
    fn z_images_put_the_frame_in_place_and_clear_the_rest() {
        // A 2 x 1 frame (half-covered red, opaque blue) at (1, 1) of a 3 x 2 area at (0, 0).
        let data = [0x80, 0, 0, 0x80, 0, 0, 0xFF, 0xFF];
        let frame = Rect::new(1, 1, 2, 1);
        let mut out = Vec::new();
        z_image(Rect::new(0, 0, 3, 2), Some((frame, &data, 8)), ByteOrder::LsbFirst, false, &mut out);
        let mut expected = vec![0u8; 24];
        expected[16..24].copy_from_slice(&[0, 0, 0x80, 0x80, 0xFF, 0, 0, 0xFF]);
        assert_eq!(out, expected);
        z_image(Rect::new(0, 0, 3, 2), Some((frame, &data, 8)), ByteOrder::MsbFirst, false, &mut out);
        assert_eq!(&out[16..24], &[0x80, 0x80, 0, 0, 0xFF, 0, 0, 0xFF]);
        // Not composited: the color unpremultiplied and opaque.
        z_image(Rect::new(0, 0, 3, 2), Some((frame, &data, 8)), ByteOrder::LsbFirst, true, &mut out);
        assert_eq!(&out[16..24], &[0, 0, 0xFF, 0xFF, 0xFF, 0, 0, 0xFF]);
        // Only the part of the frame inside the area, and an area with no frame is cleared.
        z_image(Rect::new(2, 1, 1, 1), Some((frame, &data, 8)), ByteOrder::LsbFirst, false, &mut out);
        assert_eq!(out, [0xFF, 0, 0, 0xFF]);
        z_image(Rect::new(0, 0, 2, 2), None, ByteOrder::LsbFirst, false, &mut out);
        assert_eq!(out, [0u8; 16]);
    }

    #[test]
    fn faint_pixels_are_left_out_without_compositing() {
        assert_eq!(unpremultiplied([10, 10, 10, OPAQUE_ALPHA - 1]), [0; 4]);
        assert_eq!(unpremultiplied([0x40, 0x20, 0, 0x40]), [0xFF, 0x80, 0, 0xFF]);
    }

    #[test]
    fn opaque_spans_follow_each_row() {
        // 4 x 2 at (10, 20): row 0 covered at 0, 1 and 3; row 1 at 2 to the end.
        let on = [0, 0, 0, 0xFF];
        let faint = [0, 0, 0, OPAQUE_ALPHA - 1];
        let rows = [on, on, faint, on, [0; 4], faint, on, on];
        let data: Vec<u8> = rows.iter().flatten().copied().collect();
        let spans = opaque_spans(Rect::new(10, 20, 4, 2), &data, 16);
        assert_eq!(spans, [Rect::new(10, 20, 2, 1), Rect::new(13, 20, 1, 1), Rect::new(12, 21, 2, 1)]);
    }

    #[test]
    fn put_image_requests_split_by_rows() {
        assert_eq!(rows_per_request(100, 24 + 400 * 10), 10);
        assert_eq!(rows_per_request(100, 24 + 399), 1);
        assert_eq!(rows_per_request(0, 1000), 244);
    }
}
