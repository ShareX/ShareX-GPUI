//! Pictures out of media files.

use anyhow::Result;
use image::{metadata::Orientation, ImageDecoder};
use std::path::Path;

pub use sharex_media::video::{Picture, VideoSource};

/// An image file, upright as its camera says and in sRGB.
pub(crate) fn read_image(path: &Path) -> Result<image::RgbaImage> {
    Ok(sharex_imaging::decode_oriented(image::ImageReader::open(path)?.with_guessed_format()?, true)?)
}

/// The size [`read_image`] gives, from the start of the file.
pub(crate) fn image_size(path: &Path) -> Result<(u32, u32)> {
    let mut decoder = image::ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let (width, height) = decoder.dimensions();
    Ok(match decoder.orientation().unwrap_or(Orientation::NoTransforms) {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_images_size_is_that_of_the_upright_picture() {
        let path = sharex_test_support::temp_path("image-size.jpg");
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(30, 20).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        // As a phone held upright writes it: turned by its EXIF orientation, 6.
        let tiff = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut segment = vec![0xFF, 0xE1];
        segment.extend((tiff.len() as u16 + 2).to_be_bytes());
        segment.extend(tiff);
        let turned = [&jpeg[..2], &segment, &jpeg[2..]].concat();
        for (bytes, size) in [(&jpeg, (30, 20)), (&turned, (20, 30))] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!((image_size(&path).unwrap(), read_image(&path).unwrap().dimensions()), (size, size));
        }
    }
}
