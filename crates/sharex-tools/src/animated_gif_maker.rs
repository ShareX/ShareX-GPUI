//! Animated GIF maker (`legacy/ShareX.Tools/Tools/AnimatedGifMaker/AnimatedGifMakerService.cs`): images become the frames
//! of an animated GIF, each fitted to the first image's size, with one delay for every frame and the loop setting.
//!
//! Frames go through legacy's adaptive quantizer and GIF writer (`AnimatedGifCreator` with `GIFQuality.Adaptive`), the
//! same ones the GIF trimmer's re-encode uses. The file is written beside the output under a temporary name and moved
//! over it once complete.

use crate::image_converter::GifQuality;
use crate::image_converter::gif::quantize;
use crate::image_resizer::{self, ImageResizeMode};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

/// `MaxPreviewDimension`: the preview's frames are at most this many pixels on their longer side.
pub const MAX_PREVIEW_DIMENSION: u32 = 1200;
/// The frame delay's limits in milliseconds (`ThrowIfLessThan(delay, 10)`, `ThrowIfGreaterThan(delay, 655350)`).
pub const MIN_DELAY: u32 = 10;
pub const MAX_DELAY: u32 = 655_350;
/// The repeat count's limit (`ushort.MaxValue`).
pub const MAX_REPEAT_COUNT: u32 = u16::MAX as u32;

/// `LoadImage` (`SkiaImageHelpers.LoadImage`): the format read from the content and the image turned by its EXIF
/// orientation, so a portrait phone photo isn't sideways and a PNG named `.jpg` loads.
fn load(path: &Path) -> Result<RgbaImage> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    image_resizer::load_image(path).with_context(|| format!("Unable to load image: {name}"))
}

fn validate(files: &[impl AsRef<Path>]) -> Result<()> {
    ensure!(files.len() >= 2, "At least two images are required.");
    Ok(())
}

/// `GetPreviewSize`: the size scaled down so its longer side is at most [`MAX_PREVIEW_DIMENSION`].
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let largest = width.max(height);
    if largest <= MAX_PREVIEW_DIMENSION {
        return (width, height);
    }
    let scale = f64::from(MAX_PREVIEW_DIMENSION) / f64::from(largest);
    // `Math.Round`: halves to even.
    (((f64::from(width) * scale).round_ties_even() as u32).max(1), ((f64::from(height) * scale).round_ties_even() as u32).max(1))
}

/// A frame fitted to `canvas` (`ImageResizerService.Resize(source, width, height, ImageResizeMode.Fit)`): the frame
/// itself when it already has that size.
fn fit(source: RgbaImage, canvas: (u32, u32)) -> Result<RgbaImage> {
    if source.dimensions() == canvas {
        return Ok(source);
    }
    image_resizer::resize_any_size(&source, canvas.0, canvas.1, ImageResizeMode::Fit)
}

/// `CreatePreviewFrames`: every image fitted to the first one's size, scaled down for the preview.
pub fn create_preview_frames(files: &[impl AsRef<Path>]) -> Result<Vec<RgbaImage>> {
    validate(files)?;
    let first = load(files[0].as_ref())?;
    let canvas = preview_size(first.width(), first.height());
    let mut frames = Vec::with_capacity(files.len());
    frames.push(fit(first, canvas)?);
    for file in &files[1..] {
        frames.push(fit(load(file.as_ref())?, canvas)?);
    }
    Ok(frames)
}

/// `Create`: writes the GIF to `output`, every frame `delay` milliseconds, looping `repeat_count` more times (0 for
/// forever) when `loop_animation` is on, and played once otherwise.
pub fn create(output: &Path, files: &[impl AsRef<Path>], delay: u32, loop_animation: bool, repeat_count: u32) -> Result<()> {
    validate(files)?;
    if !(MIN_DELAY..=MAX_DELAY).contains(&delay) {
        bail!("The frame delay must be from {MIN_DELAY} to {MAX_DELAY} milliseconds.");
    }
    ensure!(repeat_count <= MAX_REPEAT_COUNT, "The repeat count must be at most {MAX_REPEAT_COUNT}.");
    let folder = output.parent().filter(|p| !p.as_os_str().is_empty()).context("An output folder is required.")?;
    fs::create_dir_all(folder)?;
    let name = output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let temporary = folder.join(format!(".{name}.{nonce:x}.tmp"));
    let result = write(&temporary, files, delay, loop_animation, repeat_count).and_then(|()| {
        // `File.Move(temporary, output, overwrite: true)`.
        fs::rename(&temporary, output).or_else(|_| fs::copy(&temporary, output).map(|_| ())).context("moving the GIF into place")
    });
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write(path: &Path, files: &[impl AsRef<Path>], delay: u32, loop_animation: bool, repeat_count: u32) -> Result<()> {
    let first = load(files[0].as_ref())?;
    let canvas = first.dimensions();
    let mut writer = BufWriter::new(File::create(path)?);
    let mut add = |frame: RgbaImage, first_frame: bool| -> Result<()> {
        let indexed = quantize(&fit(frame, canvas)?, GifQuality::Adaptive)?;
        if first_frame {
            indexed.write_header(&mut writer)?;
            // `CreateApplicationExtensionBlock(Repeat)` only when looping.
            if loop_animation {
                writer.write_all(&crate::animated_gif_trimmer::netscape_loop_extension(repeat_count as u16))?;
            }
        }
        indexed.write_frame(&mut writer, delay)
    };
    add(first, true)?;
    for file in &files[1..] {
        add(load(file.as_ref())?, false)?;
    }
    writer.write_all(&[0x3B])?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, Rgba};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sharex-gif-maker-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(dir: &Path, name: &str, w: u32, h: u32, color: [u8; 4]) -> std::path::PathBuf {
        let path = dir.join(name);
        RgbaImage::from_pixel(w, h, Rgba(color)).save(&path).unwrap();
        path
    }

    #[test]
    fn the_preview_is_at_most_1200_on_its_longer_side() {
        assert_eq!(preview_size(800, 600), (800, 600));
        assert_eq!(preview_size(2400, 1200), (1200, 600));
        assert_eq!(preview_size(100, 3000), (40, 1200));
        // 1801 / 2 is 900.5: `Math.Round` takes the even 900.
        assert_eq!(preview_size(2400, 1801), (1200, 900));
    }

    #[test]
    fn a_gif_needs_two_images_and_a_valid_delay() {
        let dir = temp_dir("checks");
        let a = png(&dir, "a.png", 4, 4, [255, 0, 0, 255]);
        assert!(create(&dir.join("x.gif"), std::slice::from_ref(&a), 100, true, 0).is_err());
        assert!(create(&dir.join("x.gif"), &[a.clone(), a.clone()], 5, true, 0).is_err());
        assert!(create(&dir.join("x.gif"), &[a.clone(), a], 100, true, 70_000).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_frames_take_the_first_image_size_and_the_delay() {
        let dir = temp_dir("frames");
        let a = png(&dir, "a.png", 20, 10, [255, 0, 0, 255]);
        let b = png(&dir, "b.png", 40, 20, [0, 0, 255, 255]);
        let out = dir.join("out.gif");
        create(&out, &[a, b], 250, true, 3).unwrap();
        let data = fs::read(&out).unwrap();
        // The loop extension holds the repeat count.
        let at = data.windows(11).position(|w| w == b"NETSCAPE2.0").expect("loop extension");
        assert_eq!(u16::from_le_bytes([data[at + 13], data[at + 14]]), 3);
        let frames = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&data)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        for frame in &frames {
            assert_eq!(frame.buffer().dimensions(), (20, 10));
            assert_eq!(frame.delay().numer_denom_ms(), (250, 1));
        }
        // No temporary file is left.
        assert_eq!(fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn without_loop_there_is_no_loop_extension() {
        let dir = temp_dir("once");
        let a = png(&dir, "a.png", 8, 8, [0, 255, 0, 255]);
        let out = dir.join("once.gif");
        create(&out, &[&a, &a], 100, false, 0).unwrap();
        assert!(!fs::read(&out).unwrap().windows(11).any(|w| w == b"NETSCAPE2.0"));
        let _ = fs::remove_dir_all(dir);
    }
}
