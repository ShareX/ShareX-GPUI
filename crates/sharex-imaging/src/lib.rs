//! Image loading, saving and pixel operations.

pub mod color;
pub mod color_convert;
pub mod effects;

use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use std::path::Path;

/// `HelpersOptions.RotateImageByExifOrientationData` (on by default): whether loaded images are turned as their EXIF
/// orientation says.
static ROTATE_BY_EXIF_ORIENTATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Sets `HelpersOptions.RotateImageByExifOrientationData` from the application settings.
pub fn set_rotate_by_exif_orientation(rotate: bool) {
    ROTATE_BY_EXIF_ORIENTATION.store(rotate, std::sync::atomic::Ordering::Relaxed);
}

/// Whether loaded images are turned as their EXIF orientation says (`HelpersOptions.RotateImageByExifOrientationData`).
pub fn rotate_by_exif_orientation() -> bool {
    ROTATE_BY_EXIF_ORIENTATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// `SkiaImageHelpers.LoadImage`: any supported image as straight RGBA, turned as its EXIF orientation says when
/// [`rotate_by_exif_orientation`] is on.
pub fn load_image(path: &Path) -> Result<RgbaImage> {
    let reader = image::ImageReader::open(path).with_context(|| format!("opening {}", path.display()))?.with_guessed_format()?;
    decode_oriented(reader, rotate_by_exif_orientation()).with_context(|| format!("decoding {}", path.display()))
}

/// [`load_image`] from the bytes of a file (`SkiaImageHelpers.Decode`).
pub fn load_image_from_memory(bytes: &[u8]) -> Result<RgbaImage> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    Ok(decode_oriented(reader, rotate_by_exif_orientation())?)
}

/// The size [`load_image`] gives the image of a file, read without decoding its pixels.
pub fn image_size(path: &Path) -> Result<(u32, u32)> {
    use image::metadata::Orientation::{Rotate270, Rotate270FlipH, Rotate90, Rotate90FlipH};
    use image::ImageDecoder;
    let reader = image::ImageReader::open(path).with_context(|| format!("opening {}", path.display()))?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    let turned = rotate_by_exif_orientation() && matches!(decoder.orientation(), Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH));
    Ok(if turned { (h, w) } else { (w, h) })
}

/// The size `BitmapConversionHelpers.CreatePreview` makes of an image: within `max_w` x `max_h` with the image's aspect
/// ratio, never larger than the image, rounded half to even as .NET's `Math.Round`.
pub fn preview_size(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let scale = (max_w as f64 / width as f64).min(max_h as f64 / height as f64).min(1.0);
    (((width as f64 * scale).round_ties_even() as u32).max(1), ((height as f64 * scale).round_ties_even() as u32).max(1))
}

/// `Environment.MachineName`: on Windows the computer's NetBIOS name (`COMPUTERNAME`), elsewhere the host name up to
/// its first dot, as .NET reads it there. Empty when it can't be read. It is in this crate for the Text effect's
/// computer name; `sharex_core::sys` gives it to the rest of ShareX.
pub fn machine_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is writable for its whole length, which is what is passed.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]);
        name.split('.').next().unwrap_or_default().to_string()
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }
}

/// Decodes `reader` within the image crate's default limits (as `ImageReader::decode` does), turned as its EXIF
/// orientation says when `rotate` is on and converted to sRGB when the file carries an embedded ICC profile.
pub fn decode_oriented<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>, rotate: bool) -> image::ImageResult<RgbaImage> {
    use image::ImageDecoder;
    let mut decoder = reader.into_decoder()?;
    // `from_decoder` skips the allocation limit `decode` checks, so a tiny file claiming a huge size is refused here.
    image::Limits::default().reserve(decoder.total_bytes())?;
    let orientation = if rotate { decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms) } else { image::metadata::Orientation::NoTransforms };
    let icc_profile = decoder.icc_profile().ok().flatten();
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let mut rgba = image.into_rgba8();
    if let Some(icc) = icc_profile {
        convert_icc_to_srgb(&mut rgba, &icc);
    }
    Ok(rgba)
}

/// Converts `image`'s pixels from `icc_profile` to sRGB in place.
///
/// RGB and grayscale profiles are converted with `moxcms` while preserving alpha. Profiles that are empty,
/// malformed, or in another color space (such as CMYK, which the image decoders already convert to RGB) are left
/// untouched so decoding never fails on bad metadata.
pub fn convert_icc_to_srgb(image: &mut RgbaImage, icc_profile: &[u8]) {
    if icc_profile.is_empty() || image.as_raw().is_empty() {
        return;
    }
    let Ok(src_profile) = moxcms::ColorProfile::new_from_slice(icc_profile) else {
        return;
    };
    let dst_profile = moxcms::ColorProfile::new_srgb();
    let options = moxcms::TransformOptions::default();
    match src_profile.color_space {
        moxcms::DataColorSpace::Rgb => {
            let Ok(transform) = src_profile.create_transform_8bit(
                moxcms::Layout::Rgba,
                &dst_profile,
                moxcms::Layout::Rgba,
                options,
            ) else {
                return;
            };
            let mut dst = vec![0u8; image.as_raw().len()];
            if transform.transform(image.as_raw(), &mut dst).is_ok() {
                image.as_mut().copy_from_slice(&dst);
            }
        }
        moxcms::DataColorSpace::Gray => {
            let Ok(transform) = src_profile.create_transform_8bit(
                moxcms::Layout::GrayAlpha,
                &dst_profile,
                moxcms::Layout::Rgba,
                options,
            ) else {
                return;
            };
            let pixels = image.as_raw();
            let mut gray_alpha = Vec::with_capacity((pixels.len() / 4) * 2);
            for px in pixels.chunks_exact(4) {
                gray_alpha.push(px[0]);
                gray_alpha.push(px[3]);
            }
            let mut dst = vec![0u8; pixels.len()];
            if transform.transform(&gray_alpha, &mut dst).is_ok() {
                image.as_mut().copy_from_slice(&dst);
            }
        }
        _ => {}
    }
}

/// The format for a file extension, PNG when unknown.
pub fn format_for(path: &Path) -> ImageFormat {
    path.extension()
        .and_then(ImageFormat::from_extension)
        .unwrap_or(ImageFormat::Png)
}

/// Saves an image in the format of its extension. Formats without alpha (JPEG, BMP) get the image flattened
/// onto white, as ShareX does. The image is encoded before the file is touched, so one the format can't hold (an icon
/// over 256 pixels, a WebP over 16383) leaves the file that was there.
pub fn save_image(image: &RgbaImage, path: &Path) -> Result<()> {
    save_image_as(image, path, format_for(path))
}

/// [`save_image`] in `format`, whatever the extension.
pub fn save_image_as(image: &RgbaImage, path: &Path, format: ImageFormat) -> Result<()> {
    /// What `SkiaImageHelpers.Save` saves with.
    const JPEG_QUALITY: u8 = 100;
    write_file(path, &encode(image, format, JPEG_QUALITY)?)?;
    Ok(())
}

/// Writes `bytes` to `path`, over anything that is there. A write that fails half way (the disk is full) leaves what was
/// there before: the old file, or none.
pub fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    write_or_restore(path, |file| file.write_all(bytes))
}

fn write_or_restore(path: &Path, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    let new = !path.exists();
    // Read rather than moved aside: the file stays the same one, with its dates, its permissions and the links to it.
    let old = if path.is_file() { std::fs::read(path).ok() } else { None };
    let mut file = std::fs::File::create(path)?;
    write(&mut file).inspect_err(|_| {
        drop(file);
        if let Some(old) = old {
            // The room it had is free again.
            let _ = std::fs::write(path, old);
        } else if new {
            let _ = std::fs::remove_file(path);
        }
    })
}

/// An encoded image and its format.
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
}

impl Encoded {
    pub fn extension(&self) -> &'static str {
        match self.format {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Gif => "gif",
            ImageFormat::Bmp => "bmp",
            ImageFormat::WebP => "webp",
            ImageFormat::Tiff => "tif",
            ImageFormat::Ico => "ico",
            _ => "png",
        }
    }
}

/// Encodes `image` as `format`; JPEG and BMP are flattened onto white.
pub fn encode(image: &RgbaImage, format: ImageFormat, jpeg_quality: u8) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    match format {
        ImageFormat::Jpeg => {
            let rgb = flatten_onto(image, [255, 255, 255]);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100)).encode_image(&rgb)?;
        }
        ImageFormat::Bmp => flatten_onto(image, [255, 255, 255]).write_to(&mut out, format)?,
        ImageFormat::Png => {
            use image::ImageEncoder;
            // ShareX's default PNG compression level 1 is a fast compression.
            image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Adaptive)
                .write_image(image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgba8)?;
        }
        _ => image.write_to(&mut out, format)?,
    }
    Ok(out.into_inner())
}

/// `image::imageops::resize` with the colors weighted by their alpha ([`scale_by_alpha`]).
pub fn resize_filtered(image: &RgbaImage, width: u32, height: u32, filter: image::imageops::FilterType) -> RgbaImage {
    scale_by_alpha(image, |image| image::imageops::resize(image, width, height, filter))
}

/// `image::imageops::thumbnail`, the fast way to make an image much smaller, with the colors weighted by their alpha
/// ([`scale_by_alpha`]).
pub fn resize_thumbnail(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    scale_by_alpha(image, |image| image::imageops::thumbnail(image, width, height))
}

/// The `image` crate's scalers mix the four channels each on its own, so transparent pixels (black, mostly) would darken
/// what is beside them. Skia scales premultiplied pixels, and so does this.
fn scale_by_alpha(image: &RgbaImage, scale: impl FnOnce(&RgbaImage) -> RgbaImage) -> RgbaImage {
    if image.pixels().all(|p| p[3] == 255) {
        return scale(image);
    }
    let mut premultiplied = image.clone();
    for p in premultiplied.pixels_mut() {
        let a = u32::from(p[3]);
        p.0[..3].iter_mut().for_each(|c| *c = ((u32::from(*c) * a + 127) / 255) as u8);
    }
    let mut scaled = scale(&premultiplied);
    for p in scaled.pixels_mut() {
        let a = u32::from(p[3]);
        p.0[..3].iter_mut().for_each(|c| *c = if a == 0 { 0 } else { ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8 });
    }
    scaled
}

/// Composites onto an opaque background color.
pub fn flatten_onto(image: &RgbaImage, background: [u8; 3]) -> image::RgbImage {
    let mut out = image::RgbImage::new(image.width(), image.height());
    for (dst, src) in out.pixels_mut().zip(image.pixels()) {
        let a = src[3] as u32;
        let mix = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a) + 127) / 255) as u8;
        *dst = image::Rgb([mix(src[0], background[0]), mix(src[1], background[1]), mix(src[2], background[2])]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_the_format_cannot_hold_leaves_the_file_that_was_there() {
        let path = sharex_test_support::temp_path("save-image.ico");
        save_image(&RgbaImage::new(32, 32), &path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(save_image(&RgbaImage::new(300, 300), &path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_saved_jpeg_keeps_its_detail() {
        let path = sharex_test_support::temp_dir("save-jpeg").join("a.jpg");
        // Colored lines a pixel wide, as in the text of a screenshot.
        let image = RgbaImage::from_fn(64, 64, |x, _| image::Rgba(if x % 2 == 0 { [255, 255, 255, 255] } else { [200, 30, 30, 255] }));
        save_image(&image, &path).unwrap();
        let saved = load_image(&path).unwrap();
        let most = image.as_raw().iter().zip(saved.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(most <= 4, "{most}");
    }

    #[test]
    fn a_write_that_fails_leaves_what_was_there() {
        use std::io::Write as _;
        let path = sharex_test_support::temp_dir("write-file").join("a.png");
        let full = |file: &mut std::fs::File| file.write_all(b"half").and(Err(std::io::ErrorKind::StorageFull.into()));
        assert!(write_or_restore(&path, full).is_err());
        assert!(!path.exists());
        write_file(&path, b"the image").unwrap();
        assert!(write_or_restore(&path, full).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"the image");
        write_file(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn round_trips_png() {
        let dir = sharex_test_support::temp_dir("imaging");
        let path = dir.join("t.png");
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(1, 1, image::Rgba([10, 20, 30, 40]));
        save_image(&img, &path).unwrap();
        assert_eq!(load_image(&path).unwrap(), img);
    }

    #[test]
    fn transparent_pixels_do_not_darken_a_scaled_image() {
        use image::imageops::FilterType;
        // A white shape on nothing, its edge inside a pixel of the smaller image.
        let shape = RgbaImage::from_fn(90, 90, |x, y| if x > 10 && y > 10 { image::Rgba([255; 4]) } else { image::Rgba([0; 4]) });
        for scaled in [resize_thumbnail(&shape, 20, 20), resize_filtered(&shape, 20, 20, FilterType::Triangle), resize_filtered(&shape, 200, 200, FilterType::CatmullRom)] {
            assert!(scaled.pixels().any(|p| (1..255).contains(&p[3])));
            assert!(scaled.pixels().all(|p| p[3] == 0 || p.0[..3] == [255; 3]));
        }
        // Without any it is the plain scaler.
        let opaque = RgbaImage::from_fn(90, 90, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        assert_eq!(resize_thumbnail(&opaque, 20, 20), image::imageops::thumbnail(&opaque, 20, 20));
    }

    #[test]
    fn flattens_transparency_onto_white() {
        let img = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 0]));
        assert_eq!(flatten_onto(&img, [255, 255, 255]).get_pixel(0, 0).0, [255, 255, 255]);
    }

    /// A 4 x 2 JPEG whose EXIF orientation is 6 (turn 90 degrees clockwise to show).
    fn jpeg_with_orientation_6() -> Vec<u8> {
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(4, 2, image::Rgb([200, 0, 0])).write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg).unwrap();
        // "Exif\0\0", a little-endian TIFF header and one IFD entry: Orientation (0x0112), SHORT, 1, 6.
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        app1.extend_from_slice(&exif);
        jpeg.splice(2..2, app1);
        jpeg
    }

    #[test]
    fn exif_orientation_turns_the_image_only_when_the_setting_is_on() {
        let jpeg = jpeg_with_orientation_6();
        let read = |rotate| decode_oriented(image::ImageReader::new(std::io::Cursor::new(&jpeg)).with_guessed_format().unwrap(), rotate).unwrap();
        assert_eq!(read(true).dimensions(), (2, 4));
        assert_eq!(read(false).dimensions(), (4, 2));
        assert_eq!(load_image_from_memory(&jpeg).unwrap(), read(rotate_by_exif_orientation()));
    }

    fn expected_srgb_pixel(src_profile: &moxcms::ColorProfile, rgba: [u8; 4]) -> [u8; 4] {
        let dst_profile = moxcms::ColorProfile::new_srgb();
        let transform = src_profile
            .create_transform_8bit(moxcms::Layout::Rgba, &dst_profile, moxcms::Layout::Rgba, moxcms::TransformOptions::default())
            .unwrap();
        let mut out = [0u8; 4];
        transform.transform(&rgba, &mut out).unwrap();
        out
    }

    fn decode_bytes(bytes: &[u8]) -> RgbaImage {
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().unwrap();
        decode_oriented(reader, true).unwrap()
    }

    #[test]
    fn png_display_p3_icc_converts_to_srgb_and_round_trips() {
        use image::ImageEncoder;
        let p3 = moxcms::ColorProfile::new_display_p3();
        let icc = p3.encode().unwrap();
        // A saturated Display P3 pixel whose sRGB value differs visibly from its raw P3 bytes, with partial alpha.
        let p3_pixel = [200u8, 100, 50, 180];
        let expected = expected_srgb_pixel(&p3, p3_pixel);
        assert_ne!(expected, p3_pixel, "Display P3 pixel should shift when converted to sRGB");

        let img = RgbaImage::from_pixel(4, 4, image::Rgba(p3_pixel));
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).unwrap();

        let decoded = decode_bytes(&png);
        assert_eq!(decoded.get_pixel(1, 1).0, expected);

        // Re-encoding as PNG keeps the converted sRGB pixels intact without colour shift.
        let reencoded = encode(&decoded, ImageFormat::Png, 100).unwrap();
        assert_eq!(decode_bytes(&reencoded).get_pixel(1, 1).0, expected);
    }

    #[test]
    fn jpeg_display_p3_icc_converts_to_srgb_and_round_trips() {
        use image::ImageEncoder;
        let p3 = moxcms::ColorProfile::new_display_p3();
        let icc = p3.encode().unwrap();
        let p3_pixel = [200u8, 80, 40, 255];
        let expected = expected_srgb_pixel(&p3, p3_pixel);
        assert!((expected[0] as i16 - p3_pixel[0] as i16).abs() >= 8);

        let rgb = image::RgbImage::from_pixel(16, 16, image::Rgb([p3_pixel[0], p3_pixel[1], p3_pixel[2]]));
        let mut jpeg = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8).unwrap();

        let decoded = decode_bytes(&jpeg);
        let px = decoded.get_pixel(8, 8).0;
        for c in 0..3 {
            assert!((px[c] as i16 - expected[c] as i16).abs() <= 4, "channel {c}: got {}, expected {}", px[c], expected[c]);
        }
        assert_eq!(px[3], 255);

        let reencoded = encode(&decoded, ImageFormat::Jpeg, 95).unwrap();
        let px2 = decode_bytes(&reencoded).get_pixel(8, 8).0;
        for c in 0..3 {
            assert!((px2[c] as i16 - expected[c] as i16).abs() <= 6, "re-encoded channel {c}: got {}, expected {}", px2[c], expected[c]);
        }
    }

    #[test]
    fn webp_display_p3_icc_converts_to_srgb_and_round_trips() {
        use image::ImageEncoder;
        let p3 = moxcms::ColorProfile::new_display_p3();
        let icc = p3.encode().unwrap();
        let p3_pixel = [200u8, 100, 50, 140];
        let expected = expected_srgb_pixel(&p3, p3_pixel);

        let img = RgbaImage::from_pixel(4, 4, image::Rgba(p3_pixel));
        let mut webp = Vec::new();
        let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut webp);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).unwrap();

        let decoded = decode_bytes(&webp);
        assert_eq!(decoded.get_pixel(2, 2).0, expected);

        let reencoded = encode(&decoded, ImageFormat::WebP, 100).unwrap();
        assert_eq!(decode_bytes(&reencoded).get_pixel(2, 2).0, expected);
    }

    #[test]
    fn adobe_rgb_icc_converts_to_srgb_via_load_image() {
        use image::ImageEncoder;
        let adobe = moxcms::ColorProfile::new_adobe_rgb();
        let icc = adobe.encode().unwrap();
        // Green differs markedly between Adobe RGB and sRGB.
        let adobe_pixel = [40u8, 180, 60, 255];
        let expected = expected_srgb_pixel(&adobe, adobe_pixel);
        assert_ne!(expected, adobe_pixel);

        let dir = sharex_test_support::temp_dir("imaging-icc");
        let path = dir.join("adobe-rgb.png");
        let img = RgbaImage::from_pixel(2, 2, image::Rgba(adobe_pixel));
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).unwrap();
        std::fs::write(&path, &png).unwrap();

        let loaded = load_image(&path).unwrap();
        assert_eq!(loaded.get_pixel(0, 0).0, expected);
    }

    #[test]
    fn srgb_icc_profile_preserves_pixels_without_shift() {
        use image::ImageEncoder;
        let icc = moxcms::ColorProfile::new_srgb().encode().unwrap();
        let pixel = [123u8, 45, 210, 199];
        let img = RgbaImage::from_pixel(2, 2, image::Rgba(pixel));
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).unwrap();

        let decoded = decode_bytes(&png);
        let px = decoded.get_pixel(0, 0).0;
        for c in 0..3 {
            assert!((px[c] as i16 - pixel[c] as i16).abs() <= 1, "channel {c}: got {}, expected {}", px[c], pixel[c]);
        }
        assert_eq!(px[3], pixel[3]);
    }

    #[test]
    fn grayscale_icc_profile_converts_to_srgb_preserving_alpha() {
        use image::ImageEncoder;
        // Linear grayscale (gamma 1.0): 128 (~0.5 linear) maps to ~187 in sRGB.
        let gray_profile = moxcms::ColorProfile::new_gray_with_gamma(1.0);
        let icc = gray_profile.encode().unwrap();
        let gray_alpha = [128u8, 200u8];
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(icc).unwrap();
        encoder.write_image(&gray_alpha, 1, 1, image::ExtendedColorType::La8).unwrap();

        let decoded = decode_bytes(&png);
        let px = decoded.get_pixel(0, 0).0;
        assert!(px[0] > 175 && px[0] < 195, "linear 0.5 gray should lift to ~187 in sRGB, got {}", px[0]);
        assert_eq!(px[0], px[1]);
        assert_eq!(px[1], px[2]);
        assert_eq!(px[3], 200);
    }

    #[test]
    fn malformed_icc_profile_does_not_fail_decode() {
        use image::ImageEncoder;
        let pixel = [90u8, 120, 150, 220];
        let img = RgbaImage::from_pixel(2, 2, image::Rgba(pixel));
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.set_icc_profile(b"not-a-valid-icc-profile".to_vec()).unwrap();
        encoder.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).unwrap();

        let decoded = decode_bytes(&png);
        assert_eq!(decoded.get_pixel(0, 0).0, pixel);
    }
}
