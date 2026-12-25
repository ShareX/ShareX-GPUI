//! The visible mouse cursor on X11 sessions (#1594): what `CursorData` reads with `GetCursorInfo` on Windows, read
//! through XFixes (`XFixesGetCursorImage`) as the cursor image, its hotspot and the pointer's position.
//!
//! Only on an X11 session: under XWayland the X server knows the cursor only while it is over an X window, so a
//! Wayland session gets no cursor from here and `wlr-screencopy` draws it into the captured pixels instead
//! ([`crate::sys::linux::wayland::wlr_screencopy`]). The pure conversion is also built for the tests on every system.

use image::RgbaImage;

/// The largest cursor accepted, per side. Cursor themes go up to 256 px; a server answering more is not trusted.
const MAX_SIDE: u16 = 1024;

/// XFixes cursor pixels (premultiplied `0xAARRGGBB`, row by row) as straight-alpha RGBA, and the desktop pixel the
/// image's top left goes to (the pointer minus the hotspot). `None` when the size is empty or over 1024, the slice
/// is shorter than the size, or every pixel is transparent (a hidden cursor, which would otherwise leave an empty
/// selectable annotation in Region Capture).
pub(crate) fn xfixes_cursor_to_rgba(width: u16, height: u16, x: i16, y: i16, xhot: u16, yhot: u16, argb: &[u32]) -> Option<(RgbaImage, (i32, i32))> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    let count = usize::from(width) * usize::from(height);
    let argb = argb.get(..count)?;
    if argb.iter().all(|p| p >> 24 == 0) {
        return None;
    }
    let mut rgba = Vec::with_capacity(count * 4);
    for &pixel in argb {
        let a = pixel >> 24;
        let channels = [(pixel >> 16) & 0xff, (pixel >> 8) & 0xff, pixel & 0xff];
        match a {
            0 => rgba.extend_from_slice(&[0, 0, 0, 0]),
            255 => rgba.extend_from_slice(&[channels[0] as u8, channels[1] as u8, channels[2] as u8, 255]),
            // Premultiplied: divide the alpha out again, rounded. A server may send a channel above its alpha.
            _ => {
                for c in channels {
                    rgba.push(crate::sys::unpremultiply_channel(c, a));
                }
                rgba.push(a as u8);
            }
        }
    }
    let image = RgbaImage::from_raw(u32::from(width), u32::from(height), rgba)?;
    Some((image, (i32::from(x) - i32::from(xhot), i32::from(y) - i32::from(yhot))))
}

/// The visible cursor as an image and the desktop pixel its top left goes to, on an X11 session; `None` elsewhere,
/// without XFixes 2, or when the cursor is hidden.
#[cfg(target_os = "linux")]
pub(crate) fn cursor_image() -> Option<(RgbaImage, (i32, i32))> {
    if !super::input::available() {
        return None;
    }
    cursor_image_from_display(None)
}

/// [`cursor_image`] on the X server `display` (the environment's when `None`). One connection per capture: a
/// capture is rare, and nothing is kept that a server restart could leave stale.
#[cfg(target_os = "linux")]
pub(crate) fn cursor_image_from_display(display: Option<&str>) -> Option<(RgbaImage, (i32, i32))> {
    use x11rb::protocol::xfixes::ConnectionExt as _;
    let (conn, _screen) = match x11rb::connect(display) {
        Ok(c) => c,
        Err(e) => {
            log::debug!("cursor: no X11 connection: {e}");
            return None;
        }
    };
    // The cursor image request is XFixes 2.
    let version = conn.xfixes_query_version(5, 0).ok()?.reply().ok()?;
    if version.major_version < 2 {
        log::debug!("cursor: XFixes {}.{} is too old", version.major_version, version.minor_version);
        return None;
    }
    let cursor = conn.xfixes_get_cursor_image().ok()?.reply().ok()?;
    xfixes_cursor_to_rgba(cursor.width, cursor.height, cursor.x, cursor.y, cursor.xhot, cursor.yhot, &cursor.cursor_image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(image: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        image.get_pixel(x, y).0
    }

    #[test]
    fn opaque_pixels_keep_their_channels() {
        let (image, _) = xfixes_cursor_to_rgba(2, 1, 0, 0, 0, 0, &[0xff10_2030, 0xffff_00ff]).unwrap();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(px(&image, 0, 0), [0x10, 0x20, 0x30, 255]);
        assert_eq!(px(&image, 1, 0), [255, 0, 255, 255]);
    }

    #[test]
    fn premultiplied_pixels_become_straight_alpha() {
        // Half-covered white: premultiplied (128, 128, 128, 128) is white at alpha 128.
        let (image, _) = xfixes_cursor_to_rgba(1, 2, 0, 0, 0, 0, &[0x8080_8080, 0x4000_4000]).unwrap();
        assert_eq!(px(&image, 0, 0), [255, 255, 255, 128]);
        // A quarter-covered green: (0, 64, 0, 64) is full green at alpha 64.
        assert_eq!(px(&image, 0, 1), [0, 255, 0, 64]);
    }

    #[test]
    fn channels_above_alpha_are_clamped() {
        let (image, _) = xfixes_cursor_to_rgba(1, 1, 0, 0, 0, 0, &[0x40ff_8040]).unwrap();
        assert_eq!(px(&image, 0, 0), [255, 255, 255, 64]);
    }

    #[test]
    fn transparent_pixels_are_zeroed() {
        let (image, _) = xfixes_cursor_to_rgba(2, 1, 0, 0, 0, 0, &[0x00ff_ffff, 0xff00_0000]).unwrap();
        assert_eq!(px(&image, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&image, 1, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn a_hidden_cursor_is_none() {
        assert!(xfixes_cursor_to_rgba(2, 2, 10, 10, 0, 0, &[0x00ff_ffff; 4]).is_none());
        assert!(xfixes_cursor_to_rgba(2, 2, 10, 10, 0, 0, &[0; 4]).is_none());
    }

    #[test]
    fn degenerate_sizes_and_short_slices_are_none() {
        let pixels = vec![0xffff_ffff_u32; 1025 * 1025];
        assert!(xfixes_cursor_to_rgba(0, 4, 0, 0, 0, 0, &pixels).is_none());
        assert!(xfixes_cursor_to_rgba(4, 0, 0, 0, 0, 0, &pixels).is_none());
        assert!(xfixes_cursor_to_rgba(1025, 4, 0, 0, 0, 0, &pixels).is_none());
        assert!(xfixes_cursor_to_rgba(4, 1025, 0, 0, 0, 0, &pixels).is_none());
        assert!(xfixes_cursor_to_rgba(1024, 1024, 0, 0, 0, 0, &pixels).is_some());
        assert!(xfixes_cursor_to_rgba(4, 4, 0, 0, 0, 0, &pixels[..15]).is_none());
        assert!(xfixes_cursor_to_rgba(4, 4, 0, 0, 0, 0, &pixels[..16]).is_some());
        // Pixels past the size are ignored, and a blank tail past it does not hide the cursor.
        assert!(xfixes_cursor_to_rgba(1, 1, 0, 0, 0, 0, &[0xffff_ffff, 0]).is_some());
        assert!(xfixes_cursor_to_rgba(1, 1, 0, 0, 0, 0, &[0, 0xffff_ffff]).is_none());
    }

    #[test]
    fn the_hotspot_is_subtracted_from_the_pointer() {
        let pixels = [0xffff_ffff_u32; 16];
        assert_eq!(xfixes_cursor_to_rgba(4, 4, 100, 50, 3, 2, &pixels).unwrap().1, (97, 48));
        // Desktop coordinates are negative on a monitor left of or above the primary one.
        assert_eq!(xfixes_cursor_to_rgba(4, 4, -1920, -10, 3, 2, &pixels).unwrap().1, (-1923, -12));
        assert_eq!(xfixes_cursor_to_rgba(4, 4, 1, 1, 3, 3, &pixels).unwrap().1, (-2, -2));
        assert_eq!(xfixes_cursor_to_rgba(4, 4, i16::MIN, i16::MIN, 3, 3, &pixels).unwrap().1, (i32::from(i16::MIN) - 3, i32::from(i16::MIN) - 3));
    }

    /// An X server on its own display, killed and its socket files removed when the guard drops, also after a failed
    /// assertion.
    #[cfg(target_os = "linux")]
    struct Xvfb {
        child: std::process::Child,
        display: String,
        number: u32,
    }

    #[cfg(target_os = "linux")]
    impl Xvfb {
        /// `None` when there is no `Xvfb` to run (the test is skipped).
        fn start() -> Option<Self> {
            use std::process::{Command, Stdio};
            for attempt in 0..20 {
                let number = 700 + (std::process::id() % 200) + attempt * 7;
                if std::path::Path::new(&format!("/tmp/.X{number}-lock")).exists() {
                    continue;
                }
                let display = format!(":{number}");
                let child = match Command::new("Xvfb").args([&display, "-screen", "0", "300x300x24", "-nolisten", "tcp", "-noreset"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("skipped: no Xvfb ({e})");
                        return None;
                    }
                };
                let server = Self { child, display, number };
                for _ in 0..100 {
                    if x11rb::connect(Some(&server.display)).is_ok() {
                        return Some(server);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            eprintln!("skipped: Xvfb did not start");
            None
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Xvfb {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_file(format!("/tmp/.X{}-lock", self.number));
            let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{}", self.number));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xvfb_cursor_is_read_at_the_hotspot() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt as _;
        let Some(server) = Xvfb::start() else { return };
        let status = std::process::Command::new("xsetroot").args(["-display", &server.display, "-cursor_name", "left_ptr"]).status();
        if !status.is_ok_and(|s| s.success()) {
            eprintln!("skipped: xsetroot could not set the cursor");
            return;
        }
        let (conn, screen) = x11rb::connect(Some(&server.display)).unwrap();
        let root = conn.setup().roots[screen].root;
        let warp = |x: i16, y: i16| {
            conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x, y).unwrap();
            conn.get_input_focus().unwrap().reply().unwrap();
        };
        warp(100, 120);
        let (image, (x1, y1)) = cursor_image_from_display(Some(&server.display)).expect("the cursor of the X server");
        assert!(image.pixels().any(|p| p.0[3] > 0), "the cursor has visible pixels");
        // The pointer is inside the image, whose top left is the pointer minus the hotspot.
        assert!(x1 <= 100 && y1 <= 120, "{x1},{y1}");
        assert!(x1 + image.width() as i32 > 100 && y1 + image.height() as i32 > 120, "{x1},{y1} {:?}", image.dimensions());
        warp(30, 40);
        let (_, (x2, y2)) = cursor_image_from_display(Some(&server.display)).expect("the cursor after the move");
        assert_eq!((x1 - x2, y1 - y2), (70, 80));
    }
}
