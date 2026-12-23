//! The mouse cursor's image on macOS: `NSCursor.currentSystemCursor`, the cursor the system shows whatever app is in
//! front, drawn at the desktop's pixel scale and placed by its hot spot at the pointer ([`super::pointer`]). Reading it
//! needs no permission. The system's cursor images carry their own drop shadow, which is drawn too.

use image::RgbaImage;
use objc2_app_kit::NSCursor;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};

/// The system's current cursor as an image and the desktop pixel its top left goes to; `None` when there is no current
/// cursor or its image can't be drawn. A cursor an app has hidden is still returned: `CGCursorIsVisible`, the only
/// check for that, is deprecated without a replacement.
pub fn cursor_image() -> Option<(RgbaImage, (i32, i32))> {
    // Deprecated for ScreenCaptureKit's `showsCursor`; the captures here come from the window list (xcap,
    // `CGWindowListCreateImage`), which never has the cursor, so this is the one way to draw it until ScreenCaptureKit
    // (R002 P3) replaces both.
    #[allow(deprecated)]
    let cursor = NSCursor::currentSystemCursor()?;
    let max_scale = crate::max_monitor_scale();
    let scale = f64::from(max_scale);
    let image = cursor.image();
    let size = image.size();
    let (width, height) = ((size.width * scale).round() as usize, (size.height * scale).round() as usize);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    let mut proposed = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64));
    // SAFETY: `proposed` is a valid rectangle; no context or hints.
    let cg = unsafe { image.CGImageForProposedRect_context_hints(&mut proposed, None, None) }?;
    let mut rgba = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives the context, which is dropped below.
    let context = unsafe {
        CGBitmapContextCreate(rgba.as_mut_ptr().cast(), width, height, 8, width * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0)
    }?;
    // The image's representation may be any size: drawn over the whole bitmap it is scaled to the desktop's pixels.
    CGContext::draw_image(Some(&context), CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64)), Some(&cg));
    drop(context);
    let mut rgba = RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    crate::sys::macos_capture::unpremultiply(&mut rgba);
    let hot = cursor.hotSpot();
    let (x, y) = super::pointer::cursor_position_at(max_scale)?;
    let left = x - (hot.x * scale).round() as i32;
    let top = y - (hot.y * scale).round() as i32;
    Some((rgba, (left, top)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_colours_come_back_straight() {
        let mut image = RgbaImage::from_raw(3, 1, vec![64, 32, 0, 128, 10, 20, 30, 255, 5, 5, 5, 0]).expect("three pixels");
        crate::sys::macos_capture::unpremultiply(&mut image);
        assert_eq!(image.into_raw(), [128, 64, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    /// The real cursor: on a Mac with a display it is there, at the desktop's scale, with some opaque pixels.
    #[test]
    fn the_cursor_is_read_when_shown() {
        let Some((image, _)) = cursor_image() else { return };
        assert!(image.width() >= 8 && image.height() >= 8, "{}x{}", image.width(), image.height());
        assert!(image.pixels().any(|p| p[3] == 255));
    }
}
