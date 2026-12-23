//! Image resizer (`legacy/ShareX.Tools/Tools/ImageResizer`): resize images to a given width and height by
//! filling, fitting or stretching, and write them out as PNG or JPEG with legacy's file name pattern.
//!
//! Port of `ImageResizerService` and the file handling of `ImageResizerViewModel`, without the window: the
//! size maths, the resampling, the preview sizing, the output naming and the batch save. The resampling is
//! legacy's own: the same Mitchell–Netravali cubic kernel as `SkiaImageHelpers.HighQualitySampling`, on
//! premultiplied colour, sampling a Fill's fractional crop rectangle directly, with the equal-size copy
//! shortcut of `SkiaImageHelpers.DrawImage`. Pixels are therefore like-for-like in shape rather than
//! byte-for-byte with Skia's shader: taps outside the source clamp to its edge pixels, and the last bit of
//! each rounded byte follows this port's own arithmetic.
//!
//! Sizes round halves to the nearest even number, like C#'s `Math.Round`, and never below 1 pixel, like the
//! `Math.Max(1, ...)` guards of the legacy service.

use crate::image_converter::jpeg;
use anyhow::{Context, Result, bail};
use image::codecs::png::PngEncoder;
use image::{Rgba, RgbaImage};
use std::fs;
use std::io::{Cursor, Write};
use std::ops::DerefMut;
use std::path::{Path, PathBuf};

/// The largest dimension a preview may have (`ImageResizerService.MaxPreviewDimension`).
pub const MAX_PREVIEW_DIMENSION: u32 = 1600;

/// The largest width or height the window accepts (legacy's number boxes stop at 10000). A bigger size is refused here
/// instead of trying to allocate an image of many gigabytes.
pub const MAX_DIMENSION: u32 = 10_000;

/// The width `ImageResizerViewModel` starts with.
pub const DEFAULT_WIDTH: u32 = 1920;

/// The height `ImageResizerViewModel` starts with.
pub const DEFAULT_HEIGHT: u32 = 1080;

/// The JPEG quality `ImageResizerViewModel` starts with.
pub const DEFAULT_JPEG_QUALITY: u8 = 90;

/// The output file name `ImageResizerViewModel` starts with.
pub const DEFAULT_OUTPUT_FILE_NAME: &str = "$filename_resized";

/// The token in the output file name that [`output_file_name`] replaces with the source image's name.
pub const FILE_NAME_TOKEN: &str = "$filename";

/// How a resize maps the source image onto the requested size (`ImageResizeMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageResizeMode {
    /// Crop the source to the destination's aspect ratio and scale that over the whole size
    /// (`GetFillSourceRectangle`): nothing shows through, some of the source may not make it.
    Fill,
    /// Scale the source to the largest size that fits, keeping its aspect ratio, centred on a transparent
    /// canvas (`GetFitDestinationRectangle`): all of the source shows, the margins do not exist.
    Fit,
    /// Scale the source straight onto the size, ignoring its aspect ratio.
    Stretch,
}

impl ImageResizeMode {
    /// The mode at a combo box index, clamped into range like `ImageResizerViewModel.GetResizeMode`
    /// (`Math.Clamp(index, 0, 2)`), so a missing or out-of-range selection still resolves to a mode.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 2) {
            0 => Self::Fill,
            1 => Self::Fit,
            _ => Self::Stretch,
        }
    }

    /// The combo box index of this mode, the inverse of [`ImageResizeMode::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Fill => 0,
            Self::Fit => 1,
            Self::Stretch => 2,
        }
    }
}

/// The view model's default mode (`SelectedResizeModeIndex = (int)ImageResizeMode.Fit`).
impl Default for ImageResizeMode {
    fn default() -> Self {
        Self::Fit
    }
}

/// The encoded output format (`ImageResizeOutputFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageResizeOutputFormat {
    /// PNG, which keeps the alpha channel as it is.
    Png,
    /// JPEG, which flattens onto the background colour first (`SkiaImageHelpers.FillBackground`).
    Jpeg,
}

impl ImageResizeOutputFormat {
    /// The format at a combo box index, clamped into range like `ImageResizerViewModel.GetOutputFormat`
    /// (`Math.Clamp(index, 0, 1)`).
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 1) {
            0 => Self::Png,
            _ => Self::Jpeg,
        }
    }

    /// The combo box index of this format, the inverse of [`ImageResizeOutputFormat::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Png => 0,
            Self::Jpeg => 1,
        }
    }

    /// The extension legacy writes for this format: `jpg` or `png` (`ResizeImages`).
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }
}

/// The view model's default format (`SelectedOutputFormatIndex = 0`).
impl Default for ImageResizeOutputFormat {
    fn default() -> Self {
        Self::Png
    }
}

/// `ImageResizerService.GetFillSourceRectangle`: the part of the source a Fill resize samples from, as
/// (x, y, width, height) in source pixels. The crop is centred and has the destination's aspect ratio, and its
/// edges can land between pixels, like legacy's. Callers pass sizes of at least 1, as [`resize`] checks.
pub fn fill_source_rect(
    source_width: u32,
    source_height: u32,
    destination_width: u32,
    destination_height: u32,
) -> (f32, f32, f32, f32) {
    let source_aspect = f64::from(source_width) / f64::from(source_height);
    let destination_aspect = f64::from(destination_width) / f64::from(destination_height);

    if source_aspect > destination_aspect {
        // The source is wider than the destination: crop the width, keep the full height.
        let width = (f64::from(source_height) * destination_aspect) as f32;
        let x = (source_width as f32 - width) / 2.0;
        (x, 0.0, width, source_height as f32)
    } else {
        // The source is as tall or taller: crop the height, keep the full width.
        let height = (f64::from(source_width) / destination_aspect) as f32;
        let y = (source_height as f32 - height) / 2.0;
        (0.0, y, source_width as f32, height)
    }
}

/// `ImageResizerService.GetFitDestinationRectangle`: where the scaled source lands on a
/// `destination_width` x `destination_height` canvas, as (x, y, width, height). It keeps the source's aspect
/// ratio, is centred, rounds halves to the even side like C#'s `Math.Round`, and each side stays at least
/// 1 pixel like the `Math.Max(1, ...)` guard.
pub fn fit_destination_rect(
    source_width: u32,
    source_height: u32,
    destination_width: u32,
    destination_height: u32,
) -> (u32, u32, u32, u32) {
    let scale = (f64::from(destination_width) / f64::from(source_width))
        .min(f64::from(destination_height) / f64::from(source_height));
    let width = round_to_even(f64::from(source_width) * scale).max(1) as u32;
    let height = round_to_even(f64::from(source_height) * scale).max(1) as u32;
    // The scaled size never exceeds the destination, so this never borrows; the saturating subtraction only
    // matters for nonsense sizes, where it lands where the wrapped arithmetic of the C# original does.
    (
        destination_width.saturating_sub(width) / 2,
        destination_height.saturating_sub(height) / 2,
        width,
        height,
    )
}

/// `ImageResizerService.GetPreviewSize`: a requested size capped so its largest dimension is at most
/// [`MAX_PREVIEW_DIMENSION`], keeping the aspect ratio, with each side at least 1 pixel.
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    size_within(width, height, MAX_PREVIEW_DIMENSION)
}

/// `width` x `height` scaled down so its larger dimension is at most `maximum`, keeping the aspect ratio, each side
/// rounded with halves to even and at least 1 pixel. A size that fits is returned as it is.
pub(crate) fn size_within(width: u32, height: u32, maximum: u32) -> (u32, u32) {
    let largest_dimension = width.max(height);
    if largest_dimension <= maximum {
        return (width, height);
    }
    let scale = f64::from(maximum) / f64::from(largest_dimension);
    let side = |length: u32| round_to_even(f64::from(length) * scale).max(1) as u32;
    (side(width), side(height))
}

/// `ImageResizerService.Resize`: scale `source` to `width` x `height` by `mode`.
///
/// The result is exactly `width` x `height`: a Fit centres the scaled image on a transparent canvas, a Fill
/// covers it entirely with a centred crop of the source, a Stretch distorts the source onto it. `width` and
/// `height` must be at least 1, like the argument checks of the legacy service. Everything else is resampled
/// with legacy's Mitchell–Netravali kernel, except a source and destination of the same whole-pixel size and
/// position, which is copied, like the equal-size fast path of `SkiaImageHelpers.DrawImage`.
pub fn resize(
    source: &RgbaImage,
    width: u32,
    height: u32,
    mode: ImageResizeMode,
) -> Result<RgbaImage> {
    check_size(width, height)?;
    resize_any_size(source, width, height, mode)
}

/// Refuses a size with an empty side, or one larger than the window accepts ([`MAX_DIMENSION`]).
pub(crate) fn check_size(width: u32, height: u32) -> Result<()> {
    check_not_empty(width, height)?;
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        bail!("width and height must be at most {MAX_DIMENSION}");
    }
    Ok(())
}

fn check_not_empty(width: u32, height: u32) -> Result<()> {
    if width == 0 {
        bail!("width must be at least 1");
    }
    if height == 0 {
        bail!("height must be at least 1");
    }
    Ok(())
}

/// [`resize`] without the window's [`MAX_DIMENSION`], which the legacy service doesn't have: for the Animated GIF
/// maker, whose canvas is its first image's size.
pub(crate) fn resize_any_size(
    source: &RgbaImage,
    width: u32,
    height: u32,
    mode: ImageResizeMode,
) -> Result<RgbaImage> {
    check_not_empty(width, height)?;

    let (source_width, source_height) = source.dimensions();
    if source_width == 0 || source_height == 0 {
        // Drawing from an empty source leaves the blank canvas, as the no-op draw of the legacy service does.
        return Ok(RgbaImage::new(width, height));
    }

    // The legacy service starts from the whole source and the whole destination and moves one of the two
    // rectangles per mode: the source as (left, top, right, bottom), the destination as (x, y, width, height).
    let mut source_rect = (0.0, 0.0, source_width as f32, source_height as f32);
    let mut destination = (0, 0, width, height);
    match mode {
        ImageResizeMode::Stretch => {}
        ImageResizeMode::Fill => {
            let (x, y, crop_width, crop_height) =
                fill_source_rect(source_width, source_height, width, height);
            source_rect = (x, y, x + crop_width, y + crop_height);
        }
        ImageResizeMode::Fit => {
            destination = fit_destination_rect(source_width, source_height, width, height);
        }
    }

    let mut canvas = RgbaImage::new(width, height); // Transparent, like SkiaImageHelpers.CreateBitmap.
    draw_image(source, source_rect, destination, &mut canvas);
    Ok(canvas)
}

/// `SkiaImageHelpers.FillBackground`: the image composited over a solid colour, what legacy flattens JPEG
/// output onto. Straight source-over in exact integer arithmetic: an opaque colour gives an opaque result,
/// and an opaque source is kept as it is; a partially transparent source can be a step off Skia's own 8-bit
/// fixed-point blend.
pub fn fill_background(source: &RgbaImage, color: Rgba<u8>) -> RgbaImage {
    let mut output = RgbaImage::new(source.width(), source.height());
    for (destination, source) in output.pixels_mut().zip(source.pixels()) {
        *destination = blend(color, *source);
    }
    output
}

/// `over` drawn source-over onto `under`, both straight alpha, in exact integer arithmetic. A transparent `over` leaves
/// `under` as it is.
pub(crate) fn blend(under: Rgba<u8>, over: Rgba<u8>) -> Rgba<u8> {
    match over.0[3] {
        0 => return under,
        255 => return over,
        _ => {}
    }
    let (over_alpha, under_alpha) = (u32::from(over.0[3]), u32::from(under.0[3]));
    // The result alpha, scaled by 255 so the channels can share its denominator.
    let alpha = over_alpha * 255 + under_alpha * (255 - over_alpha);
    let channel = |i: usize| {
        let sum = u32::from(over.0[i]) * over_alpha * 255 + u32::from(under.0[i]) * under_alpha * (255 - over_alpha);
        ((sum + alpha / 2) / alpha) as u8
    };
    Rgba([channel(0), channel(1), channel(2), ((alpha + 127) / 255) as u8])
}

/// `ImageResizerService.Save` with `FileHelpers.CreateDirectoryFromFilePath`: create the output folder if it
/// is missing, then write the image. PNG keeps the alpha; JPEG flattens onto `background_color` first.
/// `jpeg_quality` is clamped to at most 100 like the `Math.Clamp` of the legacy save path (and the encoder
/// below lifts 0 to its own minimum of 1). Where legacy shows a message box for a folder it cannot create,
/// the error is returned instead.
pub fn save(
    image: &RgbaImage,
    file_path: &Path,
    format: ImageResizeOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<()> {
    let bytes = encode_to_vec(image, format, jpeg_quality, background_color)?;
    create_parent_folder(file_path)?;
    fs::write(file_path, bytes).with_context(|| format!("failed to write {}", file_path.display()))
}

/// `ImageResizerService.CreatePreview`: the encoded preview of one image, its size capped by
/// [`preview_size`]. A file that cannot be loaded gives no bytes, like the empty array of the legacy service;
/// a resize or encode failure is returned.
pub fn create_preview(
    file_path: &Path,
    width: u32,
    height: u32,
    mode: ImageResizeMode,
    format: ImageResizeOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<Vec<u8>> {
    let Some(source) = load_image(file_path) else {
        return Ok(Vec::new());
    };

    let (preview_width, preview_height) = preview_size(width, height);
    let output = resize(&source, preview_width, preview_height, mode)?;
    encode_to_vec(&output, format, jpeg_quality, background_color)
}

/// `ResizeImages`' name building: replace every [`FILE_NAME_TOKEN`] in the template with the source image's
/// name without its extension, case-sensitively, like `string.Replace(..., StringComparison.Ordinal)`.
pub fn output_file_name(file_name_template: &str, source_name: &str) -> String {
    file_name_template.replace(FILE_NAME_TOKEN, source_name)
}

/// `Path.GetFileNameWithoutExtension` for the token: the final component of `file_path`, cut at its last
/// dot. A name that is only an extension (".gitignore") has an empty stem, and a trailing dot is dropped
/// ("photo." is "photo"), exactly like the C# helper; a name with no dot is itself.
pub fn source_stem(file_path: &Path) -> String {
    let name = file_path
        .file_name() // `Path.GetFileName`: the part after the last separator.
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.rfind('.') {
        Some(dot) => name[..dot].to_string(),
        None => name,
    }
}

/// The output path for one image (`ResizeImages`): the folder joined with the filled-in template, with the
/// format's extension; see [`output_path`].
pub fn build_output_path(
    output_folder: &Path,
    file_name_template: &str,
    source_name: &str,
    format: ImageResizeOutputFormat,
) -> PathBuf {
    output_path(output_folder, file_name_template, source_name, format.extension())
}

/// The folder joined with the filled-in template and `extension`, which replaces the template's own, as the resizer,
/// converter, thumbnailer and watermark tool build their output paths.
///
/// Legacy cuts the finished name at its last dot (`Path.ChangeExtension`), so `my.photo.png` and `my.other.png` both
/// become `my.png` and overwrite each other, or an image called that beside them. Here a source name keeps its dots.
pub(crate) fn output_path(output_folder: &Path, file_name_template: &str, source_name: &str, extension: &str) -> PathBuf {
    let template = match file_name_template.rfind(|c: char| c == '.' || std::path::is_separator(c)) {
        Some(at) if file_name_template[at..].starts_with('.') && !file_name_template[at..].contains(FILE_NAME_TOKEN) => &file_name_template[..at],
        _ => file_name_template,
    };
    output_folder.join(format!("{}.{extension}", output_file_name(template, source_name)))
}

/// The output folder rule of `AddFiles`: when the folder is still empty it becomes the folder of the first
/// added image, so output lands beside its sources.
pub fn default_output_folder(first_image: &Path) -> &Path {
    first_image.parent().unwrap_or(Path::new(""))
}

/// The pure part of `ImageResizerViewModel.CanResize`: at least one image, a size of at least 1 each way, an
/// existing output folder and a file name that is not blank. The busy flag stays with the window.
pub fn can_resize(
    has_images: bool,
    width: u32,
    height: u32,
    output_folder: &Path,
    output_file_name: &str,
) -> bool {
    has_images
        && width > 0
        && height > 0
        && output_folder.is_dir()
        && !output_file_name.trim().is_empty()
}

/// The images of a batch one after another, decoded as they are reached. A file that is missing or cannot be decoded
/// is left out, like the `File.Exists` and `LoadImage` checks of every tool's legacy loop.
pub(crate) fn loadable_images<I, P>(image_files: I) -> impl Iterator<Item = (PathBuf, RgbaImage)>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    image_files.into_iter().filter_map(|file_path| {
        let file_path = file_path.as_ref();
        let source = file_path.is_file().then(|| load_image(file_path)).flatten()?;
        Some((file_path.to_path_buf(), source))
    })
}

/// `ImageResizerViewModel.ResizeImages`: resize every loadable image in `image_files` and save it to
/// `output_folder` under the filled-in `output_file_name`, returning the files written, in order. A file
/// that is missing or cannot be decoded is skipped, like the `File.Exists` and `LoadImage` checks of the
/// legacy loop; the first resize or save failure stops the batch, as the exception that left the legacy loop
/// did.
#[allow(clippy::too_many_arguments)] // The nine inputs are the legacy ResizeImages signature, unchanged.
pub fn resize_images<I, P>(
    image_files: I,
    width: u32,
    height: u32,
    mode: ImageResizeMode,
    format: ImageResizeOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
    output_folder: &Path,
    output_file_name: &str,
) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut output_files = Vec::new();
    for (file_path, source) in loadable_images(image_files) {
        let output = resize(&source, width, height, mode)?;
        let output_path = build_output_path(
            output_folder,
            output_file_name,
            &source_stem(&file_path),
            format,
        );
        save(
            &output,
            &output_path,
            format,
            jpeg_quality,
            background_color,
        )?;
        output_files.push(output_path);
    }

    Ok(output_files)
}

/// C#'s `Math.Round(double)`: round to the nearest integer, halves to the nearest even integer.
pub(crate) fn round_to_even(value: f64) -> i64 {
    value.round_ties_even() as i64
}

/// The BC-spline cubic kernel of Mitchell and Netravali at B = 1/3, C = 1/3: the exact sampling of
/// `SKCubicResampler.Mitchell`, which `SkiaImageHelpers.HighQualitySampling` holds for every legacy image
/// resize. It sums to 1 over whole-pixel shifts, yet still takes 1/18 from each neighbour at an exact pixel
/// centre, which is why the legacy helper copies instead whenever nothing moves (`SkiaImageHelpers.DrawImage`).
pub(crate) fn mitchell_kernel(x: f32) -> f32 {
    let b = 1.0 / 3.0;
    let c = 1.0 / 3.0;
    let a = x.abs();
    let k = if a < 1.0 {
        (12.0 - 9.0 * b - 6.0 * c) * a.powi(3)
            + (-18.0 + 12.0 * b + 6.0 * c) * a.powi(2)
            + (6.0 - 2.0 * b)
    } else if a < 2.0 {
        (-b - 6.0 * c) * a.powi(3)
            + (6.0 * b + 30.0 * c) * a.powi(2)
            + (-12.0 * b - 48.0 * c) * a
            + (8.0 * b + 24.0 * c)
    } else {
        0.0
    };
    k / 6.0
}

/// The BC-spline cubic kernel of Catmull and Rom at B = 0, C = 1/2: the exact sampling of
/// `SKCubicResampler.CatmullRom`, which legacy holds for the converter's previews and for icons. It passes through
/// the source pixels and goes to zero two pixels out, so an image drawn at its own size stays as it is.
pub(crate) fn catmull_rom_kernel(x: f32) -> f32 {
    let a = x.abs();
    if a < 1.0 {
        1.5 * a.powi(3) - 2.5 * a.powi(2) + 1.0
    } else if a < 2.0 {
        -0.5 * a.powi(3) + 2.5 * a.powi(2) - 4.0 * a + 2.0
    } else {
        0.0
    }
}

/// The four source pixels a sample blends along one axis, and their weights.
pub(crate) type Taps = ([u32; 4], [f32; 4]);

/// The four source pixels a sample of `position` with `kernel` blends, and their weights: the pixels at
/// `floor(position) - 1` to `floor(position) + 2`, clamped into `size`, weights normalised to 1. `position`
/// is in source pixels, pixel centres at whole numbers, as Skia's rectangle sampling works. Clamped taps are
/// normalised, where Skia keeps their raw weights.
pub(crate) fn sample_taps(kernel: fn(f32) -> f32, position: f32, size: u32) -> Taps {
    let base = position.floor();
    let fraction = position - base;
    let mut taps = [0_u32; 4];
    let mut weights = [0.0_f32; 4];
    let mut total = 0.0;
    for (k, (tap, weight)) in taps.iter_mut().zip(weights.iter_mut()).enumerate() {
        *weight = kernel(k as f32 - 1.0 - fraction);
        *tap = (base as i64 - 1 + k as i64).clamp(0, i64::from(size) - 1) as u32;
        total += *weight;
    }
    for weight in &mut weights {
        *weight /= total;
    }
    (taps, weights)
}

/// The source pixels at `columns` and `rows`, blended by their weights: premultiplied colour times 255, so
/// [`unpremultiply`] takes one division per channel.
pub(crate) fn blend_taps(source: &RgbaImage, columns: &Taps, rows: &Taps) -> [f32; 4] {
    let raw = source.as_raw();
    let row_stride = source.width() as usize * 4;
    let mut accumulator = [0.0_f32; 4];
    for (row, row_weight) in rows.0.iter().zip(&rows.1) {
        let row_start = *row as usize * row_stride;
        for (column, column_weight) in columns.0.iter().zip(&columns.1) {
            let weight = row_weight * column_weight;
            let pixel = &raw[row_start + *column as usize * 4..][..4];
            let alpha = f32::from(pixel[3]);
            accumulator[3] += alpha * weight;
            for channel in 0..3 {
                accumulator[channel] += f32::from(pixel[channel]) * alpha * weight;
            }
        }
    }
    accumulator
}

/// `SkiaImageHelpers.DrawImage`: `source_rect` copied to `destination` when nothing is scaled or moved between
/// pixels, else resampled with the Mitchell kernel.
pub(crate) fn draw_image(
    source: &RgbaImage,
    source_rect: (f32, f32, f32, f32),
    destination: (u32, u32, u32, u32),
    canvas: &mut RgbaImage,
) {
    if is_pixel_copy(source_rect, destination) {
        copy_rect(source, source_rect, destination, canvas);
    } else {
        resample(mitchell_kernel, source, source_rect, destination, canvas);
    }
}

/// Draw `source_rect` (in source pixels; a Fill's edges can fall between pixels) onto `destination` of the canvas,
/// sampled with `kernel` (Mitchell's for every resize): the
/// `canvas.DrawImage(source, sourceRectangle, destinationRectangle)` of the legacy service, whose helper passes
/// `HighQualitySampling`. Filtering runs on premultiplied colour, like Skia's premultiplied bitmaps, so transparent
/// edges blend without halos.
pub(crate) fn resample(
    kernel: fn(f32) -> f32,
    source: &RgbaImage,
    source_rect: (f32, f32, f32, f32),
    destination: (u32, u32, u32, u32),
    canvas: &mut RgbaImage,
) {
    let (source_width, source_height) = source.dimensions();
    let (left, top, right, bottom) = source_rect;
    let (x, y, width, height) = destination;

    // A destination pixel centre j + 0.5 maps to source position left + (j + 0.5) * scale, in pixel
    // units, like Skia's rectangle mapping. The column taps are the same for every row.
    let column_taps: Vec<_> = (0..width)
        .map(|j| {
            let position = left + (j as f32 + 0.5) * ((right - left) / width as f32) - 0.5;
            sample_taps(kernel, position, source_width)
        })
        .collect();

    for i in 0..height {
        let position = top + (i as f32 + 0.5) * ((bottom - top) / height as f32) - 0.5;
        let row_taps = sample_taps(kernel, position, source_height);
        for j in 0..width {
            let accumulator = blend_taps(source, &column_taps[j as usize], &row_taps);
            canvas.put_pixel(x + j, y + i, unpremultiply(&accumulator));
        }
    }
}

/// The straight-alpha pixel for a premultiplied `[colour * alpha, ..., alpha]` accumulator. A zero alpha
/// byte carries no colour: legacy stores premultiplied bytes, and unpremultiplying one that is fully
/// transparent gives black.
pub(crate) fn unpremultiply(accumulator: &[f32; 4]) -> Rgba<u8> {
    let alpha = accumulator[3].round().clamp(0.0, 255.0);
    if alpha <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    let mut pixel = [0_u8; 4];
    for channel in 0..3 {
        pixel[channel] = (accumulator[channel] / accumulator[3])
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    pixel[3] = alpha as u8;
    Rgba(pixel)
}

/// `SkiaImageHelpers.DrawImage`'s shortcut: a source and destination of the same whole-pixel size, at
/// whole-pixel positions, is copied rather than resampled, because Mitchell blends neighbouring pixels even
/// at the original size. The legacy check also requires an identity matrix and whole-pixel destination
/// edges, both always true here.
fn is_pixel_copy(
    source_rect: (f32, f32, f32, f32),
    destination: (u32, u32, u32, u32),
) -> bool {
    let (left, top, right, bottom) = source_rect;
    let (_, _, width, height) = destination;
    right - left == width as f32
        && bottom - top == height as f32
        && left.trunc() == left
        && top.trunc() == top
}

/// Copy the whole-pixel `source_rect` of `source` onto `destination` of the canvas, a row at a time.
fn copy_rect(
    source: &RgbaImage,
    source_rect: (f32, f32, f32, f32),
    destination: (u32, u32, u32, u32),
    canvas: &mut RgbaImage,
) {
    let (source_width, _) = source.dimensions();
    let (left, top, _, _) = source_rect; // Integral, as `is_pixel_copy` checked.
    let (x, y, width, height) = destination;
    let source_left = left as u32;
    let source_top = top as u32;
    let canvas_width = canvas.width() as usize;
    let row_bytes = width as usize * 4;
    for row in 0..height as usize {
        let source_start =
            ((source_top as usize + row) * source_width as usize + source_left as usize) * 4;
        let canvas_start = ((y as usize + row) * canvas_width + x as usize) * 4;
        canvas.deref_mut()[canvas_start..canvas_start + row_bytes]
            .copy_from_slice(&source.as_raw()[source_start..source_start + row_bytes]);
    }
}

/// `SkiaImageHelpers.LoadImage`: decode a file, applying its EXIF orientation when
/// `HelpersOptions.RotateImageByExifOrientationData` (on by default) is on. Returns nothing when the file
/// cannot be decoded, like the null of the legacy code.
pub fn load_image(file_path: &Path) -> Option<RgbaImage> {
    sharex_imaging::load_image(file_path).ok()
}

/// [`encode`] into memory, for a preview.
pub(crate) fn encode_to_vec(
    image: &RgbaImage,
    format: ImageResizeOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    encode(image, &mut bytes, format, jpeg_quality, background_color)?;
    Ok(bytes.into_inner())
}

/// The encode half of `ImageResizerService.Save`: PNG as it is, JPEG flattened onto the background colour.
fn encode<W: Write>(
    image: &RgbaImage,
    mut writer: W,
    format: ImageResizeOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<()> {
    match format {
        ImageResizeOutputFormat::Png => image
            .write_with_encoder(PngEncoder::new(&mut writer))
            .with_context(|| "failed to encode the image as PNG"),
        ImageResizeOutputFormat::Jpeg => {
            // Math.Clamp(quality, 0, 100); a u8 is never negative, so a minimum of 100 is the whole clamp.
            let quality = jpeg_quality.min(100);
            // JPEG has no alpha: legacy flattens onto the background, then encodes ignoring alpha.
            let flattened = fill_background(image, background_color);
            let bytes = jpeg::encode(&flattened, [0, 0, 0], jpeg::Sampling::Halved, quality)?;
            writer.write_all(&bytes).with_context(|| "failed to write the JPEG")
        }
    }
}

/// `FileHelpers.CreateDirectoryFromFilePath`: create the folder of `file_path` if it is missing. A file with
/// no folder (a bare name) is left alone, like the empty-directory guard of the legacy helper.
pub(crate) fn create_parent_folder(file_path: &Path) -> Result<()> {
    if let Some(parent) = file_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create the output folder {}", parent.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{solid, temp_folder};
    use image::{ColorType, GenericImageView};

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
    const TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);

    #[test]
    fn round_to_even_matches_cs_math_round() {
        assert_eq!(round_to_even(0.5), 0); // C# Math.Round(0.5) == 0
        assert_eq!(round_to_even(1.5), 2);
        assert_eq!(round_to_even(2.5), 2); // halves go to the even side
        assert_eq!(round_to_even(3.5), 4);
        assert_eq!(round_to_even(4.5), 4);
        assert_eq!(round_to_even(4.2), 4);
        assert_eq!(round_to_even(5.7), 6);
        assert_eq!(round_to_even(-2.5), -2);
        assert_eq!(round_to_even(-1.5), -2);
    }

    #[test]
    fn fill_source_rect_crops_to_the_destination_aspect_ratio() {
        // A wider source crops its width, centred, keeping the full height.
        assert_eq!(fill_source_rect(100, 50, 50, 50), (25.0, 0.0, 50.0, 50.0));
        // A taller source crops its height.
        assert_eq!(fill_source_rect(50, 100, 50, 50), (0.0, 25.0, 50.0, 50.0));
        // Equal aspects take the height-crop branch too, because legacy compares with >.
        assert_eq!(fill_source_rect(100, 100, 50, 25), (0.0, 25.0, 100.0, 50.0));
        // The crop can land between pixels.
        assert_eq!(fill_source_rect(3, 2, 2, 2), (0.5, 0.0, 2.0, 2.0));
        assert_eq!(fill_source_rect(2, 3, 2, 2), (0.0, 0.5, 2.0, 2.0));
        // Nothing to crop: the rectangle is the whole source.
        assert_eq!(fill_source_rect(50, 50, 50, 50), (0.0, 0.0, 50.0, 50.0));
    }

    #[test]
    fn fit_destination_rect_fits_and_centres() {
        // Landscape into a square: the width fills it, the height scales down.
        assert_eq!(fit_destination_rect(1920, 1080, 100, 100), (0, 22, 100, 56));
        // Portrait into a square.
        assert_eq!(fit_destination_rect(1080, 1920, 100, 100), (22, 0, 56, 100));
        // An exact fit is the identity.
        assert_eq!(fit_destination_rect(100, 50, 100, 50), (0, 0, 100, 50));
        // Upscaling keeps the aspect ratio and centres.
        assert_eq!(fit_destination_rect(10, 10, 30, 40), (0, 5, 30, 30));
    }

    #[test]
    fn fit_destination_rect_rounds_halves_to_even() {
        // scale = 1/2: 2.5 and 4.5 round to the even side, like C# Math.Round.
        assert_eq!(fit_destination_rect(5, 2, 3, 1), (0, 0, 2, 1));
        assert_eq!(fit_destination_rect(9, 2, 5, 1), (0, 0, 4, 1));
        // scale = 5/2: 7.5 goes up to the even side, still like C# Math.Round.
        assert_eq!(fit_destination_rect(3, 2, 10, 5), (1, 0, 8, 5));
    }

    #[test]
    fn fit_destination_rect_never_shrinks_below_one_pixel() {
        // scale = 1/2: the width would round to 0, which the Math.Max(1, ...) guard lifts.
        assert_eq!(fit_destination_rect(1, 2, 100, 1), (49, 0, 1, 1));
        assert_eq!(fit_destination_rect(2, 1, 1, 100), (0, 49, 1, 1));
    }

    #[test]
    fn preview_size_caps_the_largest_dimension() {
        assert_eq!(preview_size(800, 600), (800, 600)); // under the cap
        assert_eq!(preview_size(1600, 900), (1600, 900)); // exactly at the cap
        assert_eq!(preview_size(1920, 1080), (1600, 900)); // the view model's default size
        assert_eq!(preview_size(1080, 1920), (900, 1600));
        assert_eq!(preview_size(3200, 2000), (1600, 1000));
    }

    #[test]
    fn preview_size_keeps_a_one_pixel_side() {
        // scale = 1600/4000: the width would round to 0.
        assert_eq!(preview_size(1, 4000), (1, 1600));
        // scale = 1/2: 2.5 rounds to the even side.
        assert_eq!(preview_size(5, 3200), (2, 1600));
    }

    #[test]
    fn modes_and_formats_resolve_from_combo_indices() {
        assert_eq!(ImageResizeMode::from_index(0), ImageResizeMode::Fill);
        assert_eq!(ImageResizeMode::from_index(1), ImageResizeMode::Fit);
        assert_eq!(ImageResizeMode::from_index(2), ImageResizeMode::Stretch);
        // Out-of-range selections clamp, like Math.Clamp in the view model.
        assert_eq!(ImageResizeMode::from_index(-1), ImageResizeMode::Fill);
        assert_eq!(ImageResizeMode::from_index(99), ImageResizeMode::Stretch);
        assert_eq!(ImageResizeMode::default(), ImageResizeMode::Fit);
        for mode in [
            ImageResizeMode::Fill,
            ImageResizeMode::Fit,
            ImageResizeMode::Stretch,
        ] {
            assert_eq!(ImageResizeMode::from_index(mode.index()), mode);
        }

        assert_eq!(
            ImageResizeOutputFormat::from_index(0),
            ImageResizeOutputFormat::Png
        );
        assert_eq!(
            ImageResizeOutputFormat::from_index(1),
            ImageResizeOutputFormat::Jpeg
        );
        assert_eq!(
            ImageResizeOutputFormat::from_index(-1),
            ImageResizeOutputFormat::Png
        );
        assert_eq!(
            ImageResizeOutputFormat::from_index(99),
            ImageResizeOutputFormat::Jpeg
        );
        assert_eq!(
            ImageResizeOutputFormat::default(),
            ImageResizeOutputFormat::Png
        );
        for format in [ImageResizeOutputFormat::Png, ImageResizeOutputFormat::Jpeg] {
            assert_eq!(ImageResizeOutputFormat::from_index(format.index()), format);
        }
        assert_eq!(ImageResizeOutputFormat::Png.extension(), "png");
        assert_eq!(ImageResizeOutputFormat::Jpeg.extension(), "jpg");
    }

    #[test]
    fn resize_rejects_sizes_below_one() {
        let source = solid(2, 2, RED);
        for mode in [
            ImageResizeMode::Fill,
            ImageResizeMode::Fit,
            ImageResizeMode::Stretch,
        ] {
            assert!(resize(&source, 0, 10, mode).is_err());
            assert!(resize(&source, 10, 0, mode).is_err());
        }
    }

    #[test]
    fn resize_stretch_copies_at_the_same_size() {
        let mut source = RgbaImage::new(3, 2);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 1, BLUE);
        // The equal-size fast path copies instead of resampling, like SkiaImageHelpers.DrawImage.
        let output = resize(&source, 3, 2, ImageResizeMode::Stretch).unwrap();
        assert_eq!(output.dimensions(), (3, 2));
        assert_eq!(output.get_pixel(0, 0), &RED);
        assert_eq!(output.get_pixel(1, 1), &BLUE);
    }

    #[test]
    fn resize_stretch_scales_to_the_whole_size() {
        let output = resize(&solid(4, 2, RED), 7, 5, ImageResizeMode::Stretch).unwrap();
        assert_eq!(output.dimensions(), (7, 5));
        assert!(output.pixels().all(|pixel| pixel == &RED));
    }

    #[test]
    fn resize_fit_centres_on_a_transparent_canvas() {
        // 4x2 into 8x8: the fit is 8x4 centred, so rows 0-1 and 6-7 stay blank.
        let output = resize(&solid(4, 2, RED), 8, 8, ImageResizeMode::Fit).unwrap();
        assert_eq!(output.dimensions(), (8, 8));
        for y in 0..8 {
            for x in 0..8 {
                let expected = if (2..6).contains(&y) {
                    &RED
                } else {
                    &TRANSPARENT
                };
                assert_eq!(output.get_pixel(x, y), expected, "at ({x}, {y})");
            }
        }
    }

    #[test]
    fn resize_fit_uses_the_rounded_size() {
        // 5x2 into 3x3: the fit is 3x1, centred on row 1.
        let output = resize(&solid(5, 2, RED), 3, 3, ImageResizeMode::Fit).unwrap();
        assert_eq!(output.dimensions(), (3, 3));
        for y in 0..3 {
            for x in 0..3 {
                let expected = if y == 1 { &RED } else { &TRANSPARENT };
                assert_eq!(output.get_pixel(x, y), expected, "at ({x}, {y})");
            }
        }
    }

    #[test]
    fn resize_fit_copies_when_the_size_matches() {
        let mut source = RgbaImage::new(4, 2);
        source.put_pixel(3, 1, BLUE);
        let output = resize(&source, 4, 2, ImageResizeMode::Fit).unwrap();
        assert_eq!(output.get_pixel(3, 1), &BLUE);
    }

    #[test]
    fn a_size_above_the_window_limit_is_an_error_not_an_allocation() {
        let source = solid(2, 2, RED);
        assert!(resize(&source, MAX_DIMENSION + 1, 10, ImageResizeMode::Stretch).is_err());
        assert!(resize(&source, 10, 60_000, ImageResizeMode::Fit).is_err());
        assert!(resize(&source, 10, 10, ImageResizeMode::Stretch).is_ok());
    }

    #[test]
    fn resize_fill_crops_then_covers_the_whole_size() {
        // 4x2 into 2x6: the crop is 0.67x2 at x = 1.67 (fractional, not rounded), then scaled to cover the whole size.
        let output = resize(&solid(4, 2, RED), 2, 6, ImageResizeMode::Fill).unwrap();
        assert_eq!(output.dimensions(), (2, 6));
        assert!(output.pixels().all(|pixel| pixel == &RED));
    }

    #[test]
    fn resize_fill_samples_the_fractional_centred_crop() {
        // 4x1, half red and half blue, into 2x2: legacy samples the fractional crop (1.5 to 2.5) with
        // Mitchell, so the left column stays red-dominant and the right one blue-dominant; a whole-pixel
        // crop would pick a single hard column instead.
        let mut source = RgbaImage::new(4, 1);
        for x in 0..4 {
            source.put_pixel(x, 0, if x < 2 { RED } else { BLUE });
        }
        let output = resize(&source, 2, 2, ImageResizeMode::Fill).unwrap();
        assert_eq!(output.dimensions(), (2, 2));
        for y in 0..2 {
            let left = output.get_pixel(0, y).0;
            assert!(
                i32::from(left[0]) > i32::from(left[2]) + 100,
                "at (0, {y}): {left:?}"
            );
            assert_eq!(left[3], 255);
            let right = output.get_pixel(1, y).0;
            assert!(
                i32::from(right[2]) > i32::from(right[0]) + 100,
                "at (1, {y}): {right:?}"
            );
            assert_eq!(right[3], 255);
        }
    }

    #[test]
    fn resize_fill_copies_when_the_size_matches() {
        let mut source = RgbaImage::new(4, 2);
        source.put_pixel(0, 1, BLUE);
        let output = resize(&source, 4, 2, ImageResizeMode::Fill).unwrap();
        assert_eq!(output.get_pixel(0, 1), &BLUE);
    }

    #[test]
    fn resize_fit_copies_at_an_offset_when_the_size_matches() {
        // 4x2 into 4x4: the fit is the whole source at y = 1, a copy rather than a resample.
        let mut source = RgbaImage::new(4, 2);
        source.put_pixel(3, 1, BLUE);
        let output = resize(&source, 4, 4, ImageResizeMode::Fit).unwrap();
        assert_eq!(output.get_pixel(3, 2), &BLUE); // Source row 1 lands on row 2.
        assert_eq!(output.get_pixel(3, 0), &TRANSPARENT);
        assert_eq!(output.get_pixel(3, 3), &TRANSPARENT);
    }

    #[test]
    fn resize_resamples_premultiplied_colour() {
        // Legacy filters premultiplied colour. The centred 1x1 crop of a 2x1 source starts at x = 0.5, so
        // the single sample sits exactly between the pixels: half of each. Opaque red under 127/255 blue
        // keeps its red at full strength, which straight-alpha filtering would fade to half.
        let mut source = RgbaImage::new(2, 1);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, Rgba([0, 0, 255, 127]));
        let output = resize(&source, 1, 1, ImageResizeMode::Fill).unwrap();
        assert_eq!(output.get_pixel(0, 0).0, [170, 0, 85, 191]);
    }

    #[test]
    fn resize_stretch_keeps_the_source_direction() {
        // The mapping runs left to right: half red, half blue stays red at the left edge and blue at the
        // right, with the blend between them.
        let mut source = RgbaImage::new(2, 1);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, BLUE);
        let output = resize(&source, 4, 1, ImageResizeMode::Stretch).unwrap();
        assert_eq!(output.get_pixel(0, 0), &RED);
        assert_eq!(output.get_pixel(3, 0), &BLUE);
        let middle = output.get_pixel(1, 0).0;
        assert!(middle[0] > middle[2]); // Still on the red side of the blend.
    }

    #[test]
    fn resize_grows_and_shrinks_a_single_pixel() {
        for mode in [
            ImageResizeMode::Fill,
            ImageResizeMode::Fit,
            ImageResizeMode::Stretch,
        ] {
            let grown = resize(&solid(1, 1, RED), 5, 5, mode).unwrap();
            assert_eq!(grown.dimensions(), (5, 5));
            assert!(grown.pixels().all(|pixel| pixel == &RED));

            let shrunk = resize(&solid(10, 10, RED), 1, 1, mode).unwrap();
            assert_eq!(shrunk.dimensions(), (1, 1));
            assert_eq!(shrunk.get_pixel(0, 0), &RED);
        }
    }

    #[test]
    fn fill_background_composites_over_the_colour() {
        let mut source = RgbaImage::new(2, 1);
        source.put_pixel(0, 0, RED); // Opaque: unchanged.
        source.put_pixel(1, 0, Rgba([0, 0, 255, 128])); // Half-transparent blue over white.
        let output = fill_background(&source, WHITE);
        assert_eq!(output.get_pixel(0, 0), &RED);
        // 0*128/255 + 255*127/255 = 127 red and green, all of the blue, and an opaque result.
        assert_eq!(output.get_pixel(1, 0).0, [127, 127, 255, 255]);

        // A fully transparent source leaves the colour itself.
        let output = fill_background(&RgbaImage::new(1, 1), BLUE);
        assert_eq!(output.get_pixel(0, 0), &BLUE);
    }

    #[test]
    fn output_file_name_replaces_every_token() {
        assert_eq!(
            output_file_name("$filename_resized", "photo"),
            "photo_resized"
        );
        assert_eq!(output_file_name("$filename-$filename", "x"), "x-x");
        // Ordinal and case-sensitive: $FILENAME is not the token.
        assert_eq!(
            output_file_name("$FILENAME_resized", "photo"),
            "$FILENAME_resized"
        );
    }

    #[test]
    fn source_stem_cuts_the_last_component_at_its_last_dot() {
        assert_eq!(source_stem(Path::new("/photos/Photo.png")), "Photo");
        assert_eq!(
            source_stem(Path::new("/photos/archive.tar.gz")),
            "archive.tar"
        );
        assert_eq!(source_stem(Path::new("/photos/README")), "README");
        // Path.GetFileNameWithoutExtension treats a name that is only an extension as an empty stem,
        // and a trailing dot as the extension boundary.
        assert_eq!(source_stem(Path::new("/photos/.gitignore")), "");
        assert_eq!(source_stem(Path::new("/photos/photo.")), "photo");
    }

    #[test]
    fn build_output_path_forces_the_format_extension() {
        // The default template: the extension is added.
        let path = build_output_path(
            Path::new("out"),
            "$filename_resized",
            "photo",
            ImageResizeOutputFormat::Jpeg,
        );
        assert_eq!(path.parent(), Some(Path::new("out")));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("photo_resized.jpg")
        );

        // The template's own extension is replaced.
        let path = build_output_path(
            Path::new("out"),
            "$filename.png",
            "photo",
            ImageResizeOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("photo.png")
        );

        // A dotted source name keeps its dots, where legacy cuts the finished name at the last one.
        let path = build_output_path(
            Path::new("out"),
            "$filename_resized",
            "my.photo",
            ImageResizeOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("my.photo_resized.png")
        );

        // A source that is only an extension (the .gitignore case) fills the token with an empty stem.
        let path = build_output_path(
            Path::new("out"),
            "$filename_resized",
            "",
            ImageResizeOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("_resized.png")
        );
        let path = build_output_path(
            Path::new("out"),
            "$filename",
            "",
            ImageResizeOutputFormat::Jpeg,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(".jpg")
        );

        // A template that is only an extension is replaced whole.
        let path = build_output_path(
            Path::new("out"),
            "$filename.png",
            "",
            ImageResizeOutputFormat::Jpeg,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(".jpg")
        );
        let path = build_output_path(
            Path::new("out"),
            ".jpg",
            "photo",
            ImageResizeOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(".png")
        );
    }

    #[test]
    fn only_the_templates_own_extension_is_replaced() {
        let name = |template: &str| output_path(Path::new("out"), template, "my.photo", "jpg");
        assert_eq!(name("$filename.png"), Path::new("out").join("my.photo.jpg"));
        assert_eq!(name("v1.$filename"), Path::new("out").join("v1.my.photo.jpg"));
        assert_eq!(name("v1.2/$filename"), Path::new("out").join("v1.2/my.photo.jpg"));
        assert_eq!(name("small"), Path::new("out").join("small.jpg"));
    }

    #[test]
    fn default_output_folder_is_the_folder_of_the_first_image() {
        assert_eq!(
            default_output_folder(Path::new("/photos/2026/a.png")),
            Path::new("/photos/2026")
        );
        // A bare file name gives the empty folder, like Path.GetDirectoryName.
        assert_eq!(default_output_folder(Path::new("a.png")), Path::new(""));
    }

    #[test]
    fn can_resize_needs_images_size_folder_and_name() {
        let folder = temp_folder("image-resizer", "can-resize");
        assert!(can_resize(true, 8, 8, &folder, DEFAULT_OUTPUT_FILE_NAME));
        assert!(!can_resize(false, 8, 8, &folder, DEFAULT_OUTPUT_FILE_NAME));
        assert!(!can_resize(true, 0, 8, &folder, DEFAULT_OUTPUT_FILE_NAME));
        assert!(!can_resize(true, 8, 8, &folder, "  "));
        assert!(!can_resize(
            true,
            8,
            8,
            Path::new("/does-not-exist"),
            DEFAULT_OUTPUT_FILE_NAME
        ));
    }

    #[test]
    fn resize_images_writes_the_pattern_into_the_same_folder() {
        let folder = temp_folder("image-resizer", "resize-images");
        let first = folder.join("alpha.png");
        let second = folder.join("beta.png");
        solid(60, 30, RED)
            .save(&first)
            .expect("save the source image");
        solid(30, 60, BLUE)
            .save(&second)
            .expect("save the source image");
        let missing = folder.join("missing.png");
        let broken = folder.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();

        let outputs = resize_images(
            [&first, &missing, &broken, &second],
            8,
            8,
            ImageResizeMode::Fit,
            ImageResizeOutputFormat::Png,
            DEFAULT_JPEG_QUALITY,
            Rgba([255, 255, 255, 255]),
            &folder, // AddFiles' rule: output lands in the sources' folder.
            "$filename_resized",
        )
        .unwrap();

        assert_eq!(outputs.len(), 2); // The missing and undecodable files are skipped.
        assert_eq!(outputs[0].parent(), Some(folder.as_path()));
        assert_eq!(outputs[1].parent(), Some(folder.as_path()));
        assert_eq!(
            outputs[0].file_name().and_then(|name| name.to_str()),
            Some("alpha_resized.png")
        );
        assert_eq!(
            outputs[1].file_name().and_then(|name| name.to_str()),
            Some("beta_resized.png")
        );

        // 60x30 fits into 8x8 as 8x4 centred: rows 2-5 keep the colour, the margins stay transparent.
        let saved = image::open(&outputs[0]).unwrap().to_rgba8();
        assert_eq!(saved.dimensions(), (8, 8));
        assert_eq!(saved.get_pixel(0, 2), &RED);
        assert_eq!(saved.get_pixel(0, 0), &TRANSPARENT);
    }

    #[test]
    fn resize_images_writes_jpeg_with_the_jpg_extension() {
        let folder = temp_folder("image-resizer", "resize-images-jpeg");
        let source = folder.join("gamma.png");
        solid(4, 4, RED)
            .save(&source)
            .expect("save the source image");

        let outputs = resize_images(
            [&source],
            4,
            4,
            ImageResizeMode::Stretch,
            ImageResizeOutputFormat::Jpeg,
            90,
            WHITE,
            &folder,
            "$filename",
        )
        .unwrap();

        assert_eq!(outputs.len(), 1);
        assert_eq!(
            outputs[0].file_name().and_then(|name| name.to_str()),
            Some("gamma.jpg")
        );
        let saved = image::open(&outputs[0]).unwrap();
        assert_eq!(saved.dimensions(), (4, 4));
        assert_eq!(saved.color(), ColorType::Rgb8); // JPEG has no alpha.
    }

    #[test]
    fn resize_images_rejects_sizes_below_one() {
        let folder = temp_folder("image-resizer", "resize-images-zero");
        let source = folder.join("a.png");
        solid(2, 2, RED).save(&source).unwrap();

        assert!(
            resize_images(
                [&source],
                0,
                8,
                ImageResizeMode::Stretch,
                ImageResizeOutputFormat::Png,
                90,
                WHITE,
                &folder,
                "$filename_resized"
            )
            .is_err()
        );
    }

    #[test]
    fn save_keeps_png_transparency_and_flattens_jpeg_onto_the_background() {
        let folder = temp_folder("image-resizer", "save");
        // A fit of a 60x30 image into 8x8 has transparent margins.
        let fitted = resize(&solid(60, 30, RED), 8, 8, ImageResizeMode::Fit).unwrap();

        let png_path = folder.join("fitted.png");
        save(
            &fitted,
            &png_path,
            ImageResizeOutputFormat::Png,
            DEFAULT_JPEG_QUALITY,
            Rgba([255, 255, 255, 255]),
        )
        .unwrap();
        let png = image::open(&png_path).unwrap();
        assert_eq!(png.color(), ColorType::Rgba8);
        assert_eq!(png.to_rgba8().get_pixel(0, 0), &TRANSPARENT);

        let jpg_path = folder.join("fitted.jpg");
        save(&fitted, &jpg_path, ImageResizeOutputFormat::Jpeg, 90, WHITE).unwrap();
        let jpg = image::open(&jpg_path).unwrap().to_rgba8();
        assert!(
            jpg.get_pixel(0, 0).0[..3]
                .iter()
                .all(|channel| *channel >= 248)
        );

        // The missing folder of the output path is created, like CreateDirectoryFromFilePath.
        let nested = folder.join("nested/deeper/out.png");
        save(&fitted, &nested, ImageResizeOutputFormat::Png, 90, WHITE).unwrap();
        assert!(nested.is_file());
    }

    #[test]
    fn create_preview_caps_the_size() {
        let folder = temp_folder("image-resizer", "preview");
        let source = folder.join("wide.png");
        solid(3200, 2000, RED)
            .save(&source)
            .expect("save the source image");

        let bytes = create_preview(
            &source,
            3200,
            2000,
            ImageResizeMode::Stretch,
            ImageResizeOutputFormat::Png,
            90,
            WHITE,
        )
        .unwrap();
        assert!(!bytes.is_empty());
        let preview = image::load_from_memory(&bytes).unwrap();
        assert_eq!(preview.dimensions(), (1600, 1000));
    }

    #[test]
    fn create_preview_encodes_jpeg_and_skips_unreadable_files() {
        let folder = temp_folder("image-resizer", "preview-jpeg");
        let source = folder.join("tall.png");
        solid(30, 60, RED)
            .save(&source)
            .expect("save the source image");

        let bytes = create_preview(
            &source,
            8,
            8,
            ImageResizeMode::Fit,
            ImageResizeOutputFormat::Jpeg,
            90,
            WHITE,
        )
        .unwrap();
        let preview = image::load_from_memory(&bytes).unwrap();
        assert_eq!(preview.dimensions(), (8, 8));
        assert_eq!(preview.color(), ColorType::Rgb8);

        // Files that cannot be loaded give no bytes, like the empty array of the legacy service.
        let broken = folder.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        for file in [broken.as_path(), folder.join("absent.png").as_path()] {
            assert!(
                create_preview(
                    file,
                    8,
                    8,
                    ImageResizeMode::Fit,
                    ImageResizeOutputFormat::Png,
                    90,
                    WHITE
                )
                .unwrap()
                .is_empty()
            );
        }
    }
}
