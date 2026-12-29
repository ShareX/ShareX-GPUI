//! Animated GIF maker (`ShareX.Tools/Tools/AnimatedGifMaker/AnimatedGifMakerService.cs`): images become the frames
//! of an animated GIF, each fitted to the first image's size, with one delay for every frame and the loop setting.
//!
//! gifski encodes the frames, as it does GIF recordings, with a palette for each and only what changed written. The file
//! is written beside the output under a temporary name and moved over it once complete.

use crate::animated_gif_trimmer::TemporaryFile;
use crate::batch::{frames_at_once, map_at_once};
use crate::image_resizer::{self, ImageResizeMode};
use anyhow::{Context, Result, bail, ensure};
use gifski::collector::{Collector, ImgVec, RGBA8};
use image::RgbaImage;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

/// `MaxPreviewDimension`: the preview's frames are at most this many pixels on their longer side.
pub const MAX_PREVIEW_DIMENSION: u32 = 1200;
/// The frame delay's limits in milliseconds, which are gifski's. C# takes 10 to 655350, but browsers show a frame of 10
/// for 100.
pub const MIN_DELAY: u32 = 20;
pub const MAX_DELAY: u32 = 300_000;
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
    image_resizer::size_within(width, height, MAX_PREVIEW_DIMENSION)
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
    let at_once = frames_at_once(first.dimensions());
    let mut frames = Vec::with_capacity(files.len());
    let mut sources = sources(first, files);
    while frames.len() < files.len() {
        for frame in map_at_once(sources.by_ref().take(at_once).collect(), |source| fit(source.load()?, canvas)) {
            frames.push(frame?);
        }
    }
    Ok(frames)
}

/// A frame's image: the first one is loaded before the others, for its size.
enum Source<'a> {
    Loaded(RgbaImage),
    File(&'a Path),
}

impl Source<'_> {
    fn load(self) -> Result<RgbaImage> {
        match self {
            Source::Loaded(image) => Ok(image),
            Source::File(path) => load(path),
        }
    }
}

/// The images of `files`, the first of which is `first`.
fn sources<'a>(first: RgbaImage, files: &'a [impl AsRef<Path>]) -> impl Iterator<Item = Source<'a>> {
    std::iter::once(Source::Loaded(first)).chain(files[1..].iter().map(|file| Source::File(file.as_ref())))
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
    let temporary = TemporaryFile::create(output)?;
    write(temporary.file(), files, delay, loop_animation, repeat_count)?;
    // `File.Move(temporary, output, overwrite: true)`.
    temporary.persist(output)
}

fn write(file: &File, files: &[impl AsRef<Path>], delay: u32, loop_animation: bool, repeat_count: u32) -> Result<()> {
    let first = load(files[0].as_ref())?;
    let (width, height) = first.dimensions();
    ensure!(width.max(height) <= u16::MAX.into(), "A GIF can be at most {0} x {0} pixels.", u16::MAX);
    let (collector, encoder) = gifski::new(gifski::Settings {
        width: Some(width),
        height: Some(height),
        quality: 100,
        fast: false,
        repeat: match repeat_count {
            // Played once.
            _ if !loop_animation => gifski::Repeat::Finite(0),
            0 => gifski::Repeat::Infinite,
            count => gifski::Repeat::Finite(count as u16),
        },
    })?;
    let failed = &AtomicBool::new(false);
    let (fed, encoded) = thread::scope(|scope| -> Result<_> {
        let encoder = thread::Builder::new().name("gif-maker-encoder".into()).spawn_scoped(scope, move || -> Result<()> {
            let mut writer = BufWriter::new(file);
            encoder.write(&mut writer, &mut StopWhen(failed))?;
            writer.flush()?;
            Ok(())
        })?;
        let fed = feed(first, files, delay, collector);
        failed.store(fed.is_err(), Ordering::Relaxed);
        Ok((fed, encoder.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))))
    })?;
    // An image that can't be loaded is why the encoder stopped, not the other way around.
    fed?;
    encoded.context("Unable to encode the GIF")
}

/// Stops gifski once the flag is set.
struct StopWhen<'a>(&'a AtomicBool);

impl gifski::progress::ProgressReporter for StopWhen<'_> {
    fn increase(&mut self) -> bool {
        !self.0.load(Ordering::Relaxed)
    }
}

/// Hands every image to gifski, `delay` milliseconds apart.
fn feed(first: RgbaImage, files: &[impl AsRef<Path>], delay: u32, collector: Collector) -> Result<()> {
    let canvas = first.dimensions();
    let frame = |source: Source| -> Result<ImgVec<RGBA8>> {
        let image = fit(source.load()?, canvas)?;
        let pixels = image.as_raw().as_chunks::<4>().0.iter().map(|&[r, g, b, a]| RGBA8::new(r, g, b, a)).collect();
        Ok(ImgVec::new(pixels, canvas.0 as usize, canvas.1 as usize))
    };
    let at_once = frames_at_once(canvas);
    let mut sources = sources(first, files);
    let mut index = 0;
    while index < files.len() {
        for frame in map_at_once(sources.by_ref().take(at_once).collect(), frame) {
            // gifski takes the first frame's time off every frame's and shows the last frame for that long.
            let time = (index as f64 + 1.0) * f64::from(delay) / 1000.0;
            index += 1;
            if collector.add_frame_rgba(index - 1, frame?, time).is_err() {
                // gifski has stopped, and its own error says why.
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, Rgba};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = sharex_test_support::temp_path(format!("gif-maker-{name}"));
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
        assert!(create(&dir.join("x.gif"), &[a.clone(), a.clone()], MAX_DELAY + 1, true, 0).is_err());
        assert!(create(&dir.join("x.gif"), &[a.clone(), a], 100, true, 70_000).is_err());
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
        assert_eq!(fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(".sharex-gif-")).count(), 0);
    }

    /// More images than are worked on at once: every one is in the preview and in the file, in order.
    #[test]
    fn many_images_keep_their_order() {
        let dir = temp_dir("many");
        let colors: Vec<[u8; 4]> = (0..19u8).map(|i| [i * 13, 255 - i * 13, 40, 255]).collect();
        let files: Vec<_> = colors.iter().enumerate().map(|(i, &c)| png(&dir, &format!("{i}.png"), 6, 4, c)).collect();
        let preview = create_preview_frames(&files).unwrap();
        assert_eq!(preview.iter().map(|f| f.get_pixel(3, 2).0).collect::<Vec<_>>(), colors);
        let out = dir.join("many.gif");
        create(&out, &files, 100, true, 0).unwrap();
        let data = fs::read(&out).unwrap();
        let frames = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&data)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), colors.len());
        for (frame, color) in frames.iter().zip(&colors) {
            let shown = frame.buffer().get_pixel(3, 2).0;
            assert!(shown.iter().zip(color).all(|(a, b)| a.abs_diff(*b) <= 2), "{shown:?}, not {color:?}");
        }
        // One that can't be loaded is named, and nothing is written.
        let mut broken = files;
        broken[12] = dir.join("missing.png");
        let out = dir.join("broken.gif");
        assert!(create(&out, &broken, 100, true, 0).unwrap_err().to_string().contains("missing.png"));
        assert!(!out.exists());
    }

    /// An image's transparent part shows nothing of the images before it.
    #[test]
    fn transparent_images_stay_transparent() {
        let dir = temp_dir("transparent");
        let picture = |name: &str, color: [u8; 4], clear: std::ops::Range<u32>| {
            let path = dir.join(name);
            RgbaImage::from_fn(24, 16, |x, _| Rgba(if clear.contains(&x) { [0; 4] } else { color })).save(&path).unwrap();
            path
        };
        const CLEAR: [std::ops::Range<u32>; 5] = [0..0, 0..12, 12..24, 0..24, 6..18];
        let files: Vec<_> = CLEAR.into_iter().enumerate().map(|(i, clear)| picture(&format!("{i}.png"), [40 * i as u8, 200, 90, 255], clear)).collect();
        for first in 0..CLEAR.len() {
            // Each of them first, for what the encoder does with a first image.
            let order: Vec<usize> = (0..CLEAR.len()).map(|i| (first + i) % CLEAR.len()).collect();
            let out = dir.join(format!("out{first}.gif"));
            create(&out, &order.iter().map(|&i| files[i].clone()).collect::<Vec<_>>(), 20, true, 0).unwrap();
            let frames = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(fs::read(&out).unwrap())).unwrap().into_frames().collect_frames().unwrap();
            assert_eq!(frames.len(), order.len());
            for (frame, i) in frames.iter().zip(order) {
                assert_eq!(frame.delay().numer_denom_ms(), (20, 1));
                for (x, _, px) in frame.buffer().enumerate_pixels() {
                    assert_eq!(px.0[3], if CLEAR[i].contains(&x) { 0 } else { 255 }, "{first}: image {i} at {x}");
                }
            }
        }
    }

    #[test]
    fn without_loop_there_is_no_loop_extension() {
        let dir = temp_dir("once");
        let a = png(&dir, "a.png", 8, 8, [0, 255, 0, 255]);
        let out = dir.join("once.gif");
        create(&out, &[&a, &a], 100, false, 0).unwrap();
        assert!(!fs::read(&out).unwrap().windows(11).any(|w| w == b"NETSCAPE2.0"));
    }
}
