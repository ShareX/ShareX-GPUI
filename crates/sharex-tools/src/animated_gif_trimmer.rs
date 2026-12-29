//! Animated GIF trimmer (`ShareX.Tools/Tools/AnimatedGifTrimmer`): cut an animated GIF to a range of
//! frames, losslessly or by re-encoding, and optionally crop and scale it.
//!
//! Port of `GifLosslessTrimmer`, `AnimatedGifTrimmerDocument` and the selection, crop and size rules of
//! `AnimatedGifTrimmerViewModel`, without the window:
//! - [`GifTrimmerDocument`] opens a GIF, maps times to frames (all times are GIF centiseconds), renders a
//!   composed frame for the preview and the filmstrip, and exports a cut. A lossless export copies the
//!   header, the extension blocks and the selected frames' control and image blocks byte for byte, so the
//!   LZW data is never decoded or re-encoded. A re-encode composes every selected frame, crops and scales it
//!   with legacy's Mitchell sampling, and encodes it with gifski ([`crate::gif_encoder`]).
//! - [`GifTrimmerState`] is the view model's state: the playhead, the selection, the crop box, the output
//!   size and the trim mode, with the rules that keep them consistent.
//! - [`format_time`] and [`parse_time`] are the `HH:MM:SS.mmm` text of the start and end fields
//!   (`VideoTrimmerViewModel.FormatTime` and `TryParseTime`).
//!
//! No FFmpeg: like legacy, the trimmer reads GIF and copies its frames itself.
//!
//! Where this port differs from the C# app, and why:
//! - A re-encode merges frames that show the same as the one before them into one, shown for as long as all of
//!   them, where legacy writes each in full with its adaptive quantizer.
//! - Frames are decoded through the `image` crate, one frame at a time from its own bytes, and composed by
//!   the GIF disposal rules here, where legacy asks Skia. A frame is composed from the nearest earlier frame
//!   that does not depend on the ones before it, and the last composed canvas is kept, so playing forward
//!   decodes each frame once. Seeking backwards composes again from that earlier frame.
//! - The lossless copy reads the bytes loaded when the GIF was opened, not the file again, so a file
//!   changed on disk after opening cannot mix two versions into the output.
//! - A GIF that ends early or has a broken block is reported as not a valid GIF, where legacy shows .NET's
//!   end-of-stream message.
//! - Times turn into centiseconds with a tolerance of a billionth of a second before rounding down, so
//!   `0.29` seconds is frame boundary 29, not 28 as `Math.Floor(0.29 * 100)` gives in binary floating point.
//!   The filmstrip's twelve frames are picked in whole centiseconds for the same reason.
//! - [`GifTrimmerState::set_lossless`] is ignored while the GIF is cropped or scaled; legacy disables the
//!   Lossless option then instead.
//! - Opening only walks the blocks; a frame whose image data cannot be decoded fails when it is rendered or
//!   re-encoded, where legacy's Skia codec may refuse some such GIFs when they are opened.
//! - A GIF or an output whose canvas would take more than [`MAX_CANVAS_BYTES`] is refused with an error,
//!   where legacy would try to allocate it.
//! - [`format_time`] rounds to the millisecond. Legacy's `TimeSpan.FromSeconds` cuts the binary fraction
//!   down to whole ticks, so some frame boundaries print a millisecond low there (0.41 s as `.409`).

use crate::batch::{frames_at_once, map_at_once};
use crate::gif_encoder;
use crate::image_resizer::{draw_image, mitchell_kernel, resample, size_within};
use anyhow::{Context, Result, ensure};
use image::{ImageFormat, RgbaImage};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many frames the filmstrip shows (`LoadInputAsync`'s twelve thumbnails).
pub const THUMBNAIL_COUNT: usize = 12;

/// The largest dimension of a filmstrip thumbnail (`RenderFrame`'s default `maxDimension`).
pub const THUMBNAIL_MAX_DIMENSION: u32 = 640;

/// The largest output width or height the size fields accept (`NumericUpDown.Maximum`).
pub const MAX_OUTPUT_DIMENSION: u32 = 65_535;

/// The most memory one canvas may take, in bytes: 512 MiB, the allocation limit the `image` crate's
/// decoder works within by default. Every frame is composed on a canvas of the GIF's size and every output
/// frame on one of the output size, so a bigger one is refused rather than allocated. The limit is per
/// canvas: composing, restoring (disposal 3) and exporting at once hold a few such buffers together.
pub const MAX_CANVAS_BYTES: u64 = 512 * 1024 * 1024;

/// Whether a `width` x `height` RGBA canvas fits in [`MAX_CANVAS_BYTES`].
fn canvas_fits(width: u32, height: u32) -> bool {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .is_some_and(|bytes| bytes <= MAX_CANVAS_BYTES)
}

/// The delay of a frame without a graphic control extension, in centiseconds (`pendingDelay = 10`).
const DEFAULT_DELAY: u16 = 10;

/// Why the trimmer refused a GIF or an export. The messages are legacy's English strings; the window can
/// match on the variant to show the localized one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GifTrimmerError {
    /// `AnimatedGifTrimmer_InvalidGif`: not a GIF, a broken one, or fewer than two frames.
    InvalidGif,
    /// `AnimatedGifTrimmer_UnsupportedGif`: a plain text block, which draws on the canvas and so cannot be
    /// copied safely.
    UnsupportedGif,
    /// `AnimatedGifTrimmer_SourceOverwrite`: the output is the opened GIF itself.
    SourceOverwrite,
    /// `AnimatedGifTrimmer_OutputExtension`: the output does not end in `.gif`.
    OutputExtension,
    /// `AnimatedGifTrimmer_UseReencode`: the cut cannot be saved losslessly.
    UseReencode,
}

impl fmt::Display for GifTrimmerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidGif => "Select an animated GIF with at least two frames.",
            Self::UnsupportedGif => {
                "This GIF contains a plain-text graphic block that the lossless trimmer cannot copy safely."
            }
            Self::SourceOverwrite => {
                "Save the trimmed GIF with a different file name or in another folder."
            }
            Self::OutputExtension => "Use the .gif extension for the output file.",
            Self::UseReencode => {
                "This cut needs earlier frames and cannot be saved losslessly. Select Re-encode trim mode and save again."
            }
        })
    }
}

impl std::error::Error for GifTrimmerError {}

/// An area of the GIF in GIF pixels: the crop box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl CropRect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The right edge, exclusive.
    pub fn right(&self) -> u64 {
        u64::from(self.x) + u64::from(self.width)
    }

    /// The bottom edge, exclusive.
    pub fn bottom(&self) -> u64 {
        u64::from(self.y) + u64::from(self.height)
    }

    fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    fn contains(&self, other: &CropRect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
}

/// What an export ended with, when it did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GifExportOutcome {
    /// The trimmed GIF was written to the output path.
    Saved,
    /// The lossless cut needs frames before its start; nothing was written. Legacy shows
    /// [`GifTrimmerError::UseReencode`].
    NeedsReencode,
    /// The export was cancelled; nothing was written.
    Cancelled,
}

/// What to export: the state's selection, crop and size at the moment the user saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifExportRequest {
    /// The first frame to keep.
    pub first_frame: usize,
    /// The frame after the last one to keep.
    pub end_frame: usize,
    /// Re-encode instead of copying the frames losslessly. Forced on when the GIF is cropped or scaled.
    pub reencode: bool,
    /// The area of the GIF to keep, in GIF pixels.
    pub crop: CropRect,
    /// The size of the saved GIF; the cropped area is scaled to it.
    pub width: u32,
    pub height: u32,
}

// ---------------------------------------------------------------------------------------------------------
// The GIF block structure (`GifLosslessTrimmer`).
// ---------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Extension,
    GraphicControl,
    Image,
}

#[derive(Debug, Clone, Copy)]
struct Block {
    offset: usize,
    len: usize,
    kind: BlockKind,
    /// The frame a control or image block belongs to; `None` for other extensions.
    frame: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    /// The delay as stored, in centiseconds.
    delay: u16,
    left: u16,
    top: u16,
    width: u16,
    height: u16,
    covers_screen: bool,
    /// The graphic control extension's transparency flag.
    may_contain_transparency: bool,
    disposal: u8,
    control_block: Option<usize>,
    image_block: usize,
}

/// The parsed blocks of a GIF: where the header ends, every block in file order, and the frames.
#[derive(Debug, Clone)]
struct GifStructure {
    width: u16,
    height: u16,
    header_len: usize,
    blocks: Vec<Block>,
    frames: Vec<Frame>,
    /// The NETSCAPE2.0 or ANIMEXTS1.0 loop extension's repeat count (0 loops forever), when there is one.
    repeat_count: Option<u16>,
    /// For each frame, the nearest frame at or before it that composes on a blank canvas.
    independent: Vec<usize>,
}

/// A reader over the file's bytes that turns running out of data into [`GifTrimmerError::InvalidGif`].
struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8, GifTrimmerError> {
        let value = *self
            .data
            .get(self.position)
            .ok_or(GifTrimmerError::InvalidGif)?;
        self.position += 1;
        Ok(value)
    }

    fn bytes(&mut self, count: usize) -> Result<&'a [u8], GifTrimmerError> {
        let end = self
            .position
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or(GifTrimmerError::InvalidGif)?;
        let slice = &self.data[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), GifTrimmerError> {
        self.bytes(count).map(|_| ())
    }

    fn skip_sub_blocks(&mut self) -> Result<(), GifTrimmerError> {
        loop {
            let length = self.byte()?;
            if length == 0 {
                return Ok(());
            }
            self.skip(usize::from(length))?;
        }
    }
}

fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

impl GifStructure {
    /// `GifLosslessTrimmer.Parse`: walk the blocks without decoding any image data. `minimum_frames` is 2
    /// for a GIF the user opens, as legacy requires, and 1 for checking a trimmed one.
    fn parse(data: &[u8], minimum_frames: usize) -> Result<Self, GifTrimmerError> {
        use GifTrimmerError::{InvalidGif, UnsupportedGif};

        let mut reader = Reader { data, position: 0 };
        let header = reader.bytes(13)?;
        if &header[..6] != b"GIF87a" && &header[..6] != b"GIF89a" {
            return Err(InvalidGif);
        }
        let width = word(header, 6);
        let height = word(header, 8);
        if width == 0 || height == 0 {
            return Err(InvalidGif);
        }
        if header[10] & 0x80 != 0 {
            reader.skip(3 << ((header[10] & 7) + 1))?;
        }
        let header_len = reader.position;

        let mut blocks = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        let mut pending_control: Option<usize> = None;
        let mut pending_delay = DEFAULT_DELAY;
        let mut pending_packed = 0_u8;
        let mut repeat_count = None;

        loop {
            let offset = reader.position;
            match reader.byte()? {
                0x21 => {
                    let label = reader.byte()?;
                    if label == 0xF9 {
                        if pending_control.is_some() || reader.byte()? != 4 {
                            return Err(InvalidGif);
                        }
                        let control = reader.bytes(4)?;
                        if reader.byte()? != 0 {
                            return Err(InvalidGif);
                        }
                        pending_control = Some(blocks.len());
                        pending_packed = control[0];
                        pending_delay = word(control, 1);
                        blocks.push(Block {
                            offset,
                            len: reader.position - offset,
                            kind: BlockKind::GraphicControl,
                            frame: None,
                        });
                    } else {
                        // Plain Text is a graphic-rendering block, so it may alter the canvas and consume a
                        // graphic control extension.
                        if label == 0x01 {
                            return Err(UnsupportedGif);
                        }
                        if label == 0xFF
                            && let Some(repeat) = loop_extension(data, reader.position)
                        {
                            repeat_count = Some(repeat);
                        }
                        reader.skip_sub_blocks()?;
                        blocks.push(Block {
                            offset,
                            len: reader.position - offset,
                            kind: BlockKind::Extension,
                            frame: None,
                        });
                    }
                }
                0x2C => {
                    let descriptor = reader.bytes(9)?;
                    let left = word(descriptor, 0);
                    let top = word(descriptor, 2);
                    let frame_width = word(descriptor, 4);
                    let frame_height = word(descriptor, 6);
                    if frame_width == 0
                        || frame_height == 0
                        || u32::from(left) + u32::from(frame_width) > u32::from(width)
                        || u32::from(top) + u32::from(frame_height) > u32::from(height)
                    {
                        return Err(InvalidGif);
                    }
                    if descriptor[8] & 0x80 != 0 {
                        reader.skip(3 << ((descriptor[8] & 7) + 1))?;
                    }
                    reader.byte()?; // The LZW minimum code size.
                    reader.skip_sub_blocks()?;

                    let frame_index = frames.len();
                    if let Some(control) = pending_control {
                        blocks[control].frame = Some(frame_index);
                    }
                    frames.push(Frame {
                        delay: pending_delay,
                        left,
                        top,
                        width: frame_width,
                        height: frame_height,
                        covers_screen: left == 0
                            && top == 0
                            && frame_width == width
                            && frame_height == height,
                        may_contain_transparency: pending_packed & 1 != 0,
                        disposal: (pending_packed >> 2) & 7,
                        control_block: pending_control,
                        image_block: blocks.len(),
                    });
                    blocks.push(Block {
                        offset,
                        len: reader.position - offset,
                        kind: BlockKind::Image,
                        frame: Some(frame_index),
                    });
                    pending_control = None;
                    pending_delay = DEFAULT_DELAY;
                    pending_packed = 0;
                }
                0x3B => {
                    if pending_control.is_some() || frames.len() < minimum_frames {
                        return Err(InvalidGif);
                    }
                    let mut gif = Self {
                        width,
                        height,
                        header_len,
                        blocks,
                        frames,
                        repeat_count,
                        independent: Vec::new(),
                    };
                    gif.independent = gif.find_independent_starts();
                    return Ok(gif);
                }
                _ => return Err(InvalidGif),
            }
        }
    }

    /// `GifLosslessTrimmer.CanCopySelection`: a cut can be copied unless its first frame restores the
    /// canvas from before itself (disposal 3) for a frame that follows it.
    fn can_copy_selection(&self, first_frame: usize, end_frame: usize) -> bool {
        first_frame == 0 || end_frame == first_frame + 1 || self.frames[first_frame].disposal != 3
    }

    /// `GifLosslessTrimmer.NeedsVisualValidation`: whether the copied first frame might show something else
    /// without the frames before it, so the result is checked pixel by pixel.
    fn needs_visual_validation(&self, first_frame: usize) -> bool {
        let frame = &self.frames[first_frame];
        first_frame > 0 && (!frame.covers_screen || frame.may_contain_transparency)
    }

    /// The nearest frame at or before `index` that can be composed on a blank canvas: the first frame, a
    /// frame that paints the whole screen with no transparent pixels, or a frame after one that cleared the
    /// whole screen. Not a frame that restores the canvas from before itself (disposal 3): the frames after
    /// it need that canvas, so composing must start earlier.
    fn independent_start(&self, index: usize) -> usize {
        self.independent[index]
    }

    /// [`GifStructure::independent_start`] for every frame, found once in a forward pass.
    fn find_independent_starts(&self) -> Vec<usize> {
        let mut starts: Vec<usize> = Vec::with_capacity(self.frames.len());
        for (i, frame) in self.frames.iter().enumerate() {
            let start = if i == 0 {
                0
            } else {
                let previous = &self.frames[i - 1];
                if (frame.covers_screen && !frame.may_contain_transparency && frame.disposal != 3)
                    || (previous.disposal == 2 && previous.covers_screen)
                {
                    i
                } else {
                    starts[i - 1]
                }
            };
            starts.push(start);
        }
        starts
    }
}

/// `TryReadLoopExtension`: the repeat count of a NETSCAPE2.0 or ANIMEXTS1.0 application extension whose
/// data starts at `position` (just after the 0xFF label), or `None` for any other application extension.
fn loop_extension(data: &[u8], position: usize) -> Option<u16> {
    let bytes = data.get(position..position + 16)?;
    if bytes[0] != 11 || (&bytes[1..12] != b"NETSCAPE2.0" && &bytes[1..12] != b"ANIMEXTS1.0") {
        return None;
    }
    if bytes[12] != 3 || bytes[13] != 1 {
        return None;
    }
    Some(word(bytes, 14))
}

// ---------------------------------------------------------------------------------------------------------
// Decoding and composing frames.
// ---------------------------------------------------------------------------------------------------------

/// Decode one frame on its own: a one-frame GIF is built from the header, the global palette, the frame's
/// control extension and its image block moved to the origin, and decoded by the `image` crate. The result
/// is the frame's own rectangle, transparent where the frame is transparent.
fn decode_frame(data: &[u8], gif: &GifStructure, index: usize) -> Result<RgbaImage> {
    let frame = &gif.frames[index];
    let image = &gif.blocks[frame.image_block];
    let mut single = Vec::with_capacity(gif.header_len + image.len + 16);
    single.extend_from_slice(b"GIF89a");
    single.extend_from_slice(&frame.width.to_le_bytes());
    single.extend_from_slice(&frame.height.to_le_bytes());
    single.extend_from_slice(&data[10..gif.header_len]); // Flags, background, aspect, global palette.
    if let Some(control) = frame.control_block {
        let control = &gif.blocks[control];
        single.extend_from_slice(&data[control.offset..control.offset + control.len]);
    }
    let image_bytes = &data[image.offset..image.offset + image.len];
    single.push(0x2C);
    single.extend_from_slice(&[0, 0, 0, 0]); // Left and top.
    single.extend_from_slice(&image_bytes[5..]);
    single.push(0x3B);

    let decoded = image::load_from_memory_with_format(&single, ImageFormat::Gif)
        .with_context(|| format!("Frame {index} decoding failed."))?
        .into_rgba8();
    ensure!(
        decoded.dimensions() == (u32::from(frame.width), u32::from(frame.height)),
        "Frame {index} decoding failed."
    );
    Ok(decoded)
}

/// The GIF canvas, composed frame by frame with the disposal rules: 2 clears the frame's area to
/// transparent, 3 restores the canvas from before the frame, and anything else keeps it.
struct Compositor {
    canvas: RgbaImage,
    /// How many frames are composed: the canvas shows frame `next - 1`, before its disposal.
    next: usize,
    /// Whether frame `next - 1` is disposed before the next one is drawn. Not when composing started at
    /// `next` on a blank canvas, which already is what the frames before left. False until the first frame
    /// is drawn, so it also tells whether the canvas shows a frame at all, which `compose_to` relies on.
    dispose_previous: bool,
    /// The canvas before frame `next - 1`, kept when that frame restores it (disposal 3).
    restore: Option<RgbaImage>,
}

impl Compositor {
    /// A blank canvas, ready to draw `start`, which must be an [`GifStructure::independent_start`].
    fn starting_at(gif: &GifStructure, start: usize) -> Self {
        Self {
            canvas: RgbaImage::new(u32::from(gif.width), u32::from(gif.height)),
            next: start,
            dispose_previous: false,
            restore: None,
        }
    }

    /// Dispose of the frame shown and draw the next one over the canvas.
    fn draw_next(&mut self, data: &[u8], gif: &GifStructure) -> Result<()> {
        let frame = gif.frames[self.next];
        // Decode first, so a failure leaves the canvas as it was.
        let pixels = decode_frame(data, gif, self.next)?;

        if self.dispose_previous {
            let previous = &gif.frames[self.next - 1];
            match previous.disposal {
                2 => {
                    for y in previous.top..previous.top + previous.height {
                        for x in previous.left..previous.left + previous.width {
                            self.canvas
                                .put_pixel(u32::from(x), u32::from(y), image::Rgba([0; 4]));
                        }
                    }
                }
                3 => {
                    if let Some(restore) = self.restore.take() {
                        self.canvas = restore;
                    }
                }
                _ => {}
            }
        }
        self.restore = (frame.disposal == 3).then(|| self.canvas.clone());

        for (x, y, pixel) in pixels.enumerate_pixels() {
            if pixel.0[3] != 0 {
                self.canvas
                    .put_pixel(u32::from(frame.left) + x, u32::from(frame.top) + y, *pixel);
            }
        }
        self.next += 1;
        self.dispose_previous = true;
        Ok(())
    }
}

/// Compose frame `index`, continuing from `compositor` when it is on the way there. Returns `Ok(false)`
/// when cancelled, with `compositor` left at a valid earlier frame.
fn compose_to(
    data: &[u8],
    gif: &GifStructure,
    compositor: &mut Option<Compositor>,
    index: usize,
    is_cancel_requested: &dyn Fn() -> bool,
) -> Result<bool> {
    if is_cancel_requested() {
        return Ok(false);
    }
    let start = gif.independent_start(index);
    let reusable = compositor.as_ref().is_some_and(|current| {
        // A compositor that has drawn nothing yet (cancelled or failed on its first frame) holds a
        // blank canvas, not frame `next - 1`.
        current.dispose_previous && current.next > start && current.next <= index + 1
    });
    if !reusable {
        *compositor = Some(Compositor::starting_at(gif, start));
    }
    let current = compositor.as_mut().expect("set above");
    while current.next <= index {
        if is_cancel_requested() {
            return Ok(false);
        }
        current.draw_next(data, gif)?;
    }
    Ok(true)
}

/// Draw `area` of `source` onto a `width` x `height` canvas with Mitchell sampling. `copy_same_size` copies
/// instead when nothing is scaled, as `SkiaImageHelpers.Resize` does for the preview through its
/// `DrawImage` helper; `CropAndResize` draws through `SKCanvas.DrawImage` directly and always samples.
fn crop_and_resize(
    source: &RgbaImage,
    area: CropRect,
    width: u32,
    height: u32,
    copy_same_size: bool,
) -> RgbaImage {
    let source_rect = (
        area.x as f32,
        area.y as f32,
        area.right() as f32,
        area.bottom() as f32,
    );
    let destination = (0, 0, width, height);
    let mut canvas = RgbaImage::new(width, height);
    if copy_same_size {
        draw_image(source, source_rect, destination, &mut canvas);
    } else {
        resample(mitchell_kernel, source, source_rect, destination, &mut canvas);
    }
    canvas
}

/// Seconds to centiseconds, rounded down, allowing for the binary error of a value that was centiseconds
/// divided by 100.
fn floor_centiseconds(seconds: f64) -> i64 {
    if !seconds.is_finite() {
        return if seconds > 0.0 { i64::MAX } else { 0 };
    }
    (seconds * 100.0 + 1e-7).floor() as i64
}

// ---------------------------------------------------------------------------------------------------------
// The document (`AnimatedGifTrimmerDocument`).
// ---------------------------------------------------------------------------------------------------------

/// An opened GIF: its bytes, its blocks and its timeline. Shared between the window and the threads that
/// render and export it (`Send` and `Sync`).
pub struct GifTrimmerDocument {
    file_path: PathBuf,
    data: Vec<u8>,
    gif: GifStructure,
    /// Frame start times in centiseconds, with the total duration as the last entry.
    starts: Vec<u64>,
    /// The last canvas composed for [`GifTrimmerDocument::render_frame`].
    cache: Mutex<Option<Compositor>>,
}

impl fmt::Debug for GifTrimmerDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GifTrimmerDocument")
            .field("file_path", &self.file_path)
            .field("width", &self.width())
            .field("height", &self.height())
            .field("frame_count", &self.frame_count())
            .finish_non_exhaustive()
    }
}

impl GifTrimmerDocument {
    /// `AnimatedGifTrimmerDocument.Open`: read and parse a GIF. It must exist, end in `.gif`, and have at
    /// least two frames and no plain text block.
    pub fn open(file_path: &Path) -> Result<Self> {
        if !has_gif_extension(file_path) {
            return Err(GifTrimmerError::InvalidGif.into());
        }
        // Resolved first, so the file checked, the bytes read and the source the export protects are one
        // file whatever the working folder does later.
        let file_path =
            std::path::absolute(file_path).with_context(|| file_path.display().to_string())?;
        if !file_path.is_file() {
            return Err(GifTrimmerError::InvalidGif.into());
        }
        let data = fs::read(&file_path).with_context(|| file_path.display().to_string())?;
        Self::from_bytes(file_path, data)
    }

    fn from_bytes(file_path: PathBuf, data: Vec<u8>) -> Result<Self> {
        let gif = GifStructure::parse(&data, 2)?;
        ensure!(
            canvas_fits(u32::from(gif.width), u32::from(gif.height)),
            "The GIF is too large to open: {} x {} pixels.",
            gif.width,
            gif.height
        );
        let mut starts = Vec::with_capacity(gif.frames.len() + 1);
        starts.push(0_u64);
        for frame in &gif.frames {
            // `GetDelay`: a delay of 0 counts as 1.
            let delay = u64::from(frame.delay.max(1));
            starts.push(starts.last().copied().unwrap_or(0) + delay);
        }
        Ok(Self {
            file_path,
            data,
            gif,
            starts,
            cache: Mutex::new(None),
        })
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn width(&self) -> u32 {
        u32::from(self.gif.width)
    }

    pub fn height(&self) -> u32 {
        u32::from(self.gif.height)
    }

    pub fn frame_count(&self) -> usize {
        self.gif.frames.len()
    }

    /// The whole GIF as a crop box.
    pub fn bounds(&self) -> CropRect {
        CropRect::new(0, 0, self.width(), self.height())
    }

    /// The loop extension's repeat count, 0 for forever, or `None` when the GIF has no loop extension.
    pub fn repeat_count(&self) -> Option<u16> {
        self.gif.repeat_count
    }

    /// The length of the GIF in centiseconds.
    pub fn duration_centiseconds(&self) -> u64 {
        *self.starts.last().expect("at least one entry")
    }

    /// The length of the GIF in seconds.
    pub fn duration(&self) -> f64 {
        self.duration_centiseconds() as f64 / 100.0
    }

    /// When frame `index` starts, in centiseconds. `index` may be [`GifTrimmerDocument::frame_count`], the
    /// end of the GIF.
    #[cfg(test)]
    pub fn frame_start_centiseconds(&self, index: usize) -> u64 {
        self.starts[index]
    }

    /// When frame `index` starts, in seconds. `index` may be the frame count, the end of the GIF.
    pub fn frame_start(&self, index: usize) -> f64 {
        self.starts[index] as f64 / 100.0
    }

    /// When frame `index` ends, in seconds.
    #[cfg(test)]
    pub fn frame_end(&self, index: usize) -> f64 {
        self.starts[index + 1] as f64 / 100.0
    }

    /// How long frame `index` shows, in centiseconds (a stored delay of 0 counts as 1).
    pub fn frame_delay_centiseconds(&self, index: usize) -> u64 {
        self.starts[index + 1] - self.starts[index]
    }

    /// `CanCopySelection`: whether frames `first_frame..end_frame` can be copied losslessly.
    pub fn can_copy_selection(&self, first_frame: usize, end_frame: usize) -> bool {
        self.gif.can_copy_selection(first_frame, end_frame)
    }

    /// `FrameAt`: the frame showing at `seconds`.
    pub fn frame_at(&self, seconds: f64) -> usize {
        let duration = self.duration_centiseconds() as i64;
        let centiseconds = floor_centiseconds(seconds).clamp(0, duration - 1) as u64;
        self.frame_at_centiseconds(centiseconds)
    }

    /// The frame showing at `centiseconds`.
    pub fn frame_at_centiseconds(&self, centiseconds: u64) -> usize {
        let index = self.starts.partition_point(|&start| start <= centiseconds);
        index.saturating_sub(1).min(self.frame_count() - 1)
    }

    /// `NearestBoundary`: the frame boundary nearest to `seconds`, a tie going to the later one. With
    /// `include_end` the end of the GIF counts as a boundary (for the selection's end), otherwise the last
    /// boundary is the start of the last frame.
    pub fn nearest_boundary(&self, seconds: f64, include_end: bool) -> usize {
        let duration = self.duration_centiseconds() as f64;
        let centiseconds = if seconds.is_nan() {
            0
        } else {
            (seconds * 100.0).clamp(0.0, duration).round_ties_even() as u64
        };
        let index = match self.starts.binary_search(&centiseconds) {
            Ok(index) => index,
            Err(index) => {
                if index > 0
                    && (index == self.starts.len()
                        || centiseconds - self.starts[index - 1]
                            < self.starts[index] - centiseconds)
                {
                    index - 1
                } else {
                    index
                }
            }
        };
        let last = if include_end {
            self.frame_count()
        } else {
            self.frame_count() - 1
        };
        index.min(last)
    }

    /// The frames of the filmstrip, one at each twelfth of the duration (their times are
    /// [`GifTrimmerDocument::frame_start`]). Ascending, so rendering them in order composes the GIF once.
    pub fn thumbnail_frames(&self) -> Vec<usize> {
        let duration = self.duration_centiseconds();
        (0..THUMBNAIL_COUNT as u64)
            .map(|i| self.frame_at_centiseconds(duration * i / THUMBNAIL_COUNT as u64))
            .collect()
    }

    /// `RenderFrame`: frame `index` as it shows, composed over the frames before it, scaled down so neither
    /// side is over `max_dimension` (`u32::MAX` for the full size). `Ok(None)` when cancelled.
    ///
    /// The last composed frame is kept, so asking for the next frame decodes one frame.
    pub fn render_frame(
        &self,
        index: usize,
        max_dimension: u32,
        is_cancel_requested: &dyn Fn() -> bool,
    ) -> Result<Option<RgbaImage>> {
        ensure!(index < self.frame_count(), "frame {index} does not exist");
        if is_cancel_requested() {
            return Ok(None);
        }
        let canvas = {
            let mut cache = match self.cache.lock() {
                Ok(cache) => cache,
                Err(poisoned) => {
                    let mut cache = poisoned.into_inner();
                    *cache = None;
                    cache
                }
            };
            if !compose_to(
                &self.data,
                &self.gif,
                &mut cache,
                index,
                is_cancel_requested,
            )? {
                return Ok(None);
            }
            cache.as_ref().expect("composed").canvas.clone()
        };

        let (scaled_width, scaled_height) = size_within(canvas.width(), canvas.height(), max_dimension.max(1));
        if (scaled_width, scaled_height) == canvas.dimensions() {
            return Ok(Some(canvas));
        }
        Ok(Some(crop_and_resize(
            &canvas,
            self.bounds(),
            scaled_width,
            scaled_height,
            true,
        )))
    }

    /// `Export`: save frames `first_frame..end_frame`, cropped and scaled, to `output`.
    ///
    /// A lossless export copies the frames' bytes. When the first frame is partial or transparent the copy
    /// is decoded and its first frame compared with the original's, and a mismatch gives
    /// [`GifExportOutcome::NeedsReencode`]. Cropping or scaling always re-encodes. The GIF is written to a
    /// temporary file beside `output` and moved over it at the end, so a failed or cancelled export
    /// leaves `output` as it was.
    ///
    /// `progress` receives the percentage done, 0 to 100. `is_cancel_requested` is polled between frames.
    pub fn export(
        &self,
        output: &Path,
        request: &GifExportRequest,
        progress: &mut dyn FnMut(f64),
        is_cancel_requested: &dyn Fn() -> bool,
    ) -> Result<GifExportOutcome> {
        let GifExportRequest {
            first_frame,
            end_frame,
            mut reencode,
            crop,
            width,
            height,
        } = *request;
        ensure!(
            first_frame < end_frame && end_frame <= self.frame_count(),
            "the frame range {first_frame}..{end_frame} is outside the GIF"
        );
        ensure!(
            !crop.is_empty() && self.bounds().contains(&crop) && width >= 1 && height >= 1,
            "the crop area or output size is outside the GIF"
        );
        ensure!(
            width <= MAX_OUTPUT_DIMENSION
                && height <= MAX_OUTPUT_DIMENSION
                && canvas_fits(width, height),
            "The output size is too large: {width} x {height} pixels."
        );
        // Cropping and resizing change the pixels, so they always need a re-encode.
        let transform = crop != self.bounds() || (width, height) != (crop.width, crop.height);
        if transform {
            reencode = true;
        }
        if output.as_os_str().is_empty() {
            return Err(GifTrimmerError::OutputExtension.into());
        }
        // Resolved once: the overwrite check, the temporary file and the final move all use this path.
        let output = &std::path::absolute(output).with_context(|| output.display().to_string())?;
        if same_path(&self.file_path, output) {
            return Err(GifTrimmerError::SourceOverwrite.into());
        }
        if !has_gif_extension(output) {
            return Err(GifTrimmerError::OutputExtension.into());
        }
        if !reencode && !self.can_copy_selection(first_frame, end_frame) {
            return Ok(GifExportOutcome::NeedsReencode);
        }

        let temporary = TemporaryFile::create(output)?;
        let written = if reencode {
            self.write_reencoded(
                temporary.file(),
                request,
                transform,
                progress,
                is_cancel_requested,
            )?
        } else {
            self.write_lossless(
                temporary.file(),
                first_frame,
                end_frame,
                progress,
                is_cancel_requested,
            )?
        };
        if !written || is_cancel_requested() {
            return Ok(GifExportOutcome::Cancelled);
        }
        if !reencode && self.gif.needs_visual_validation(first_frame) {
            match self.first_frame_matches(temporary.path(), first_frame, is_cancel_requested)? {
                None => return Ok(GifExportOutcome::Cancelled),
                Some(false) => return Ok(GifExportOutcome::NeedsReencode),
                Some(true) => {}
            }
        }
        // The last chance to cancel before the output is replaced.
        if is_cancel_requested() {
            return Ok(GifExportOutcome::Cancelled);
        }
        temporary.persist(output)?;
        Ok(GifExportOutcome::Saved)
    }

    /// `GifLosslessTrimmer.Copy`: the header and global palette, every extension block that is not a
    /// frame's control block, the selected frames' control and image blocks, and the trailer.
    fn write_lossless(
        &self,
        file: &File,
        first_frame: usize,
        end_frame: usize,
        progress: &mut dyn FnMut(f64),
        is_cancel_requested: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let mut writer = BufWriter::new(file);
        writer.write_all(&self.data[..self.gif.header_len])?;
        let count = (end_frame - first_frame) as f64;
        for block in &self.gif.blocks {
            if is_cancel_requested() {
                return Ok(false);
            }
            let selected = block
                .frame
                .is_some_and(|frame| (first_frame..end_frame).contains(&frame));
            if block.kind != BlockKind::Extension && !selected {
                continue;
            }
            writer.write_all(&self.data[block.offset..block.offset + block.len])?;
            if block.kind == BlockKind::Image
                && let Some(frame) = block.frame
            {
                progress((frame - first_frame + 1) as f64 / count * 100.0);
            }
        }
        writer.write_all(&[0x3B])?;
        writer.flush()?;
        Ok(true)
    }

    /// `Reencode`: compose every selected frame, crop and scale it when asked, and write it with the original
    /// delays and loop setting.
    fn write_reencoded(
        &self,
        file: &File,
        request: &GifExportRequest,
        transform: bool,
        progress: &mut dyn FnMut(f64),
        is_cancel_requested: &dyn Fn() -> bool,
    ) -> Result<bool> {
        // A compositor of its own, like legacy's second `SkiaAnimatedImage`, so the preview's stays put.
        let mut compositor = None;
        let count = (request.end_frame - request.first_frame) as f64;
        let size = if transform { (request.width, request.height) } else { (self.width(), self.height()) };
        let mut progress = |done: usize| progress(done as f64 / count * 100.0);
        gif_encoder::write(file, size, self.gif.repeat_count, &mut progress, is_cancel_requested, |output| {
            let at_once = frames_at_once((self.width().max(request.width), self.height().max(request.height)));
            let mut index = request.first_frame;
            while index < request.end_frame {
                // Each frame is drawn over the one before it, so they are composed in order; what follows is not.
                let mut frames = Vec::with_capacity(at_once);
                let first = index;
                while index < request.end_frame && frames.len() < at_once {
                    if !compose_to(
                        &self.data,
                        &self.gif,
                        &mut compositor,
                        index,
                        is_cancel_requested,
                    )? {
                        return Ok(false);
                    }
                    frames.push(compositor.as_ref().expect("composed").canvas.clone());
                    index += 1;
                }
                if transform {
                    frames = map_at_once(frames, |canvas| {
                        crop_and_resize(&canvas, request.crop, request.width, request.height, false)
                    });
                }
                for (i, frame) in frames.iter().enumerate() {
                    if !output.add(frame, self.frame_delay_centiseconds(first + i) as u16) {
                        return Ok(true);
                    }
                }
            }
            Ok(true)
        })
    }

    /// `FirstFrameMatches`: whether the trimmed GIF's first frame shows exactly what frame `original` shows
    /// in the opened GIF. `Ok(None)` when cancelled.
    fn first_frame_matches(
        &self,
        trimmed: &Path,
        original: usize,
        is_cancel_requested: &dyn Fn() -> bool,
    ) -> Result<Option<bool>> {
        let trimmed_data = fs::read(trimmed)?;
        let Ok(trimmed_gif) = GifStructure::parse(&trimmed_data, 1) else {
            return Ok(Some(false));
        };
        let mut original_canvas = None;
        if !compose_to(
            &self.data,
            &self.gif,
            &mut original_canvas,
            original,
            is_cancel_requested,
        )? {
            return Ok(None);
        }
        let mut trimmed_canvas = None;
        if !compose_to(
            &trimmed_data,
            &trimmed_gif,
            &mut trimmed_canvas,
            0,
            is_cancel_requested,
        )? {
            return Ok(None);
        }
        let original_canvas = &original_canvas.expect("composed").canvas;
        let trimmed_canvas = &trimmed_canvas.expect("composed").canvas;
        Ok(Some(original_canvas == trimmed_canvas))
    }
}

/// Where each frame's delay is stored in the bytes of a GIF whose frames all have a control block, and what it is.
pub(crate) fn frame_delays(data: &[u8]) -> Result<Vec<(usize, u16)>> {
    let gif = GifStructure::parse(data, 1)?;
    // The block starts with its introducer, label, size and flags.
    let delay = |frame: &Frame| Some((gif.blocks[frame.control_block?].offset + 4, frame.delay));
    gif.frames.iter().map(delay).collect::<Option<_>>().context("a frame has no control block")
}

/// `CreateApplicationExtensionBlock`: the NETSCAPE2.0 loop extension with `repeat` repetitions, 0 for
/// forever.
#[cfg(test)]
fn netscape_loop_extension(repeat: u16) -> [u8; 19] {
    let mut block = [0_u8; 19];
    block[..3].copy_from_slice(&[0x21, 0xFF, 0x0B]);
    block[3..14].copy_from_slice(b"NETSCAPE2.0");
    block[14] = 3;
    block[15] = 1;
    block[16..18].copy_from_slice(&repeat.to_le_bytes());
    block
}

fn has_gif_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
}

/// Legacy compares `Path.GetFullPath` of both, ignoring case on every system, so on a case-sensitive disk
/// `Anim.gif` beside `anim.gif` is refused too; that is kept on purpose. The same file reached another way
/// (a link, a short name) counts as well.
pub fn same_path(first: &Path, second: &Path) -> bool {
    let full = |path: &Path| full_path(path).to_string_lossy().to_lowercase();
    if full(first) == full(second) {
        return true;
    }
    matches!(
        (fs::canonicalize(first), fs::canonicalize(second)),
        (Ok(first), Ok(second)) if first == second
    )
}

/// `Path.GetFullPath`: the absolute path with `.` and `..` resolved by name, on every system.
/// (`std::path::absolute` keeps `..` on Unix.)
fn full_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut full = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            other => full.push(other),
        }
    }
    full
}

/// The `.sharex-gif-<unique>.gif` file an export writes before moving it over the output. Deleted when
/// dropped unless it was moved.
pub(crate) struct TemporaryFile {
    path: PathBuf,
    file: Option<File>,
}

impl TemporaryFile {
    pub(crate) fn create(output: &Path) -> Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        loop {
            let unique = format!(
                "{:x}{:x}{:x}",
                std::process::id(),
                nanos,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            // Beside the output as the system resolves it, so the move never crosses file systems.
            let path = output.with_file_name(format!(".sharex-gif-{unique}.gif"));
            match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                    });
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).with_context(|| path.display().to_string()),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn file(&self) -> &File {
        self.file.as_ref().expect("open until persisted")
    }

    /// Move the file over `output`, replacing it.
    pub(crate) fn persist(mut self, output: &Path) -> Result<()> {
        self.file = None; // Closed before the move, which Windows needs.
        sharex_files::rename(&self.path, output).with_context(|| output.display().to_string())?;
        self.path = PathBuf::new();
        Ok(())
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        self.file = None;
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// `{file name without extension}-trimmed.gif`, the name the save dialog suggests.
pub fn default_output_file_name(input: &Path) -> String {
    let stem = input
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{stem}-trimmed.gif")
}

// ---------------------------------------------------------------------------------------------------------
// The view model's state (`AnimatedGifTrimmerViewModel`).
// ---------------------------------------------------------------------------------------------------------

/// The trimmer's editing state for one opened GIF: the playhead, the selected frames, the crop box, the
/// output scale and the trim mode. Loading, exporting and playing are the window's.
///
/// Every setter returns whether the playhead moved, so the window knows to render a new preview. Legacy
/// also stops playback on every seek and selection change; the window does that.
#[derive(Debug, Clone)]
pub struct GifTrimmerState {
    frame_count: usize,
    bounds: CropRect,
    position: usize,
    start: usize,
    end: usize,
    crop: CropRect,
    scale: f64,
    reencode: bool,
}

impl GifTrimmerState {
    /// The state of a freshly opened GIF: everything selected, the playhead on the first frame, no crop,
    /// Lossless.
    pub fn new(document: &GifTrimmerDocument) -> Self {
        Self {
            frame_count: document.frame_count(),
            bounds: document.bounds(),
            position: 0,
            start: 0,
            end: document.frame_count(),
            crop: document.bounds(),
            scale: 1.0,
            reencode: false,
        }
    }

    /// The frame under the playhead.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The first selected frame.
    pub fn start(&self) -> usize {
        self.start
    }

    /// The frame after the last selected one.
    pub fn end(&self) -> usize {
        self.end
    }

    /// The area of the GIF to keep, the whole GIF when nothing is cropped.
    pub fn crop(&self) -> CropRect {
        self.crop
    }

    /// Whether the trim mode is Re-encode.
    pub fn reencode(&self) -> bool {
        self.reencode
    }

    /// `Seek`: move the playhead to the frame showing at `seconds`.
    pub fn seek(&mut self, document: &GifTrimmerDocument, seconds: f64) -> bool {
        self.set_position(document.frame_at(seconds))
    }

    /// `Home`: the playhead to the first selected frame.
    pub fn seek_to_start(&mut self) -> bool {
        self.set_position(self.start)
    }

    /// `End`: the playhead to the frame showing at the selection's end, the last frame when the selection
    /// runs to the end of the GIF.
    pub fn seek_to_end(&mut self) -> bool {
        self.set_position(self.end.min(self.frame_count - 1))
    }

    /// `StepPosition`: move the playhead by `frames`, staying inside the GIF.
    pub fn step(&mut self, frames: isize) -> bool {
        let last = self.frame_count as isize - 1;
        let target = (self.position as isize)
            .saturating_add(frames)
            .clamp(0, last);
        self.set_position(target as usize)
    }

    /// `SetStart`: start the selection at the frame boundary nearest `seconds`, at least one frame before its
    /// end. The playhead moves to the new start.
    pub fn set_start(&mut self, document: &GifTrimmerDocument, seconds: f64) -> bool {
        let index = document.nearest_boundary(seconds, false).min(self.end - 1);
        self.set_start_index(index)
    }

    /// `SetEnd`: end the selection at the frame boundary nearest `seconds`, at least one frame after its
    /// start. The playhead moves to the last selected frame.
    pub fn set_end(&mut self, document: &GifTrimmerDocument, seconds: f64) -> bool {
        let index = document.nearest_boundary(seconds, true).max(self.start + 1);
        self.set_end_index(index)
    }

    /// `SetStartTime`: the start field's text; ignored when it is not a time, and the window shows the
    /// current start again.
    pub fn set_start_time(&mut self, document: &GifTrimmerDocument, text: &str) -> bool {
        parse_time(text).is_some_and(|seconds| self.set_start(document, seconds))
    }

    /// `SetEndTime`: the end field's text; ignored when it is not a time.
    pub fn set_end_time(&mut self, document: &GifTrimmerDocument, text: &str) -> bool {
        parse_time(text).is_some_and(|seconds| self.set_end(document, seconds))
    }

    /// `SetStartHere` (`I`): start the selection at the playhead.
    pub fn set_start_here(&mut self) -> bool {
        self.set_start_index(self.position.min(self.end - 1))
    }

    /// `SetEndHere` (`O`): end the selection after the playhead's frame.
    pub fn set_end_here(&mut self) -> bool {
        self.set_end_index((self.position + 1).max(self.start + 1))
    }

    /// `Reset`: select the whole GIF and move the playhead to the first frame.
    pub fn reset_selection(&mut self) -> bool {
        let before = self.position;
        self.start = 0;
        self.end = self.frame_count;
        self.position = 0;
        before != 0
    }

    fn set_position(&mut self, index: usize) -> bool {
        let changed = index != self.position;
        self.position = index;
        changed
    }

    fn set_start_index(&mut self, index: usize) -> bool {
        if index == self.start {
            return false;
        }
        self.start = index;
        self.set_position(index)
    }

    fn set_end_index(&mut self, index: usize) -> bool {
        if index == self.end {
            return false;
        }
        self.end = index;
        self.set_position((index - 1).min(self.frame_count - 1))
    }

    /// `CanPlay`: the selection has more than one frame.
    pub fn can_play(&self) -> bool {
        self.end - self.start > 1
    }

    /// `TogglePlay`'s start: from the selection's start when the playhead is outside it or on its last
    /// frame. Returns whether the playhead moved.
    pub fn start_playback(&mut self) -> bool {
        if self.position < self.start || self.position + 1 >= self.end {
            self.set_position(self.start)
        } else {
            false
        }
    }

    /// `OnPlayTimerTick`: the next frame, or `false` when the playhead is on the selection's last frame and
    /// playback stops.
    pub fn advance_playback(&mut self) -> bool {
        if self.position + 1 >= self.end {
            return false;
        }
        self.set_position(self.position + 1)
    }

    /// `ScheduleNextFrame`: how long the playhead's frame shows before the next tick, in centiseconds.
    pub fn playback_delay_centiseconds(&self, document: &GifTrimmerDocument) -> u64 {
        document.frame_delay_centiseconds(self.position)
    }

    /// `CanTrim`: something would change: frames are cut, or the GIF is cropped or scaled.
    pub fn can_trim(&self) -> bool {
        self.start > 0 || self.end < self.frame_count || self.is_transformed()
    }

    /// `NotifySelectionChanged`'s status: Lossless is chosen but the selection cannot be copied, so the
    /// window shows [`GifTrimmerError::UseReencode`].
    pub fn needs_reencode(&self, document: &GifTrimmerDocument) -> bool {
        !self.reencode && !document.can_copy_selection(self.start, self.end)
    }

    /// `OutputSize`: the crop box scaled, each side rounded and kept within 1 to 65535.
    pub fn output_size(&self) -> (u32, u32) {
        let side = |length: u32| {
            (f64::from(length) * self.scale).round_ties_even()
                .clamp(1.0, f64::from(MAX_OUTPUT_DIMENSION)) as u32
        };
        (side(self.crop.width), side(self.crop.height))
    }

    /// `IsTransformed`: cropped or scaled, so only a re-encode can save it.
    pub fn is_transformed(&self) -> bool {
        self.crop != self.bounds || self.output_size() != (self.crop.width, self.crop.height)
    }

    /// `CanUseLossless`: Lossless is available while nothing is cropped or scaled.
    pub fn can_use_lossless(&self) -> bool {
        !self.is_transformed()
    }

    /// The Lossless option. Ignored while the GIF is cropped or scaled.
    pub fn set_lossless(&mut self) {
        if self.can_use_lossless() {
            self.reencode = false;
        }
    }

    /// The Re-encode option.
    pub fn set_reencode(&mut self) {
        self.reencode = true;
    }

    /// `SetCrop`: the crop box from its edges in GIF pixels (right and bottom exclusive, as `SKRectI`),
    /// clipped to the GIF, so a box dragged past an edge keeps only the part inside. A box with no area
    /// inside the GIF, or the same box, is ignored. Cropping switches to Re-encode.
    pub fn set_crop(&mut self, left: i64, top: i64, right: i64, bottom: i64) {
        let left = left.max(0);
        let top = top.max(0);
        let right = right.min(i64::from(self.bounds.width));
        let bottom = bottom.min(i64::from(self.bounds.height));
        if right <= left || bottom <= top {
            return;
        }
        let crop = CropRect::new(
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        );
        if crop == self.crop {
            return;
        }
        self.crop = crop;
        self.after_transform();
    }

    /// `OutputWidth`'s setter: scale the crop box to `width`, keeping its aspect ratio. 0 is ignored.
    pub fn set_output_width(&mut self, width: u32) {
        if width > 0 && self.crop.width > 0 {
            self.set_scale(f64::from(width) / f64::from(self.crop.width));
        }
    }

    /// `OutputHeight`'s setter: scale the crop box to `height`, keeping its aspect ratio. 0 is ignored.
    pub fn set_output_height(&mut self, height: u32) {
        if height > 0 && self.crop.height > 0 {
            self.set_scale(f64::from(height) / f64::from(self.crop.height));
        }
    }

    fn set_scale(&mut self, scale: f64) {
        if (scale - self.scale).abs() < 1e-9 {
            return;
        }
        self.scale = scale;
        self.after_transform();
    }

    /// `NotifyTransformChanged`: Lossless copies the original frames, so it cannot crop or resize.
    fn after_transform(&mut self) {
        if self.is_transformed() {
            self.reencode = true;
        }
    }

    /// `ResetCrop`: the whole GIF at its own size. The trim mode stays as it is. Legacy also calls this after
    /// every successful export.
    pub fn reset_crop(&mut self) {
        self.scale = 1.0;
        self.crop = self.bounds;
    }

    /// `ExportAsync`'s request, or [`GifTrimmerError::UseReencode`] when Lossless is chosen for a selection
    /// that cannot be copied. `None` when there is nothing to trim.
    pub fn export_request(
        &self,
        document: &GifTrimmerDocument,
    ) -> Option<Result<GifExportRequest, GifTrimmerError>> {
        if !self.can_trim() {
            return None;
        }
        if self.needs_reencode(document) {
            return Some(Err(GifTrimmerError::UseReencode));
        }
        let (width, height) = self.output_size();
        Some(Ok(GifExportRequest {
            first_frame: self.start,
            end_frame: self.end,
            reencode: self.reencode,
            crop: self.crop,
            width,
            height,
        }))
    }
}

// ---------------------------------------------------------------------------------------------------------
// Time text (`VideoTrimmerViewModel.FormatTime` and `TryParseTime`).
// ---------------------------------------------------------------------------------------------------------

/// `FormatTime`: `HH:MM:SS.mmm`, hours not limited to two digits, negative times as zero. Rounded to the
/// millisecond, so a frame boundary always prints exactly.
pub fn format_time(seconds: f64) -> String {
    let milliseconds = if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1000.0).round() as u64
    } else {
        0
    };
    let hours = milliseconds / 3_600_000;
    let minutes = milliseconds / 60_000 % 60;
    let whole_seconds = milliseconds / 1000 % 60;
    let fraction = milliseconds % 1000;
    format!("{hours:02}:{minutes:02}:{whole_seconds:02}.{fraction:03}")
}

/// `TryParseTime`: `H:M:S` with whole hours and minutes and decimal seconds, digits only (no signs,
/// exponents or spaces inside), minutes under 60 and seconds under 60. Spaces around the whole text are
/// allowed.
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    let [hours, minutes, seconds] = parts.as_slice() else {
        return None;
    };
    let whole = |part: &str| -> Option<u64> {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse::<i32>().ok().map(|value| value as u64)
    };
    let hours = whole(hours)?;
    let minutes = whole(minutes)?;
    let digits = seconds.bytes().filter(u8::is_ascii_digit).count();
    let points = seconds.bytes().filter(|&byte| byte == b'.').count();
    if digits == 0 || points > 1 || digits + points != seconds.len() {
        return None;
    }
    // Rust's float parser takes "5." and ".5" as .NET's `AllowDecimalPoint` does.
    let seconds: f64 = seconds.parse().ok()?;
    if minutes > 59 || !(0.0..60.0).contains(&seconds) {
        return None;
    }
    let total = hours as f64 * 3600.0 + minutes as f64 * 60.0 + seconds;
    total.is_finite().then_some(total)
}

#[cfg(test)]
mod tests;
