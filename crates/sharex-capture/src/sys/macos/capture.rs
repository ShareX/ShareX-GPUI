//! A monitor's pixels on macOS without the pointer (#1510). xcap draws a display with `CGWindowListCreateImage` over
//! every window (`kCGWindowListOptionAll`), and the Window Server's pointer window is one of them, so the arrow was in
//! every capture whether Show cursor was on or not. This draws the windows below the pointer's window instead.
//! The pointer's window is the Window Server's window at the cursor level (`kCGCursorWindowLevel`); with none listed (or no
//! list, as over SSH) every window is drawn, as xcap does.
//!
//! A window's own pixels (#1789, #1794): the Window Server keeps each window's image, so a window is drawn alone, with
//! nothing that covers it, its rounded corners transparent and, when asked, its shadow.
//!
//! These images are in the colours of the display (Display P3 on most Macs), and what ShareX saves has no profile, which
//! says sRGB: they are converted to it, or every colour came out duller.

use crate::PixelRect;
use image::RgbaImage;

/// The display `display_id` (xcap's monitor id) as an upright RGBA image at the display's pixel size, without the
/// pointer. `None` when the image can't be made, so the caller can fall back to xcap's.
///
/// `CGWindowListCreateImage` is deprecated in favour of ScreenCaptureKit; xcap's capture uses it too, and the move to
/// ScreenCaptureKit is planned (`sys/macos/mod.rs`).
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub(crate) fn display_image(display_id: u32) -> Option<RgbaImage> {
    use crate::sys::macos_windows::{list, pointer_window};
    use objc2_core_graphics::{CGDisplayBounds, CGWindowImageOption, CGWindowListCreateImage, CGWindowListOption};

    let rect = CGDisplayBounds(display_id);
    // Everything below the pointer's window; with no pointer window listed (or no list, as over SSH), xcap's own
    // options: every window.
    let pointer = list().and_then(|rows| pointer_window(&rows));
    let (option, below) = match pointer {
        Some(id) => (CGWindowListOption::OptionOnScreenBelowWindow, id),
        None => (CGWindowListOption::OptionAll, 0),
    };
    // Through `rgba`, which checks the format and straightens the alpha (an unexpected format falls back to xcap).
    let cg_image = CGWindowListCreateImage(rect, option, below, CGWindowImageOption::Default)?;
    rgba(&cg_image)
}

/// The window `window_id` (a `CGWindowID`) with its sheets, popovers and menus ([`window_with_attached`]) and nothing
/// else, as it shows in `rect` (desktop pixels, `scale` per point), at that size with straight alpha. With `shadow`
/// the window's shadow is drawn around it, else only the window. `None` when the image can't be made: the window is
/// gone, or the image has nothing in it (without Screen Recording other apps' windows are listed but not drawn).
///
/// [`window_with_attached`]: crate::sys::macos_windows::window_with_attached
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub(crate) fn window_image(window_id: u32, rect: PixelRect, scale: f32, shadow: bool) -> Option<RgbaImage> {
    use crate::sys::macos_windows::{list, window_with_attached};
    use objc2_core_foundation::CFArray;
    use objc2_core_graphics::{CGWindowImageOption, CGWindowListCreateImageFromArray};

    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let rows = list()?;
    // Not on screen: nothing of it to draw.
    if !rows.iter().any(|r| r.id == window_id) {
        return None;
    }
    let ids = window_with_attached(&rows, window_id);
    let mut values: Vec<*const std::ffi::c_void> = ids.iter().map(|&id| id as usize as *const std::ffi::c_void).collect();
    // SAFETY: the window list function takes an array of `CGWindowID`s stored as the values themselves, so no
    // callbacks; `values` outlives the call that copies them.
    let array = unsafe { CFArray::new(None, values.as_mut_ptr(), values.len() as isize, std::ptr::null()) }?;
    let create = |bounds, option| {
        // SAFETY: `array` holds window ids, as the function expects.
        unsafe { CGWindowListCreateImageFromArray(bounds, &array, option) }.and_then(|i| rgba(&i))
    };
    let image = if shadow {
        create(cg_rect(rect, scale), CGWindowImageOption::BestResolution)?
    } else {
        // `BoundsIgnoreFraming` leaves the shadow out only of the bounds the Window Server works out itself
        // (`CGRectNull`, as `screencapture -o` asks), so the corners have no shadow in them. Those bounds are the window's
        // when nothing attached to it reaches outside it; otherwise `rect` is drawn as it is.
        let null = objc2_core_foundation::CGRect::new(objc2_core_foundation::CGPoint::new(f64::INFINITY, f64::INFINITY), objc2_core_foundation::CGSize::ZERO);
        let option = CGWindowImageOption::BestResolution | CGWindowImageOption::BoundsIgnoreFraming;
        let own = create(null, option).filter(|i| fits(i.dimensions(), rect, scale));
        match own {
            Some(image) => image,
            None => create(cg_rect(rect, scale), option)?,
        }
    };
    if image.pixels().all(|p| p[3] == 0) {
        return None;
    }
    Some(sized(image, rect))
}

/// What is under the window `window_id` in `rect` (desktop pixels): every on-screen window below it and the desktop,
/// opaque, at `rect`'s size; the background a [`window_image`] is drawn over so that it shows as it does on the screen
/// when it is in front. `None` when the image can't be made.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub(crate) fn below_window_image(window_id: u32, rect: PixelRect, scale: f32) -> Option<RgbaImage> {
    use objc2_core_graphics::{CGWindowImageOption, CGWindowListCreateImage, CGWindowListOption};

    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let cg_image = CGWindowListCreateImage(cg_rect(rect, scale), CGWindowListOption::OptionOnScreenBelowWindow, window_id, CGWindowImageOption::BestResolution)?;
    let mut image = rgba(&cg_image)?;
    // Nothing is under the desktop's own pixels; any gap (off every monitor) is black, as a screenshot's.
    for p in image.pixels_mut() {
        p[3] = 255;
    }
    Some(sized(image, rect))
}

/// `rect` (desktop pixels) as a rectangle of global points.
#[cfg(target_os = "macos")]
fn cg_rect(rect: PixelRect, scale: f32) -> objc2_core_foundation::CGRect {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    let (x, y, w, h) = to_points(rect, scale);
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

/// A Window Server image as straight-alpha RGBA. `None` unless it is the 8-bit, 32-bit-per-pixel BGRA the Window Server
/// gives, the format `display_image` assumes.
#[cfg(target_os = "macos")]
fn rgba(cg_image: &objc2_core_graphics::CGImage) -> Option<RgbaImage> {
    use objc2_core_graphics::{CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo};

    let image = Some(cg_image);
    let (order, alpha) = (CGImage::byte_order_info(image), CGImage::alpha_info(image));
    // B, G, R, A in memory: a little-endian 32-bit pixel with its alpha (or the unused byte) first.
    let alpha_first = [CGImageAlphaInfo::PremultipliedFirst, CGImageAlphaInfo::First, CGImageAlphaInfo::NoneSkipFirst].contains(&alpha);
    if CGImage::bits_per_pixel(image) != 32 || CGImage::bits_per_component(image) != 8 || order != CGImageByteOrderInfo::Order32Little || !alpha_first {
        log::debug!("window image in an unexpected format: {} bits per pixel, byte order {order:?}, alpha {alpha:?}", CGImage::bits_per_pixel(image));
        return None;
    }
    // Drawn in sRGB, any colour with alpha is premultiplied.
    let converted = if in_srgb(cg_image) { None } else { drawn_in_srgb(cg_image) };
    let alpha = if converted.is_some() && alpha == CGImageAlphaInfo::First { CGImageAlphaInfo::PremultipliedFirst } else { alpha };
    let mut rgba = match converted {
        Some(rgba) => rgba,
        None => {
            let provider = CGImage::data_provider(image);
            let data = CGDataProvider::data(provider.as_deref())?.to_vec();
            to_rgba(&data, CGImage::width(image), CGImage::height(image), CGImage::bytes_per_row(image))?
        }
    };
    if alpha == CGImageAlphaInfo::PremultipliedFirst {
        unpremultiply(&mut rgba);
    } else if alpha == CGImageAlphaInfo::NoneSkipFirst {
        for p in rgba.pixels_mut() {
            p[3] = 255;
        }
    }
    Some(rgba)
}

/// Whether the image's colours are sRGB, or say nothing of what they are.
#[cfg(target_os = "macos")]
fn in_srgb(image: &objc2_core_graphics::CGImage) -> bool {
    use objc2_core_graphics::{CGColorSpace, CGImage, kCGColorSpaceSRGB};
    let Some(space) = CGImage::color_space(Some(image)) else { return true };
    // SAFETY: a constant of Core Graphics.
    CGColorSpace::name(Some(&space)).is_some_and(|name| *name == *unsafe { kCGColorSpaceSRGB })
}

/// The image's pixels as RGBA in sRGB, premultiplied; `None` when they can't be drawn.
#[cfg(target_os = "macos")]
fn drawn_in_srgb(image: &objc2_core_graphics::CGImage) -> Option<RgbaImage> {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB};

    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    if width == 0 || height == 0 {
        return None;
    }
    // SAFETY: a constant of Core Graphics.
    let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let mut rgba = vec![0u8; width * height * 4];
    // SAFETY: `rgba` holds `height` rows of `width * 4` bytes and outlives the context, which is dropped below.
    let context = unsafe { CGBitmapContextCreate(rgba.as_mut_ptr().cast(), width, height, 8, width * 4, Some(&srgb), CGImageAlphaInfo::PremultipliedLast.0) }?;
    CGContext::draw_image(Some(&context), CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width as f64, height as f64)), Some(image));
    drop(context);
    RgbaImage::from_raw(width as u32, height as u32, rgba)
}

/// Whether an image of `dimensions` covers `rect` (desktop pixels, `scale` per point): its size, or its size in
/// points at 1x (a window on a non-Retina monitor beside a Retina one comes at that monitor's resolution), within a
/// pixel's rounding.
fn fits(dimensions: (u32, u32), rect: PixelRect, scale: f32) -> bool {
    let (_, _, w, h) = to_points(rect, scale);
    let close = |size: (f64, f64)| (f64::from(dimensions.0) - size.0).abs() <= 1.0 && (f64::from(dimensions.1) - size.1).abs() <= 1.0;
    dimensions.0 > 0 && dimensions.1 > 0 && (close((f64::from(rect.width), f64::from(rect.height))) || close((w, h)))
}

/// `image` at `rect`'s size: a window on a monitor of a lower scale than the largest comes at that monitor's resolution.
fn sized(image: RgbaImage, rect: PixelRect) -> RgbaImage {
    if image.dimensions() == (rect.width, rect.height) {
        image
    } else {
        image::imageops::resize(&image, rect.width, rect.height, image::imageops::FilterType::Triangle)
    }
}

/// How far a window's shadow may reach past its bounds, in points: estimated, not measured (an active window's
/// shadow, the largest, is blurred over a few tens of points and offset downwards). Too much costs only transparent
/// pixels, which [`crate::transparent::auto_crop`] cuts away; too little cuts the shadow off straight.
const SHADOW_MARGIN_POINTS: f32 = 64.0;

/// [`SHADOW_MARGIN_POINTS`] in desktop pixels at `scale`, the space a capture with the shadow takes around the window.
pub(crate) fn shadow_margin(scale: f32) -> i32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (SHADOW_MARGIN_POINTS * scale).ceil() as i32
}

/// A rectangle in desktop pixels as global points `(x, y, width, height)`: desktop pixels are points times the largest
/// monitor scale on macOS.
fn to_points(rect: PixelRect, scale: f32) -> (f64, f64, f64, f64) {
    let scale = if scale.is_finite() && scale > 0.0 { f64::from(scale) } else { 1.0 };
    (f64::from(rect.x) / scale, f64::from(rect.y) / scale, f64::from(rect.width) / scale, f64::from(rect.height) / scale)
}

/// Premultiplied colours (the Window Server's) to straight ones, rounded to the nearest; transparent pixels become
/// transparent black.
pub(crate) fn unpremultiply(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        let a = u32::from(p[3]);
        match a {
            255 => {}
            0 => p.0 = [0; 4],
            _ => {
                for c in &mut p.0[..3] {
                    *c = crate::sys::unpremultiply_channel(u32::from(*c), a);
                }
            }
        }
    }
}

/// BGRA rows of `bytes_per_row` bytes (the Window Server may pad them) as RGBA of `width` x `height`.
fn to_rgba(data: &[u8], width: usize, height: usize, bytes_per_row: usize) -> Option<RgbaImage> {
    if width == 0 || height == 0 || bytes_per_row < width * 4 || data.len() < bytes_per_row * (height - 1) + width * 4 {
        return None;
    }
    let mut buffer = Vec::with_capacity(width * height * 4);
    for row in data.chunks(bytes_per_row).take(height) {
        buffer.extend_from_slice(&row[..width * 4]);
    }
    for bgra in buffer.as_chunks_mut::<4>().0 {
        bgra.swap(0, 2);
    }
    RgbaImage::from_raw(width as u32, height as u32, buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_bgra_rows_become_rgba() {
        // 2x2 pixels, rows padded to 12 bytes; the last row may end without its padding.
        let data = [
            1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0, //
            7, 8, 9, 255, 10, 11, 12, 255,
        ];
        let image = to_rgba(&data, 2, 2, 12).unwrap();
        assert_eq!(image.as_raw(), &[3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]);
    }

    #[test]
    fn premultiplied_colours_become_straight() {
        let mut image = RgbaImage::from_raw(4, 1, vec![10, 20, 30, 255, 64, 32, 0, 128, 5, 5, 5, 0, 255, 255, 255, 1]).unwrap();
        unpremultiply(&mut image);
        // Opaque stays; half covered doubles (64 * 255 / 128 = 127.5, rounded up); transparent is transparent black; a
        // colour over its alpha (noise from rounding) is kept at white.
        assert_eq!(image.as_raw(), &[10, 20, 30, 255, 128, 64, 0, 128, 0, 0, 0, 0, 255, 255, 255, 1]);
    }

    /// Colours as a Display P3 screen has them come out as the sRGB ones they show; sRGB ones stay as they are.
    #[cfg(target_os = "macos")]
    #[test]
    fn colours_of_the_display_become_srgb() {
        use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceDisplayP3, kCGColorSpaceSRGB};
        // B, G, R, A: what sRGB red is on a Display P3 screen, a gray and white, over a row of black.
        let mut pixels = [35u8, 51, 234, 255, 128, 128, 128, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
        let mut image = |name| {
            let space = CGColorSpace::with_name(Some(name)).unwrap();
            let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
            let context = unsafe { CGBitmapContextCreate(pixels.as_mut_ptr().cast(), 3, 2, 8, 12, Some(&space), info) }.unwrap();
            rgba(&CGBitmapContextCreateImage(Some(&context)).unwrap()).unwrap()
        };
        let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4);
        let p3 = image(unsafe { kCGColorSpaceDisplayP3 });
        for (x, y, colour) in [(0, 0, [255, 0, 0, 255]), (1, 0, [128, 128, 128, 255]), (2, 0, [255, 255, 255, 255]), (0, 1, [0, 0, 0, 255])] {
            assert!(near(p3.get_pixel(x, y).0, colour), "{:?} at {x},{y}", p3.get_pixel(x, y));
        }
        let srgb = image(unsafe { kCGColorSpaceSRGB });
        assert_eq!((srgb.get_pixel(0, 0).0, srgb.get_pixel(1, 0).0), ([234, 51, 35, 255], [128, 128, 128, 255]));
    }

    #[test]
    fn an_image_fits_a_rectangle_at_its_size_or_at_1x() {
        let rect = PixelRect { x: 0, y: 0, width: 1206, height: 1010 };
        // At the desktop's 2x, and at a 1x monitor's resolution.
        assert!(fits((1206, 1010), rect, 2.0));
        assert!(fits((603, 505), rect, 2.0));
        // A menu reaching out of the window makes the Window Server's own bounds bigger: not the window's.
        assert!(!fits((1206, 1300), rect, 2.0));
        assert!(!fits((1500, 1010), rect, 2.0));
        assert!(!fits((0, 0), rect, 2.0));
        // The same proportions at another size: a whole window where only part of it is in the rectangle.
        assert!(!fits((2412, 2020), rect, 2.0));
        assert!(!fits((402, 336), rect, 2.0));
    }

    #[test]
    fn a_smaller_image_is_resized_to_the_rectangle() {
        let rect = PixelRect { x: 5, y: 5, width: 4, height: 2 };
        assert_eq!(sized(RgbaImage::new(2, 1), rect).dimensions(), (4, 2));
        let same = RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 4]));
        assert_eq!(sized(same.clone(), rect), same);
    }

    #[test]
    fn the_shadow_margin_is_in_desktop_pixels() {
        assert_eq!(shadow_margin(2.0), (SHADOW_MARGIN_POINTS * 2.0) as i32);
        assert_eq!(shadow_margin(f32::NAN), SHADOW_MARGIN_POINTS as i32);
    }

    #[test]
    fn desktop_pixels_are_points_times_the_scale() {
        assert_eq!(to_points(PixelRect { x: 400, y: 200, width: 1206, height: 1010 }, 2.0), (200.0, 100.0, 603.0, 505.0));
        // A monitor left of the main display, and a scale that can't be used.
        assert_eq!(to_points(PixelRect { x: -300, y: 0, width: 30, height: 15 }, 1.5), (-200.0, 0.0, 20.0, 10.0));
        assert_eq!(to_points(PixelRect { x: 10, y: 20, width: 30, height: 40 }, 0.0), (10.0, 20.0, 30.0, 40.0));
    }

    #[test]
    fn an_empty_or_short_image_is_none() {
        assert!(to_rgba(&[], 0, 0, 0).is_none());
        assert!(to_rgba(&[0; 8], 2, 1, 4).is_none());
        // Fewer rows than the height: no image rather than a short one.
        assert!(to_rgba(&[0; 8], 2, 2, 8).is_none());
    }
}
