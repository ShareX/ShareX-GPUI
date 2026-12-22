//! Image converter (`legacy/ShareX.Tools/Tools/ImageConverter`): images to another format, with the
//! encoder options the window offers and legacy's output naming.
//!
//! Port of `ImageConverterService` and the batch, naming and state rules of `ImageConverterViewModel`,
//! without the window: the load with EXIF orientation, the encoder for every format (`PNG`, `JPEG`,
//! `WebP`, `GIF`, `BMP`) with the quality, bit-depth, filter and subsampling options, the preview capped
//! by [`MAX_PREVIEW_DIMENSION`], the [`FILE_NAME_TOKEN`] output name with `Path.ChangeExtension`
//! semantics, the same-folder default of `AddFiles`, `CanConvert`'s checks, and the `ConvertImages`
//! batch rules: missing and undecodable files are skipped, the first encode or write error stops the
//! run, and an existing output is overwritten, never given a unique name.
//!
//! The GIF path is legacy's own, ported whole (`SkiaImageHelpers.Quantize` over `IndexedImage`): the
//! adaptive palette of `AdaptiveGifQuantizer` (colour moments split by weighted score, large flat runs
//! reserved before the split, an exact-colour palette when the image already fits, and Sierra Lite
//! dithering through the weighted k-d tree of `GifPaletteMapper`), the octree and grayscale quantizers,
//! and the GIF89a writer with its LZW. The BMP writer is likewise legacy's own, V4 bit fields and all.
//!
//! Where this port differs from the C# app, and why:
//! - Pixels are straight RGBA throughout, as the `image` crate decodes them. Legacy decodes through
//!   Skia and can carry premultiplied colour into the PNG and WebP encoders; that quirk is not
//!   reproduced, so a semi-transparent pixel keeps its straight colour in PNG and WebP output.
//! - The written bytes are this crate's encoders, not Skia's. PNG honours the filter choice (the
//!   `AllFilters` entry maps to the encoder's per-row adaptive pick) and the exact zlib level 0-9;
//!   JPEG is written as libjpeg-turbo writes it for Skia (the `jpeg` module), at the quality and with the
//!   4:2:0, 4:2:2 or 4:4:4 subsampling, so it has the same bytes as C#'s; lossy WebP is libwebp's at the
//!   quality with Skia's settings (method 3), and lossless
//!   WebP is exact (VP8L). The lossless compression-effort option is accepted and recorded, as the
//!   window sends it, but the lossless encoder has no effort knob.
//! - Two tie-breaks .NET leaves unspecified are made deterministic: equal flat-run candidates leave
//!   the heap by insertion order, and the k-d tree sorts equal colours by palette order.
//! - `GIFQuality::Adaptive`'s multi-frame `AddFrame` API is not ported: the converter quantizes one
//!   image at a time, as `CreatePreview` and `ConvertImages` call it.

use anyhow::{Context, Result, bail, ensure};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{
    DynamicImage, ExtendedColorType, ImageEncoder, Rgba, RgbaImage,
};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use crate::image_resizer::{create_parent_folder, unpremultiply};

mod jpeg;

/// The largest dimension a preview may have (`ImageConverterService.MaxPreviewDimension`).
pub const MAX_PREVIEW_DIMENSION: u32 = 1600;

/// The quality `ImageConverterViewModel` starts with.
pub const DEFAULT_QUALITY: u8 = 90;

/// The lossless compression effort `ImageConverterViewModel` starts with.
pub const DEFAULT_WEBP_COMPRESSION_EFFORT: u8 = 75;

/// The PNG compression level `ImageConverterViewModel` starts with.
pub const DEFAULT_PNG_COMPRESSION_LEVEL: u8 = 1;

/// The background colour transparent pixels are flattened onto; the legacy view model starts at
/// opaque white.
pub const DEFAULT_BACKGROUND_COLOR: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// The output file name `ImageConverterViewModel` starts with.
pub const DEFAULT_OUTPUT_FILE_NAME: &str = "$filename_converted";

/// The token in the output file name that [`output_file_name`] replaces with the source image's name.
pub const FILE_NAME_TOKEN: &str = "$filename";

/// The encoded output format (`ImageConverterOutputFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageConverterOutputFormat {
    /// PNG, which keeps the alpha channel unless the bit depth says otherwise.
    Png,
    /// JPEG, which flattens onto the background colour first.
    Jpeg,
    /// WebP, lossless through this crate's encoder, lossy refused with an error.
    Webp,
    /// GIF, through legacy's own quantizer and writer.
    Gif,
    /// BMP, through legacy's own writer, 24 or 32 bits per pixel.
    Bmp,
}

impl ImageConverterOutputFormat {
    /// The format at a combo box index, clamped into range like `ImageConverterViewModel`
    /// `GetOutputFormat` (`Math.Clamp(index, 0, OutputFormatOptions.Count - 1)`).
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 4) {
            0 => Self::Png,
            1 => Self::Jpeg,
            2 => Self::Webp,
            3 => Self::Gif,
            _ => Self::Bmp,
        }
    }

    /// The combo box index of this format, the inverse of [`ImageConverterOutputFormat::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Png => 0,
            Self::Jpeg => 1,
            Self::Webp => 2,
            Self::Gif => 3,
            Self::Bmp => 4,
        }
    }

    /// `ImageConverterService.GetFileExtension`: the extension legacy writes for this format.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
        }
    }
}

/// The view model's default format (`SelectedOutputFormatIndex = 0`).
impl Default for ImageConverterOutputFormat {
    fn default() -> Self {
        Self::Png
    }
}

/// The GIF palette mode (`GIFQuality`, in `Enum.GetValues` order, as the combo box lists them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifQuality {
    /// The octree quantizer with 255 colours, like `SkiaImageHelpers.Quantize`'s default case.
    Default,
    /// Also the octree quantizer with 255 colours; the legacy entry exists for the combo box.
    Bit8,
    /// The octree quantizer with 15 colours.
    Bit4,
    /// A 256-shade grayscale palette.
    Grayscale,
    /// The adaptive palette of `AdaptiveGifQuantizer`, with Sierra Lite dithering.
    Adaptive,
}

impl GifQuality {
    /// The quality at a combo box index over `Enum.GetValues<GIFQuality>()`, clamped into range like
    /// `ImageConverterViewModel.GetGifQuality`.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 4) {
            0 => Self::Default,
            1 => Self::Bit8,
            2 => Self::Bit4,
            3 => Self::Grayscale,
            _ => Self::Adaptive,
        }
    }

    /// The combo box index of this quality, the inverse of [`GifQuality::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Default => 0,
            Self::Bit8 => 1,
            Self::Bit4 => 2,
            Self::Grayscale => 3,
            Self::Adaptive => 4,
        }
    }
}

/// The view model's default quality (`SelectedGifQualityIndex = IndexOf(GIFQuality.Adaptive)`).
impl Default for GifQuality {
    fn default() -> Self {
        Self::Adaptive
    }
}

/// The PNG alpha choice (`PNGBitDepth`). The combo box lists `Automatic`, `Bit32` and `Bit24`; the
/// legacy type also has a `Default` value the window never offers, kept here with the fall-through
/// behaviour legacy's save path gives it (encode the pixels as they are).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngBitDepth {
    /// Legacy's unreachable-from-the-window value: write the pixels as they come, alpha and all.
    Default,
    /// A 24-bit PNG unless the image is opaque, in which case alpha is simply dropped.
    Automatic,
    /// Always a 32-bit PNG, keeping the alpha channel.
    Bit32,
    /// A 24-bit PNG: the image is flattened onto the background colour first.
    Bit24,
}

impl PngBitDepth {
    /// The bit depth at a combo box index over the `PngBitDepths` array
    /// (`[PNGBitDepth.Automatic, PNGBitDepth.Bit32, PNGBitDepth.Bit24]`), clamped into range like
    /// `ImageConverterViewModel.GetPngBitDepth`.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 2) {
            0 => Self::Automatic,
            1 => Self::Bit32,
            _ => Self::Bit24,
        }
    }

    /// The combo box index of this depth, the inverse of [`PngBitDepth::from_index`]. `Default` is
    /// never at an index; it maps to `Automatic`'s, the nearest the window can express.
    pub fn index(self) -> i64 {
        match self {
            Self::Default | Self::Automatic => 0,
            Self::Bit32 => 1,
            Self::Bit24 => 2,
        }
    }
}

/// The view model's default depth (`SelectedPngBitDepthIndex = 0`, `PNGBitDepth.Automatic`).
impl Default for PngBitDepth {
    fn default() -> Self {
        Self::Automatic
    }
}

/// The BMP alpha choice (`BMPBitDepth`, in `Enum.GetValues` order, as the combo box lists them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BmpBitDepth {
    /// 32 bits with an alpha channel, unless the image is opaque, in which case 24 bits.
    Automatic,
    /// Always 32 bits, written with a V4 header whose bit fields declare the alpha mask.
    Bit32,
    /// Always 24 bits: the image is flattened onto the background colour first.
    Bit24,
}

impl BmpBitDepth {
    /// The bit depth at a combo box index over `Enum.GetValues<BMPBitDepth>()`, clamped into range
    /// like `ImageConverterViewModel.GetBmpBitDepth`.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 2) {
            0 => Self::Automatic,
            1 => Self::Bit32,
            _ => Self::Bit24,
        }
    }

    /// The combo box index of this depth, the inverse of [`BmpBitDepth::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Automatic => 0,
            Self::Bit32 => 1,
            Self::Bit24 => 2,
        }
    }
}

/// The view model's default depth (`SelectedBmpBitDepthIndex = IndexOf(BMPBitDepth.Bit24)`).
impl Default for BmpBitDepth {
    fn default() -> Self {
        Self::Bit24
    }
}

/// The PNG predictor filter (`SKPngEncoderFilterFlags`, in the order the combo box lists them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PngFilter {
    /// Try every filter and keep the best per scanline (`AllFilters`, the "Automatic" combo entry);
    /// this crate's encoder does the per-scanline choosing itself.
    AllFilters,
    /// No filter.
    None,
    /// Filter against the pixel to the left.
    Sub,
    /// Filter against the scanline above.
    Up,
    /// Filter against the average of left and above.
    Avg,
    /// Filter with Paeth's predictor.
    Paeth,
}

impl PngFilter {
    /// The filter at a combo box index over the `PngFilters` array, clamped into range like
    /// `ImageConverterViewModel.GetPngEncoderOptions`.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 5) {
            0 => Self::AllFilters,
            1 => Self::None,
            2 => Self::Sub,
            3 => Self::Up,
            4 => Self::Avg,
            _ => Self::Paeth,
        }
    }

    /// The combo box index of this filter, the inverse of [`PngFilter::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::AllFilters => 0,
            Self::None => 1,
            Self::Sub => 2,
            Self::Up => 3,
            Self::Avg => 4,
            Self::Paeth => 5,
        }
    }
}

/// The view model's default filter (`SelectedPngFilterIndex = 0`, `AllFilters`).
impl Default for PngFilter {
    fn default() -> Self {
        Self::AllFilters
    }
}

/// The JPEG chroma subsampling (`SKJpegEncoderDownsample`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JpegSubsampling {
    /// 4:2:0, the legacy default.
    Downsample420,
    /// 4:2:2.
    Downsample422,
    /// 4:4:4.
    Downsample444,
}

impl JpegSubsampling {
    /// The subsampling at a combo box index over the `JpegSubsamplingModes` array, clamped into range
    /// like `ImageConverterViewModel.GetJpegSubsampling`.
    pub fn from_index(index: i64) -> Self {
        match index.clamp(0, 2) {
            0 => Self::Downsample420,
            1 => Self::Downsample422,
            _ => Self::Downsample444,
        }
    }

    /// The combo box index of this mode, the inverse of [`JpegSubsampling::from_index`].
    pub fn index(self) -> i64 {
        match self {
            Self::Downsample420 => 0,
            Self::Downsample422 => 1,
            Self::Downsample444 => 2,
        }
    }
}

/// The view model's default subsampling (`SelectedJpegSubsamplingIndex = 0`).
impl Default for JpegSubsampling {
    fn default() -> Self {
        Self::Downsample420
    }
}

/// The converter's settings, one field per encoder option the window exposes, starting at the view
/// model's defaults. This is everything `ConvertAsync` gathers before calling `ConvertImages`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConvertOptions {
    /// The format to write.
    pub format: ImageConverterOutputFormat,
    /// The JPEG and lossy WebP quality, 0-100.
    pub quality: u8,
    /// Whether WebP output is lossless (`WebpLossless`).
    pub webp_lossless: bool,
    /// The lossless WebP compression effort, 0-100; recorded as the window sends it, though this
    /// crate's lossless encoder has no effort knob.
    pub webp_compression_effort: u8,
    /// The PNG predictor filter.
    pub png_filter: PngFilter,
    /// The PNG zlib compression level, clamped to 0-9 on use, as `GetPngEncoderOptions` clamps it.
    pub png_compression_level: u8,
    /// The PNG alpha choice.
    pub png_bit_depth: PngBitDepth,
    /// The BMP alpha choice.
    pub bmp_bit_depth: BmpBitDepth,
    /// The JPEG chroma subsampling choice.
    pub jpeg_subsampling: JpegSubsampling,
    /// The GIF palette mode.
    pub gif_quality: GifQuality,
    /// The colour transparent pixels are flattened onto.
    pub background_color: Rgba<u8>,
}

impl Default for ConvertOptions {
    /// The view model's starting state, field by field.
    fn default() -> Self {
        Self {
            format: ImageConverterOutputFormat::default(),
            quality: DEFAULT_QUALITY,
            webp_lossless: false,
            webp_compression_effort: DEFAULT_WEBP_COMPRESSION_EFFORT,
            png_filter: PngFilter::default(),
            png_compression_level: DEFAULT_PNG_COMPRESSION_LEVEL,
            png_bit_depth: PngBitDepth::default(),
            bmp_bit_depth: BmpBitDepth::default(),
            jpeg_subsampling: JpegSubsampling::default(),
            gif_quality: GifQuality::default(),
            background_color: DEFAULT_BACKGROUND_COLOR,
        }
    }
}

/// `ImageConverterService.GetPreviewSize`: a size capped so its largest dimension is at most
/// [`MAX_PREVIEW_DIMENSION`], keeping the aspect ratio, with each side at least 1 pixel. Halves round
/// to the even side, like C#'s `Math.Round`.
pub fn preview_size(width: u32, height: u32) -> (u32, u32) {
    crate::image_resizer::preview_size(width, height)
}

/// The result of [`create_preview`] (`ImageConverterPreview`): the encoded bytes and the source
/// image's dimensions, not the preview's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageConverterPreview {
    /// The encoded preview, empty when the file could not be loaded.
    pub data: Vec<u8>,
    /// The width of the source image.
    pub width: u32,
    /// The height of the source image.
    pub height: u32,
}

/// `ImageConverterService.CreatePreview`: the encoded preview of one image, its size capped by
/// [`preview_size`], resampled with the Catmull-Rom cubic of `CreatePreviewBitmap`. A file that cannot
/// be loaded gives no bytes and a zero size, like the empty array of the legacy service; an encode
/// failure is returned.
pub fn create_preview(file_path: &Path, options: &ConvertOptions) -> Result<ImageConverterPreview> {
    let Some(source) = load_image(file_path) else {
        return Ok(ImageConverterPreview {
            data: Vec::new(),
            width: 0,
            height: 0,
        });
    };

    let (source_width, source_height) = source.dimensions();
    let (preview_width, preview_height) = preview_size(source_width, source_height);
    let preview = create_preview_bitmap(&source, preview_width, preview_height);
    let mut bytes = Cursor::new(Vec::new());
    encode(&preview, &mut bytes, options)?;
    Ok(ImageConverterPreview {
        data: bytes.into_inner(),
        width: source_width,
        height: source_height,
    })
}

/// `ImageConverterService.Save` with `FileHelpers.CreateDirectoryFromFilePath`: encode the image, then
/// create the output folder if it is missing and write the file over anything already there
/// (`FileMode.Create`). Legacy encodes to memory first and opens the file only to write it, so a
/// failed encode leaves no half-written or empty file behind; this port does the same.
pub fn save(image: &RgbaImage, file_path: &Path, options: &ConvertOptions) -> Result<()> {
    let mut bytes = Cursor::new(Vec::new());
    encode(image, &mut bytes, options)?;
    create_parent_folder(file_path)?;
    fs::write(file_path, bytes.into_inner())
        .with_context(|| format!("failed to write {}", file_path.display()))
}

/// `ImageConverterViewModel.ConvertImages`: convert every loadable image in `image_files` and write it
/// to `output_folder` under the filled-in `output_file_name`, with the format's extension forced on,
/// returning the files written, in order. A file that is missing or cannot be decoded is skipped, like
/// the `File.Exists` and `LoadImage` checks of the legacy loop; the first encode or write failure stops
/// the batch with that error, as the exception that left the legacy loop did; an output that already
/// exists is overwritten.
pub fn convert_images<I, P>(
    image_files: I,
    options: &ConvertOptions,
    output_folder: &Path,
    output_file_name: &str,
) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let mut output_files = Vec::new();
    for file_path in image_files {
        let file_path = file_path.as_ref();
        if !file_path.is_file() {
            continue;
        }

        let Some(source) = load_image(file_path) else {
            continue;
        };

        let output_path = build_output_path(
            output_folder,
            output_file_name,
            &source_stem(file_path),
            options.format,
        );
        save(&source, &output_path, options)?;
        output_files.push(output_path);
    }

    Ok(output_files)
}

/// The pure part of `ImageConverterViewModel.CanConvert`: at least one image, an existing output
/// folder and a file name that is not blank. The busy flag stays with the window.
pub fn can_convert(has_images: bool, output_folder: &Path, output_file_name: &str) -> bool {
    has_images && output_folder.is_dir() && !output_file_name.trim().is_empty()
}

/// `ImageConverterService.LoadImage`: decode a file, applying its EXIF orientation when
/// `HelpersOptions.RotateImageByExifOrientationData` (on by default) is on. Returns nothing when the file
/// cannot be decoded, like the null of the legacy code.
pub fn load_image(file_path: &Path) -> Option<RgbaImage> {
    crate::image_resizer::load_image(file_path)
}

/// `Path.GetFileNameWithoutExtension` for the token: the final component of `file_path`, cut at its
/// last dot. A name that is only an extension (".gitignore") has an empty stem, and a trailing dot is
/// dropped ("photo." is "photo"), exactly like the C# helper; a name with no dot is itself.
pub fn source_stem(file_path: &Path) -> String {
    crate::image_resizer::source_stem(file_path)
}

/// The output path for one image (`ConvertImages`): the folder joined with the filled-in template,
/// with the extension forced to the format's, as `Path.Combine` followed by `Path.ChangeExtension`.
/// Only the part after the last dot of the built name goes, so a template of `$filename_converted`
/// and a source called `my.photo.png` writes `my.png`; a name whose only dot is its first character
/// (`.png`) is replaced whole, exactly as the legacy tool does.
pub fn build_output_path(
    output_folder: &Path,
    file_name_template: &str,
    source_name: &str,
    format: ImageConverterOutputFormat,
) -> PathBuf {
    crate::image_resizer::output_path(output_folder, file_name_template, source_name, format.extension())
}

/// The output folder rule of `AddFiles`: when the folder is still empty it becomes the folder of the
/// first added image, so output lands beside its sources.
pub fn default_output_folder(first_image: &Path) -> &Path {
    crate::image_resizer::default_output_folder(first_image)
}

/// Encodes `image` with `options` into memory: the converter's encoder for the capture pipeline's
/// `TaskHelpers.SaveImageAsStream`, which takes the same choices from the task's image settings.
pub fn encode_to_vec(image: &RgbaImage, options: &ConvertOptions) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    encode(image, &mut out, options)?;
    Ok(out)
}

/// The encode half of [`save`], one branch per format, mirroring `ImageConverterService.Encode`.
fn encode<W: Write>(image: &RgbaImage, mut writer: W, options: &ConvertOptions) -> Result<()> {
    match options.format {
        ImageConverterOutputFormat::Png => encode_png(image, options, &mut writer),
        ImageConverterOutputFormat::Jpeg => encode_jpeg(image, options, &mut writer),
        ImageConverterOutputFormat::Webp => encode_webp(image, options, &mut writer),
        ImageConverterOutputFormat::Gif => {
            gif::quantize(image, options.gif_quality)?.write_gif(&mut writer)
        }
        ImageConverterOutputFormat::Bmp => {
            // The service flattens before saving only for Bit24; Automatic and Bit32 decide for
            // themselves in the writer.
            let flattened = if options.bmp_bit_depth == BmpBitDepth::Bit24 {
                Some(flatten_background(image, options.background_color))
            } else {
                None
            };
            encode_bmp(
                flattened.as_ref().unwrap_or(image),
                options.bmp_bit_depth,
                &mut writer,
            )
        }
    }
}

/// `ImageConverterService.Encode`'s PNG branch over `SkiaImageHelpers.SavePNG`: Bit24 flattens onto the
/// background and drops alpha, Bit32 always keeps alpha, Automatic keeps alpha only when the image is
/// not opaque, and legacy's unreachable `Default` writes the pixels as they come.
fn encode_png<W: Write>(image: &RgbaImage, options: &ConvertOptions, writer: &mut W) -> Result<()> {
    let filter = match options.png_filter {
        PngFilter::AllFilters => FilterType::Adaptive,
        PngFilter::None => FilterType::NoFilter,
        PngFilter::Sub => FilterType::Sub,
        PngFilter::Up => FilterType::Up,
        PngFilter::Avg => FilterType::Avg,
        PngFilter::Paeth => FilterType::Paeth,
    };
    // Math.Clamp(PngCompressionLevel, 0, 9): a u8 is never negative, so 9 is the whole clamp. Level 0
    // is zlib's stored blocks, which the encoder calls NoCompression. Level 1 (the default, and what
    // captures use) takes the encoder's fast deflate: `Level(1)` goes through a slower one that made a
    // 1920x1080 capture take 29 ms instead of 8 ms for a file about 1% smaller (measured, release).
    let compression = match options.png_compression_level.min(9) {
        0 => CompressionType::Uncompressed,
        1 => CompressionType::Fast,
        level => CompressionType::Level(level),
    };
    let encoder = PngEncoder::new_with_quality(&mut *writer, compression, filter);
    let result = match options.png_bit_depth {
        PngBitDepth::Bit24 => {
            let flattened = flatten_background(image, options.background_color);
            encoder.write_image(
                DynamicImage::ImageRgba8(flattened).to_rgb8().as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgb8,
            )
        }
        // An opaque capture: converted straight from the borrowed pixels, not through a copy of them.
        PngBitDepth::Automatic if !has_transparency(image) => encoder.write_image(
            image::buffer::ConvertBuffer::<image::RgbImage>::convert(image).as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        ),
        PngBitDepth::Automatic | PngBitDepth::Bit32 | PngBitDepth::Default => encoder.write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        ),
    };
    result.with_context(|| "failed to encode the image as PNG")
}

/// `ImageConverterService.Encode`'s JPEG branch over `SkiaImageHelpers.GetJPEGEncoderOptions`: flatten
/// onto the background, then encode at the quality, which the encoder scales with libjpeg's own
/// algorithm, and the chroma subsampling.
fn encode_jpeg<W: Write>(
    image: &RgbaImage,
    options: &ConvertOptions,
    writer: &mut W,
) -> Result<()> {
    // Math.Clamp(quality, 0, 100) on the way into libjpeg's scaling, where 0 counts as 1.
    let quality = options.quality.min(100);
    let sampling = match options.jpeg_subsampling {
        JpegSubsampling::Downsample420 => jpeg::Sampling::Halved,
        JpegSubsampling::Downsample422 => jpeg::Sampling::HalvedAcross,
        JpegSubsampling::Downsample444 => jpeg::Sampling::Whole,
    };
    // Flattened onto the background as `flatten_background` does it, pixel by pixel inside the writer.
    let background = [options.background_color.0[0], options.background_color.0[1], options.background_color.0[2]];
    let bytes = jpeg::encode(image, background, sampling, quality).with_context(|| "failed to encode the image as JPEG")?;
    writer.write_all(&bytes).with_context(|| "failed to write the JPEG image")
}

/// `ImageConverterService.Encode`'s WebP branch over `SKWebpEncoderOptions`. The image keeps its
/// alpha. Lossy goes through libwebp at the quality, as Skia's encoder does; lossless through the
/// exact VP8L encoder of `image`.
fn encode_webp<W: Write>(
    image: &RgbaImage,
    options: &ConvertOptions,
    writer: &mut W,
) -> Result<()> {
    if !options.webp_lossless {
        // Skia's `SkWebpEncoder` settings: `WebPConfigPreset(WEBP_PRESET_DEFAULT, quality)` (libwebp's defaults at
        // the quality) with method 3, where libwebp's default is 4.
        let mut config = webp::WebPConfig::new().map_err(|()| anyhow::anyhow!("failed to set up the WebP encoder"))?;
        config.lossless = 0;
        config.quality = f32::from(options.quality.min(100));
        config.method = 3;
        let encoded = webp::Encoder::from_rgba(image.as_raw(), image.width(), image.height())
            .encode_advanced(&config)
            .map_err(|e| anyhow::anyhow!("failed to encode the image as WebP: {e:?}"))?;
        return writer.write_all(&encoded).with_context(|| "failed to write the WebP image");
    }
    WebPEncoder::new_lossless(&mut *writer)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .with_context(|| "failed to encode the image as WebP")
}

/// `SkiaImageHelpers.SaveBMP`: the BMP file legacy writes itself, 24 or 32 bits per pixel. The 24-bit
/// form is a BITMAPINFOHEADER with BGR rows padded to 4 bytes, bottom row first; the 32-bit form adds
/// a BITMAPV4HEADER whose bit fields declare the alpha mask, with BGRA rows. `depth` follows the same
/// rule as the legacy helper: `Bit32` or `Automatic`-and-transparent write 32 bits, everything else 24.
fn encode_bmp<W: Write>(image: &RgbaImage, depth: BmpBitDepth, writer: &mut W) -> Result<()> {
    let alpha =
        depth == BmpBitDepth::Bit32 || depth == BmpBitDepth::Automatic && has_transparency(image);
    let (width, height) = image.dimensions();
    let bytes_per_pixel = if alpha { 4 } else { 3 };
    // The legacy stride: `(width * bytesPerPixel + 3) / 4 * 4`, rows padded to 4 bytes.
    let stride = (width as usize * bytes_per_pixel).div_ceil(4) * 4;
    let header_size: usize = if alpha { 108 } else { 40 };
    let pixel_offset = 14 + header_size;
    let pixel_size = stride * height as usize;
    let file_size = u32::try_from(pixel_offset + pixel_size)
        .context("the BMP would not fit the format's 32-bit size field")?;

    writer.write_all(&[0x42, 0x4D])?; // The little-endian 0x4D42: "BM".
    writer.write_all(&file_size.to_le_bytes())?;
    writer.write_all(&[0; 4])?; // Reserved.
    writer.write_all(&(pixel_offset as u32).to_le_bytes())?;
    writer.write_all(&(header_size as u32).to_le_bytes())?;
    writer.write_all(&(width as i32).to_le_bytes())?;
    writer.write_all(&(height as i32).to_le_bytes())?;
    writer.write_all(&1u16.to_le_bytes())?; // Planes.
    writer.write_all(&((bytes_per_pixel * 8) as u16).to_le_bytes())?;
    let compression: u32 = if alpha { 3 } else { 0 }; // BI_BITFIELDS for the alpha form.
    writer.write_all(&compression.to_le_bytes())?;
    writer.write_all(&(pixel_size as u32).to_le_bytes())?;
    writer.write_all(&3780u32.to_le_bytes())?; // 72 DPI, legacy's 3780 pixels per metre.
    writer.write_all(&3780u32.to_le_bytes())?;
    writer.write_all(&[0; 8])?; // Colours used and important.
    if alpha {
        // BITMAPV4HEADER declares the alpha mask so decoders preserve transparency.
        writer.write_all(&0x00FF0000u32.to_le_bytes())?;
        writer.write_all(&0x0000FF00u32.to_le_bytes())?;
        writer.write_all(&0x000000FFu32.to_le_bytes())?;
        writer.write_all(&0xFF000000u32.to_le_bytes())?;
        writer.write_all(&0x73524742u32.to_le_bytes())?; // LCS_sRGB.
        writer.write_all(&[0; 48])?; // Unused colour endpoints and gamma values.
    }

    let mut row = vec![0u8; stride];
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = image.get_pixel(x, y);
            let offset = x as usize * bytes_per_pixel;
            row[offset] = pixel.0[2];
            row[offset + 1] = pixel.0[1];
            row[offset + 2] = pixel.0[0];
            if alpha {
                row[offset + 3] = pixel.0[3];
            }
        }
        writer.write_all(&row)?;
    }
    Ok(())
}

/// `SkiaPixelBuffer.IsTransparent`: whether any pixel is not fully opaque. Straight alpha, as the
/// legacy helper reads the unpremultiplied buffer.
fn has_transparency(image: &RgbaImage) -> bool {
    image.pixels().any(|pixel| pixel.0[3] < 255)
}

/// `ImageConverterService.FlattenBackground` (the same composite as `SkiaImageHelpers.FillBackground`,
/// which `image_resizer` ports identically): the image drawn over a solid colour, what legacy flattens
/// JPEG, 24-bit PNG and 24-bit BMP output onto. Straight source-over in exact integer arithmetic: an
/// opaque colour gives an opaque result, and an opaque source is kept as it is.
fn flatten_background(source: &RgbaImage, color: Rgba<u8>) -> RgbaImage {
    // Legacy builds the background with `new SKColor(r, g, b)`: it is always opaque, whatever alpha the window colour has.
    crate::image_resizer::fill_background(source, Rgba([color.0[0], color.0[1], color.0[2], 255]))
}

/// `ImageConverterService.CreatePreviewBitmap`: the source stretched over `width` x `height` with the
/// Catmull-Rom cubic resampler of `SKCubicResampler.CatmullRom`, on a transparent canvas. Filtering
/// runs on premultiplied colour, like Skia's premultiplied bitmaps, so transparent edges blend without
/// halos. Catmull-Rom passes exactly through the source pixels, so a preview the size of its source
/// is a copy.
fn create_preview_bitmap(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let mut canvas = RgbaImage::new(width, height);
    let (source_width, source_height) = source.dimensions();
    if source_width == 0 || source_height == 0 {
        // Drawing from an empty source leaves the blank canvas.
        return canvas;
    }

    let raw = source.as_raw();
    let source_stride = source_width as usize * 4;

    // A destination pixel centre j + 0.5 maps to source position (j + 0.5) * scale - 0.5, in pixel
    // units, like Skia's rectangle mapping. The column taps are the same for every row.
    let column_taps: Vec<_> = (0..width)
        .map(|j| {
            let position = (j as f32 + 0.5) * (source_width as f32 / width as f32) - 0.5;
            sample_taps(position, source_width)
        })
        .collect();

    for i in 0..height {
        let position = (i as f32 + 0.5) * (source_height as f32 / height as f32) - 0.5;
        let (row_taps, row_weights) = sample_taps(position, source_height);
        for j in 0..width {
            let (column_taps, column_weights) = column_taps[j as usize];
            // Premultiplied colour, times 255, so unpremultiplying is one division per channel at the
            // end.
            let mut accumulator = [0.0_f32; 4];
            for (row, row_weight) in row_taps.iter().zip(&row_weights) {
                let row_start = *row as usize * source_stride;
                for (column, column_weight) in column_taps.iter().zip(&column_weights) {
                    let weight = row_weight * column_weight;
                    let pixel = &raw[row_start + *column as usize * 4..][..4];
                    let alpha = f32::from(pixel[3]);
                    accumulator[3] += alpha * weight;
                    for channel in 0..3 {
                        accumulator[channel] += f32::from(pixel[channel]) * alpha * weight;
                    }
                }
            }
            canvas.put_pixel(j, i, unpremultiply(&accumulator));
        }
    }
    canvas
}

/// The four source pixels a cubic sample of `position` blends, and their weights: the pixels at
/// `floor(position) - 1` to `floor(position) + 2`, clamped into `size`, weights normalised to 1.
/// `position` is in source pixels, pixel centres at whole numbers, as Skia's rectangle sampling works.
fn sample_taps(position: f32, size: u32) -> ([u32; 4], [f32; 4]) {
    crate::image_resizer::sample_taps_with(catmull_rom_kernel, position, size)
}

/// The BC-spline cubic kernel at B = 0, C = 1/2: the exact sampling of `SKCubicResampler.CatmullRom`,
/// which `CreatePreviewBitmap` holds. It passes through the source pixels and goes to zero two pixels
/// out.
fn catmull_rom_kernel(x: f32) -> f32 {
    let a = x.abs();
    if a < 1.0 {
        1.5 * a.powi(3) - 2.5 * a.powi(2) + 1.0
    } else if a < 2.0 {
        -0.5 * a.powi(3) + 2.5 * a.powi(2) - 4.0 * a + 2.0
    } else {
        0.0
    }
}

/// Legacy's GIF pipeline: the quantizers behind `SkiaImageHelpers.Quantize` and the GIF89a writer of
/// `IndexedImage.SaveGif`, ported from `ShareX.HelpersLib/GIF` byte for byte. The Animated GIF trimmer
/// writes its re-encoded frames through the same writer, a header and then one frame at a time.
pub(crate) mod gif {
    use super::*;
    use std::cmp::Ordering;
    use std::collections::{BTreeSet, BinaryHeap, HashMap};

    /// `SkiaImageHelpers.Quantize`: pick the quantizer for `quality` and reduce `source` to palette
    /// indices. The view model's combo box values map exactly: Adaptive is the default path, Bit4 is
    /// the 15-colour octree, and Default and Bit8 both take the 255-colour octree, as the legacy
    /// switch's default case does.
    pub(crate) fn quantize(source: &RgbaImage, quality: GifQuality) -> Result<IndexedGifImage> {
        match quality {
            GifQuality::Adaptive => adaptive::quantize(source),
            GifQuality::Bit4 => octree::quantize(source, 15, 4),
            GifQuality::Default | GifQuality::Bit8 => octree::quantize(source, 255, 4),
            GifQuality::Grayscale => grayscale(source),
        }
    }

    /// `IndexedImage`: palette pixels ready for the GIF writer.
    pub(crate) struct IndexedGifImage {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        palette: Vec<Rgba<u8>>,
    }

    impl IndexedGifImage {
        /// The constructor's checks: a size of at least 1 each way, one index per pixel, and a
        /// palette of 1 to 256 colours.
        fn new(width: u32, height: u32, pixels: Vec<u8>, palette: Vec<Rgba<u8>>) -> Result<Self> {
            ensure!(
                width >= 1 && height >= 1,
                "the indexed image must have a size"
            );
            ensure!(
                pixels.len() == width as usize * height as usize,
                "the indexed image must have one index per pixel"
            );
            ensure!(
                !palette.is_empty() && palette.len() <= 256,
                "the palette must hold 1 to 256 colours"
            );
            Ok(Self {
                width,
                height,
                pixels,
                palette,
            })
        }

        /// `IndexedImage.SaveGif`: the GIF89a header, the one frame with its local palette and
        /// graphic control extension, and the trailer.
        pub(super) fn write_gif<W: Write>(&self, mut writer: W) -> Result<()> {
            self.write_header(&mut writer)?;
            self.write_frame(&mut writer, 0)?;
            writer.write_all(&[0x3B])?;
            Ok(())
        }

        /// `IndexedImage.WriteHeader` without a global palette: the GIF89a signature and the
        /// logical screen of this image's size. Every frame then carries a local palette.
        pub(crate) fn write_header<W: Write>(&self, writer: &mut W) -> Result<()> {
            self.validate_size()?;
            writer.write_all(b"GIF89a")?;
            writer.write_all(&(self.width as u16).to_le_bytes())?;
            writer.write_all(&(self.height as u16).to_le_bytes())?;
            writer.write_all(&[0x70, 0, 0])?;
            Ok(())
        }

        /// `IndexedImage.WriteFrame` at the origin with its own palette, restoring the background
        /// afterwards: the graphic control extension, the image descriptor, the local colour table
        /// and the LZW data. `delay` is in milliseconds; GIF stores hundredths of a second, so it is
        /// divided by 10, as `delay / 10` truncates it.
        pub(crate) fn write_frame<W: Write>(&self, writer: &mut W, delay: u32) -> Result<()> {
            self.validate_size()?;

            // Transparency is on when the palette has a transparent colour: the first palette entry
            // that is not opaque, as `Array.FindIndex` finds it. Flag 8 disposes the frame to the
            // background.
            let transparent: i32 = self
                .palette
                .iter()
                .position(|color| color.0[3] < 128)
                .map(|index| index as i32)
                .unwrap_or(-1);
            let bits = self.palette_bits();
            let delay = (delay / 10).min(u32::from(u16::MAX)) as u16;
            writer.write_all(&[0x21, 0xF9, 0x04])?;
            writer.write_all(&[8 | u8::from(transparent >= 0)])?;
            writer.write_all(&delay.to_le_bytes())?;
            writer.write_all(&[transparent.max(0) as u8, 0])?;

            // The image descriptor with its local colour table.
            writer.write_all(&[0x2C])?;
            writer.write_all(&0u16.to_le_bytes())?; // Left.
            writer.write_all(&0u16.to_le_bytes())?; // Top.
            writer.write_all(&(self.width as u16).to_le_bytes())?;
            writer.write_all(&(self.height as u16).to_le_bytes())?;
            writer.write_all(&[0x80 | (bits - 1) as u8])?;
            for index in 0..(1 << bits) {
                let color = self.palette.get(index as usize).copied();
                let color = color.unwrap_or(Rgba([0, 0, 0, 255])); // Black padding.
                writer.write_all(&color.0[..3])?;
            }

            // The LZW data in 255-byte sub-blocks, then the block terminator.
            writer.write_all(&[self.minimum_code_size(bits) as u8])?;
            let data = compress(&self.pixels, self.minimum_code_size(bits));
            for chunk in data.chunks(255) {
                writer.write_all(&[chunk.len() as u8])?;
                writer.write_all(chunk)?;
            }
            writer.write_all(&[0])?;
            Ok(())
        }

        /// `ValidateGifSize`: GIF dimensions are 16-bit.
        fn validate_size(&self) -> Result<()> {
            if self.width > u16::MAX as u32 || self.height > u16::MAX as u32 {
                bail!("GIF dimensions cannot exceed 65535 pixels.");
            }
            Ok(())
        }

        /// `GetPaletteBits`: the smallest power-of-two palette table that holds the palette.
        fn palette_bits(&self) -> u32 {
            let mut bits = 1;
            while (1_usize << bits) < self.palette.len() {
                bits += 1;
            }
            bits
        }

        /// `Math.Max(2, bits)`: the LZW minimum code size the frame declares.
        fn minimum_code_size(&self, bits: u32) -> u32 {
            bits.max(2)
        }
    }

    /// `IndexedImage.Compress`: GIF LZW with little-endian bit packing and 12-bit dictionary codes at
    /// most. A direct-lookup dictionary holds `(prefix << 8) | pixel`, and generation tags reset it
    /// without clearing four megabytes.
    pub(crate) fn compress(pixels: &[u8], minimum_code_size: u32) -> Vec<u8> {
        let clear = 1 << minimum_code_size;
        let end = clear + 1;
        let mut next = end + 1;
        let mut size = minimum_code_size + 1;
        let mut generation = 1 << 12;
        let mut dictionary = vec![0_i32; 1 << 20];

        let mut out = Vec::new();
        let mut buffer: u32 = 0;
        let mut buffered_bits = 0;
        let mut write_code = |code: u32, size: u32| {
            buffer |= code << buffered_bits;
            buffered_bits += size;
            while buffered_bits >= 8 {
                out.push((buffer & 0xFF) as u8);
                buffer >>= 8;
                buffered_bits -= 8;
            }
        };

        write_code(clear, size);
        let mut prefix = u32::from(pixels[0]);
        for &pixel in &pixels[1..] {
            let pixel = u32::from(pixel);
            let key = (prefix << 8) | pixel;
            let entry = dictionary[key as usize];
            if entry & !4095 == generation {
                prefix = u32::try_from(entry & 4095).unwrap();
                continue;
            }
            write_code(prefix, size);
            if next < 4096 {
                dictionary[key as usize] = generation | next as i32;
                // The decoder creates an entry one emitted code later than the encoder.
                next += 1;
                if next > (1 << size) && size < 12 {
                    size += 1;
                }
            } else {
                write_code(clear, size);
                generation += 1 << 12;
                next = end + 1;
                size = minimum_code_size + 1;
            }
            prefix = pixel;
        }
        write_code(prefix, size);
        if next == (1 << size) && size < 12 {
            size += 1;
        }
        write_code(end, size);
        if buffered_bits > 0 {
            out.push((buffer & 0xFF) as u8);
        }
        out
    }

    /// `SkiaGrayscaleQuantizer`: a 256-shade ramp, pixels mapped by rounded luminance. Alpha is
    /// ignored, exactly as the legacy override does, so transparent pixels take the luminance of
    /// their colour.
    fn grayscale(source: &RgbaImage) -> Result<IndexedGifImage> {
        let palette: Vec<Rgba<u8>> = (0..256)
            .map(|shade| Rgba([shade as u8, shade as u8, shade as u8, 255]))
            .collect();
        let pixels: Vec<u8> = source
            .pixels()
            .map(|pixel| {
                let luminance = f64::from(pixel.0[0]) * 0.299
                    + f64::from(pixel.0[1]) * 0.587
                    + f64::from(pixel.0[2]) * 0.114;
                (luminance + 0.5) as u8 // `(byte)(luminance + 0.5)`: truncate after the half-step.
            })
            .collect();
        IndexedGifImage::new(source.width(), source.height(), pixels, palette)
    }

    /// `AdaptiveGifQuantizer` and `GifPaletteMapper`: the adaptive palette with Sierra Lite dithering.
    mod adaptive {
        use super::*;

        const COLOR_BITS: u32 = 6;
        const COLOR_SIDE_LENGTH: usize = 1 << COLOR_BITS;
        const HISTOGRAM_SIDE_LENGTH: usize = COLOR_SIDE_LENGTH + 1;
        const ALPHA_THRESHOLD: u8 = 128;
        const MINIMUM_FLAT_RUN: i64 = 8;
        const MAXIMUM_FLAT_CANDIDATES: usize = 64;
        const MAXIMUM_PRESERVED_COLORS: usize = 32;

        /// `AdaptiveGifQuantizer.Quantize` for a single image: build the palette from the image's own
        /// colour moments (255 colours when anything is transparent, 256 otherwise, reserving the
        /// last slot), then map the pixels through it.
        pub(super) fn quantize(source: &RgbaImage) -> Result<IndexedGifImage> {
            let mut moments = ColorMoments::new();
            moments.add_pixels(source);
            let colors = moments.create_palette(if moments.has_transparency { 255 } else { 256 });
            let mut mapper = GifPaletteMapper::new(&colors, moments.has_transparency);
            mapper.quantize(source)
        }

        /// `GetHistogramIndex`: the moments are indexed over a 65x65x65 grid of 6-bit colour cubes,
        /// one past each edge for the cumulative lookups.
        fn histogram_index(red: usize, green: usize, blue: usize) -> usize {
            (red * HISTOGRAM_SIDE_LENGTH + green) * HISTOGRAM_SIDE_LENGTH + blue
        }

        /// One tracked flat-run colour: a bounded weighted-frequency sketch entry, where
        /// `count - error` is the number of pixels definitely observed in runs of it.
        struct FlatCandidate {
            color: u32,
            count: i64,
            error: i64,
        }

        /// One heap entry for a flat candidate: the count the entry was pushed with, and a sequence
        /// number so equal counts leave in a deterministic order (.NET's `PriorityQueue` leaves equal
        /// priorities unspecified; this port breaks ties by insertion).
        #[derive(Clone, Copy)]
        struct FlatHeapEntry {
            count: i64,
            seq: u64,
            id: usize,
        }

        impl PartialEq for FlatHeapEntry {
            fn eq(&self, other: &Self) -> bool {
                self.cmp(other) == Ordering::Equal
            }
        }
        impl Eq for FlatHeapEntry {}
        impl PartialOrd for FlatHeapEntry {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for FlatHeapEntry {
            fn cmp(&self, other: &Self) -> Ordering {
                self.count.cmp(&other.count).then(self.seq.cmp(&other.seq))
            }
        }

        /// `AdaptiveGifQuantizer.ColorMoments`: the histogram of 6-bit colour cubes with their colour
        /// sums, plus the flat-run sketch and the exact-colour set.
        struct ColorMoments {
            weights: Vec<i64>,
            red_moments: Vec<i64>,
            green_moments: Vec<i64>,
            blue_moments: Vec<i64>,
            exact_colors: Option<BTreeSet<u32>>,
            flat_colors: HashMap<u32, usize>,
            flat_candidates: Vec<FlatCandidate>,
            flat_heap: BinaryHeap<std::cmp::Reverse<FlatHeapEntry>>,
            next_seq: u64,
            opaque_pixels: i64,
            distinct_color_count: usize,
            has_transparency: bool,
        }

        impl ColorMoments {
            fn new() -> Self {
                Self {
                    weights: vec![0; HISTOGRAM_SIDE_LENGTH.pow(3)],
                    red_moments: vec![0; HISTOGRAM_SIDE_LENGTH.pow(3)],
                    green_moments: vec![0; HISTOGRAM_SIDE_LENGTH.pow(3)],
                    blue_moments: vec![0; HISTOGRAM_SIDE_LENGTH.pow(3)],
                    exact_colors: Some(BTreeSet::new()),
                    flat_colors: HashMap::new(),
                    flat_candidates: Vec::new(),
                    flat_heap: BinaryHeap::new(),
                    next_seq: 0,
                    opaque_pixels: 0,
                    distinct_color_count: 0,
                    has_transparency: false,
                }
            }

            /// `AddPixels`: count every opaque pixel's colour into the histogram, note transparency,
            /// track flat runs, and keep the exact colour set while it fits a GIF palette (256).
            fn add_pixels(&mut self, source: &RgbaImage) {
                let width = source.width() as usize;
                let height = source.height() as usize;
                let raw = source.as_raw();
                let mut previous_color: i32 = -1;
                let mut opaque_pixels: i64 = 0;
                for y in 0..height {
                    let row = &raw[y * width * 4..(y + 1) * width * 4];
                    let mut run_color: i32 = -1;
                    let mut run_length: i64 = 0;

                    for x in 0..width {
                        let pixel = &row[x * 4..][..4];
                        let blue = pixel[2];
                        let green = pixel[1];
                        let red = pixel[0];
                        if pixel[3] < ALPHA_THRESHOLD {
                            self.has_transparency = true;
                            if run_length >= MINIMUM_FLAT_RUN {
                                self.add_flat_run(run_color, run_length);
                            }
                            run_color = -1;
                            run_length = 0;
                            continue;
                        }

                        let color =
                            (i32::from(red) << 16) | (i32::from(green) << 8) | i32::from(blue);
                        opaque_pixels += 1;
                        if color == run_color {
                            run_length += 1;
                        } else {
                            if run_length >= MINIMUM_FLAT_RUN {
                                self.add_flat_run(run_color, run_length);
                            }
                            run_color = color;
                            run_length = 1;
                        }
                        if color != previous_color {
                            // The set switches off entirely once a GIF palette cannot hold the image.
                            let mut overflow = false;
                            if let Some(colors) = &mut self.exact_colors {
                                colors.insert(color as u32);
                                overflow = colors.len() > 256;
                            }
                            if overflow {
                                self.exact_colors = None;
                            }
                            previous_color = color;
                        }
                        let index = histogram_index(
                            (red >> (8 - COLOR_BITS)) as usize + 1,
                            (green >> (8 - COLOR_BITS)) as usize + 1,
                            (blue >> (8 - COLOR_BITS)) as usize + 1,
                        );
                        if self.weights[index] == 0 {
                            self.distinct_color_count += 1;
                        }
                        self.weights[index] += 1;
                        self.red_moments[index] += i64::from(red);
                        self.green_moments[index] += i64::from(green);
                        self.blue_moments[index] += i64::from(blue);
                    }
                    if run_length >= MINIMUM_FLAT_RUN {
                        self.add_flat_run(run_color, run_length);
                    }
                }
                self.opaque_pixels += opaque_pixels;
            }

            /// `AddFlatRun`: count a run of one colour, at most [`MAXIMUM_FLAT_CANDIDATES`] of them,
            /// evicting the least-observed candidate (refreshing stale priorities as it reaches the
            /// front) when the sketch is full.
            fn add_flat_run(&mut self, color: i32, length: i64) {
                if let Some(&id) = self.flat_colors.get(&(color as u32)) {
                    self.flat_candidates[id].count += length;
                    return;
                }

                let id = if self.flat_colors.len() < MAXIMUM_FLAT_CANDIDATES {
                    let id = self.flat_candidates.len();
                    self.flat_candidates.push(FlatCandidate {
                        color: color as u32,
                        count: length,
                        error: 0,
                    });
                    id
                } else {
                    // Refresh stale priorities until the front holds its current count.
                    while let Some(&entry) = self.flat_heap.peek() {
                        let entry = entry.0;
                        if self.flat_candidates[entry.id].count == entry.count {
                            break;
                        }
                        self.flat_heap.pop();
                        let count = self.flat_candidates[entry.id].count;
                        let seq = self.next_seq;
                        self.next_seq += 1;
                        self.flat_heap.push(std::cmp::Reverse(FlatHeapEntry {
                            count,
                            seq,
                            id: entry.id,
                        }));
                    }
                    let evicted = self
                        .flat_heap
                        .pop()
                        .expect("the flat-run sketch is non-empty once full")
                        .0;
                    let minimum = self.flat_candidates[evicted.id].count;
                    self.flat_colors
                        .remove(&self.flat_candidates[evicted.id].color);
                    self.flat_candidates[evicted.id] = FlatCandidate {
                        color: color as u32,
                        count: minimum + length,
                        error: minimum,
                    };
                    evicted.id
                };
                self.flat_colors.insert(color as u32, id);
                let seq = self.next_seq;
                self.next_seq += 1;
                let count = self.flat_candidates[id].count;
                self.flat_heap
                    .push(std::cmp::Reverse(FlatHeapEntry { count, seq, id }));
            }

            /// `CreatePalette`: the exact colours when the image already fits a GIF palette (sorted
            /// ascending, as `HashSet.Order()` sorts them); otherwise the up-to-32 flat colours the
            /// sketch definitely observed, their weight taken out of the histogram, then cube splits
            /// of what is left, each cube's entry the rounded average of its colours.
            fn create_palette(&mut self, maximum_color_count: usize) -> Vec<Rgba<u8>> {
                if self.distinct_color_count == 0 {
                    return vec![Rgba([0, 0, 0, 255])]; // Color.Black.
                }

                if let Some(colors) = &self.exact_colors
                    && colors.len() <= maximum_color_count
                {
                    return colors
                        .iter()
                        .map(|&color| {
                            Rgba([(color >> 16) as u8, (color >> 8) as u8, color as u8, 255])
                        })
                        .collect();
                }

                // Reserve the exact flat colours before splitting the remaining histogram:
                // otherwise nearby grays in the same cube are averaged and need visible dithering.
                let threshold = MINIMUM_FLAT_RUN.max(self.opaque_pixels / 256);
                let mut preserved: Vec<(u32, i64)> = self
                    .flat_colors
                    .iter()
                    .map(|(&color, &id)| {
                        (
                            color,
                            self.flat_candidates[id].count - self.flat_candidates[id].error,
                        )
                    })
                    .filter(|&(_, observed)| observed >= threshold)
                    .collect();
                preserved.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
                preserved.truncate(MAXIMUM_PRESERVED_COLORS);

                for &(color, observed) in &preserved {
                    let red = i64::from((color >> 16) & 255);
                    let green = i64::from((color >> 8) & 255);
                    let blue = i64::from(color & 255);
                    let index = histogram_index(
                        (red >> (8 - COLOR_BITS)) as usize + 1,
                        (green >> (8 - COLOR_BITS)) as usize + 1,
                        (blue >> (8 - COLOR_BITS)) as usize + 1,
                    );
                    self.weights[index] -= observed;
                    self.red_moments[index] -= red * observed;
                    self.green_moments[index] -= green * observed;
                    self.blue_moments[index] -= blue * observed;
                    if self.weights[index] == 0 {
                        self.distinct_color_count -= 1;
                    }
                }

                let flat_palette: Vec<Rgba<u8>> = preserved
                    .iter()
                    .map(|&(color, _)| {
                        Rgba([(color >> 16) as u8, (color >> 8) as u8, color as u8, 255])
                    })
                    .collect();
                if self.distinct_color_count == 0 {
                    return flat_palette;
                }

                self.calculate_cumulative_moments();
                let target_color_count =
                    (maximum_color_count - flat_palette.len()).min(self.distinct_color_count);
                let mut cubes = vec![ColorCube {
                    red_min: 0,
                    red_max: COLOR_SIDE_LENGTH,
                    green_min: 0,
                    green_max: COLOR_SIDE_LENGTH,
                    blue_min: 0,
                    blue_max: COLOR_SIDE_LENGTH,
                }];
                let mut splits: BinaryHeap<SplitCandidate> = BinaryHeap::new();
                // A cube's optimal split cannot change until that cube is split: cache each result
                // instead of rescanning the others after every entry is added.
                if let Some((first, second, gain)) = self.try_split(&cubes[0]) {
                    splits.push(SplitCandidate {
                        gain,
                        index: 0,
                        first,
                        second,
                    });
                }
                while cubes.len() < target_color_count {
                    let Some(split) = splits.pop() else {
                        break;
                    };
                    cubes[split.index] = split.first;
                    let second_index = cubes.len();
                    cubes.push(split.second);
                    for index in [split.index, second_index] {
                        if let Some((first, second, gain)) = self.try_split(&cubes[index]) {
                            splits.push(SplitCandidate {
                                gain,
                                index,
                                first,
                                second,
                            });
                        }
                    }
                }

                let mut palette = flat_palette;
                for cube in &cubes {
                    let weight = self.volume(*cube, &self.weights);
                    let red = ((self.volume(*cube, &self.red_moments) + weight / 2) / weight)
                        .clamp(0, 255) as u8;
                    let green = ((self.volume(*cube, &self.green_moments) + weight / 2) / weight)
                        .clamp(0, 255) as u8;
                    let blue = ((self.volume(*cube, &self.blue_moments) + weight / 2) / weight)
                        .clamp(0, 255) as u8;
                    palette.push(Rgba([red, green, blue, 255]));
                }
                palette
            }

            /// `CalculateCumulativeMoments`: turn the raw per-cube sums into running sums over the
            /// three axes, in place, so an octant of the grid is one lookup and a subtraction away.
            fn calculate_cumulative_moments(&mut self) {
                let mut area_weights = vec![0_i64; HISTOGRAM_SIDE_LENGTH];
                let mut area_reds = vec![0_i64; HISTOGRAM_SIDE_LENGTH];
                let mut area_greens = vec![0_i64; HISTOGRAM_SIDE_LENGTH];
                let mut area_blues = vec![0_i64; HISTOGRAM_SIDE_LENGTH];

                for red in 1..=COLOR_SIDE_LENGTH {
                    area_weights.fill(0);
                    area_reds.fill(0);
                    area_greens.fill(0);
                    area_blues.fill(0);
                    for green in 1..=COLOR_SIDE_LENGTH {
                        let mut line_weight = 0_i64;
                        let mut line_red = 0_i64;
                        let mut line_green = 0_i64;
                        let mut line_blue = 0_i64;
                        for blue in 1..=COLOR_SIDE_LENGTH {
                            let index = histogram_index(red, green, blue);
                            line_weight += self.weights[index];
                            line_red += self.red_moments[index];
                            line_green += self.green_moments[index];
                            line_blue += self.blue_moments[index];
                            area_weights[blue] += line_weight;
                            area_reds[blue] += line_red;
                            area_greens[blue] += line_green;
                            area_blues[blue] += line_blue;
                            let previous_plane = histogram_index(red - 1, green, blue);
                            self.weights[index] = self.weights[previous_plane] + area_weights[blue];
                            self.red_moments[index] =
                                self.red_moments[previous_plane] + area_reds[blue];
                            self.green_moments[index] =
                                self.green_moments[previous_plane] + area_greens[blue];
                            self.blue_moments[index] =
                                self.blue_moments[previous_plane] + area_blues[blue];
                        }
                    }
                }
            }

            /// `TrySplit`: the best cut of `cube` over the three axes, kept when it lowers the
            /// weighted colour score. A cube with no profitable cut is not splittable.
            fn try_split(&self, cube: &ColorCube) -> Option<(ColorCube, ColorCube, f64)> {
                let total_weight = self.volume(*cube, &self.weights);
                let total_red = self.volume(*cube, &self.red_moments);
                let total_green = self.volume(*cube, &self.green_moments);
                let total_blue = self.volume(*cube, &self.blue_moments);
                let original_score = color_score(total_red, total_green, total_blue, total_weight);

                let mut best_score = f64::NEG_INFINITY;
                let mut best_axis = None;
                let mut best_cut = 0;
                self.evaluate_cuts(
                    *cube,
                    Axis::Red,
                    cube.red_min + 1,
                    cube.red_max,
                    total_weight,
                    total_red,
                    total_green,
                    total_blue,
                    &mut best_score,
                    &mut best_axis,
                    &mut best_cut,
                );
                self.evaluate_cuts(
                    *cube,
                    Axis::Green,
                    cube.green_min + 1,
                    cube.green_max,
                    total_weight,
                    total_red,
                    total_green,
                    total_blue,
                    &mut best_score,
                    &mut best_axis,
                    &mut best_cut,
                );
                self.evaluate_cuts(
                    *cube,
                    Axis::Blue,
                    cube.blue_min + 1,
                    cube.blue_max,
                    total_weight,
                    total_red,
                    total_green,
                    total_blue,
                    &mut best_score,
                    &mut best_axis,
                    &mut best_cut,
                );

                let axis = best_axis?;
                let cut = best_cut;
                let mut first = *cube;
                let mut second = *cube;
                match axis {
                    Axis::Red => {
                        first.red_max = cut;
                        second.red_min = cut;
                    }
                    Axis::Green => {
                        first.green_max = cut;
                        second.green_min = cut;
                    }
                    Axis::Blue => {
                        first.blue_max = cut;
                        second.blue_min = cut;
                    }
                }
                let gain = best_score - original_score;
                (gain > 0.0).then_some((first, second, gain))
            }

            /// `EvaluateCuts`: try every cut of `cube` along `axis`, keeping the one whose halves'
            /// colour scores add up least. Cuts that empty either half do not count.
            #[allow(clippy::too_many_arguments)] // The legacy EvaluateCuts signature, unchanged.
            fn evaluate_cuts(
                &self,
                cube: ColorCube,
                axis: Axis,
                first_cut: usize,
                last_cut: usize,
                total_weight: i64,
                total_red: i64,
                total_green: i64,
                total_blue: i64,
                best_score: &mut f64,
                best_axis: &mut Option<Axis>,
                best_cut: &mut usize,
            ) {
                for cut in first_cut..last_cut {
                    let mut candidate = cube;
                    match axis {
                        Axis::Red => candidate.red_max = cut,
                        Axis::Green => candidate.green_max = cut,
                        Axis::Blue => candidate.blue_max = cut,
                    }

                    let first_weight = self.volume(candidate, &self.weights);
                    let second_weight = total_weight - first_weight;
                    if first_weight == 0 || second_weight == 0 {
                        continue;
                    }

                    let first_red = self.volume(candidate, &self.red_moments);
                    let first_green = self.volume(candidate, &self.green_moments);
                    let first_blue = self.volume(candidate, &self.blue_moments);
                    let score = color_score(first_red, first_green, first_blue, first_weight)
                        + color_score(
                            total_red - first_red,
                            total_green - first_green,
                            total_blue - first_blue,
                            second_weight,
                        );
                    if score > *best_score {
                        *best_score = score;
                        *best_axis = Some(axis);
                        *best_cut = cut;
                    }
                }
            }

            /// `GetVolume`: the cumulative sum of `moments` over `cube`, by inclusion-exclusion.
            fn volume(&self, cube: ColorCube, moments: &[i64]) -> i64 {
                let corner = |red: usize, green: usize, blue: usize| {
                    moments[histogram_index(red, green, blue)]
                };
                corner(cube.red_max, cube.green_max, cube.blue_max)
                    - corner(cube.red_max, cube.green_max, cube.blue_min)
                    - corner(cube.red_max, cube.green_min, cube.blue_max)
                    + corner(cube.red_max, cube.green_min, cube.blue_min)
                    - corner(cube.red_min, cube.green_max, cube.blue_max)
                    + corner(cube.red_min, cube.green_max, cube.blue_min)
                    + corner(cube.red_min, cube.green_min, cube.blue_max)
                    - corner(cube.red_min, cube.green_min, cube.blue_min)
            }
        }

        /// `GetColorScore`: the weighted variance legacy splits on: green four times, blue three,
        /// red two.
        fn color_score(red: i64, green: i64, blue: i64, weight: i64) -> f64 {
            (2.0 * red as f64 * red as f64
                + 4.0 * green as f64 * green as f64
                + 3.0 * blue as f64 * blue as f64)
                / weight as f64
        }

        /// `SplitAxis`, without the `None` case (`Option` covers it).
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Axis {
            Red,
            Green,
            Blue,
        }

        /// A rectangular run of histogram cubes. Bounds are inclusive on the min side and exclusive
        /// on the max side, in 1..=65 as the cumulative lookups need.
        #[derive(Clone, Copy)]
        struct ColorCube {
            red_min: usize,
            red_max: usize,
            green_min: usize,
            green_max: usize,
            blue_min: usize,
            blue_max: usize,
        }

        /// One queued cube split, with the gain that orders it: the largest gain first, ties to the
        /// smaller cube index, matching `PriorityQueue` over `(-gain, index)`.
        struct SplitCandidate {
            gain: f64,
            index: usize,
            first: ColorCube,
            second: ColorCube,
        }

        impl PartialEq for SplitCandidate {
            fn eq(&self, other: &Self) -> bool {
                self.cmp(other) == Ordering::Equal
            }
        }
        impl Eq for SplitCandidate {}
        impl PartialOrd for SplitCandidate {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl Ord for SplitCandidate {
            fn cmp(&self, other: &Self) -> Ordering {
                self.gain
                    .total_cmp(&other.gain)
                    .then_with(|| other.index.cmp(&self.index))
            }
        }

        /// `GifPaletteMapper`: exact-RGB nearest-colour lookup with a bounded cache and a weighted
        /// k-d tree. Histogram precision is only for palette construction; it never rounds the pixels
        /// being mapped.
        struct GifPaletteMapper {
            palette: Vec<Rgba<u8>>,
            rgb: Vec<u32>,
            exact_colors: HashMap<u32, u8>,
            nodes: Vec<ColorNode>,
            root: i32,
            transparent_index: i32,
            cached_colors: Vec<i32>,
            cached_indices: Vec<u8>,
            node_count: usize,
        }

        /// One node of the mapper's k-d tree: a palette colour, the axis it splits on, and the two
        /// subtrees.
        struct ColorNode {
            red: i32,
            green: i32,
            blue: i32,
            index: u8,
            axis: usize,
            left: i32,
            right: i32,
        }

        impl GifPaletteMapper {
            /// The palette is the built colours plus, when anything is transparent, one transparent
            /// entry appended at the end.
            fn new(colors: &[Rgba<u8>], transparency: bool) -> Self {
                let transparent_index = if transparency {
                    colors.len() as i32
                } else {
                    -1
                };
                let mut palette = colors.to_vec();
                if transparency {
                    palette.push(Rgba([0, 0, 0, 0])); // Color.Transparent.
                }
                let rgb: Vec<u32> = colors
                    .iter()
                    .map(|color| {
                        (0xFF00_0000)
                            | (u32::from(color.0[0]) << 16)
                            | (u32::from(color.0[1]) << 8)
                            | u32::from(color.0[2])
                    })
                    .collect();
                let mut exact_colors = HashMap::with_capacity(colors.len());
                for (index, &color) in rgb.iter().enumerate() {
                    exact_colors
                        .entry(color & 0x00FF_FFFF)
                        .or_insert(index as u8); // TryAdd.
                }
                let mut mapper = Self {
                    palette,
                    rgb,
                    exact_colors,
                    nodes: (0..colors.len())
                        .map(|_| ColorNode {
                            red: 0,
                            green: 0,
                            blue: 0,
                            index: 0,
                            axis: 0,
                            left: -1,
                            right: -1,
                        })
                        .collect(),
                    root: -1,
                    transparent_index,
                    cached_colors: vec![-1; 1 << 20],
                    cached_indices: vec![0; 1 << 20],
                    node_count: 0,
                };
                // 256 colours have the indexes 0 to 255: the count itself does not fit a byte.
                let mut order: Vec<u8> = (0..colors.len()).map(|index| index as u8).collect();
                let order_len = order.len();
                let root = mapper.build_tree(&mut order, 0, order_len);
                mapper.root = root;
                mapper
            }

            /// `BuildTree`: split `order[start..start + count]` on its widest weighted axis, keep
            /// the middle colour as the node, and recurse. .NET's `Array.Sort` leaves equal keys
            /// unspecified; this port breaks ties by palette order, so the tree is deterministic.
            fn build_tree(&mut self, order: &mut [u8], start: usize, count: usize) -> i32 {
                if count == 0 {
                    return -1;
                }

                let mut min_red = 255_u8;
                let mut min_green = 255;
                let mut min_blue = 255;
                let mut max_red = 0_u8;
                let mut max_green = 0;
                let mut max_blue = 0;
                for &index in &order[start..start + count] {
                    let color = self.palette[usize::from(index)];
                    min_red = min_red.min(color.0[0]);
                    max_red = max_red.max(color.0[0]);
                    min_green = min_green.min(color.0[1]);
                    max_green = max_green.max(color.0[1]);
                    min_blue = min_blue.min(color.0[2]);
                    max_blue = max_blue.max(color.0[2]);
                }
                let red_range = i32::from(max_red - min_red);
                let green_range = i32::from(max_green - min_green);
                let blue_range = i32::from(max_blue - min_blue);
                let red_score = 2 * red_range * red_range;
                let green_score = 4 * green_range * green_range;
                let blue_score = 3 * blue_range * blue_range;
                let axis = if green_score > red_score { 1 } else { 0 };
                let axis = if blue_score > red_score.max(green_score) {
                    2
                } else {
                    axis
                };

                {
                    let palette = &self.palette;
                    order[start..start + count].sort_by(|&left, &right| {
                        let (first, second) =
                            (palette[usize::from(left)], palette[usize::from(right)]);
                        let channel = match axis {
                            0 => first.0[0].cmp(&second.0[0]),
                            1 => first.0[1].cmp(&second.0[1]),
                            _ => first.0[2].cmp(&second.0[2]),
                        };
                        channel.then(left.cmp(&right))
                    });
                }

                let middle = start + count / 2;
                let palette_index = order[middle];
                let selected = self.palette[usize::from(palette_index)];
                let node = self.node_count;
                self.node_count += 1;
                let left = self.build_tree(order, start, middle - start);
                let right = self.build_tree(order, middle + 1, start + count - middle - 1);
                self.nodes[node] = ColorNode {
                    red: i32::from(selected.0[0]),
                    green: i32::from(selected.0[1]),
                    blue: i32::from(selected.0[2]),
                    index: palette_index,
                    axis,
                    left,
                    right,
                };
                node as i32
            }

            /// `Nearest`: the closest palette colour in the weighted distance, through a 2^20-slot
            /// cache keyed by the multiplicative hash of the colour.
            fn nearest(&mut self, red: i32, green: i32, blue: i32) -> u8 {
                let color = (red << 16) | (green << 8) | blue;
                let slot = ((color as u32).wrapping_mul(2654435761) >> 12) as usize;
                if self.cached_colors[slot] == color {
                    return self.cached_indices[slot];
                }

                let mut best_distance = i32::MAX;
                let mut best_index = 0;
                self.search(
                    self.root,
                    red,
                    green,
                    blue,
                    &mut best_distance,
                    &mut best_index,
                );
                self.cached_colors[slot] = color;
                self.cached_indices[slot] = best_index;
                best_index
            }

            /// `Search`: descend the near side first, take the node when it is closer, and cross to
            /// the far side only when the axis distance could still beat the best. Stops at an exact
            /// match.
            fn search(
                &self,
                position: i32,
                red: i32,
                green: i32,
                blue: i32,
                best_distance: &mut i32,
                best_index: &mut u8,
            ) {
                if position < 0 || *best_distance == 0 {
                    return;
                }
                let node = &self.nodes[position as usize];
                let red_delta = red - node.red;
                let green_delta = green - node.green;
                let blue_delta = blue - node.blue;
                let distance = 2 * red_delta * red_delta
                    + 4 * green_delta * green_delta
                    + 3 * blue_delta * blue_delta;
                if distance < *best_distance {
                    *best_distance = distance;
                    *best_index = node.index;
                }
                let delta = match node.axis {
                    0 => red_delta,
                    1 => green_delta,
                    _ => blue_delta,
                };
                let (near, far) = if delta <= 0 {
                    (node.left, node.right)
                } else {
                    (node.right, node.left)
                };
                self.search(near, red, green, blue, best_distance, best_index);
                let weight = match node.axis {
                    0 => 2,
                    1 => 4,
                    _ => 3,
                };
                if weight * delta * delta < *best_distance {
                    self.search(far, red, green, blue, best_distance, best_index);
                }
            }

            /// `Quantize`: map every pixel, transparent ones to the transparent index, exact palette
            /// colours straight to their index (never letting dithering error touch them), everything
            /// else to the nearest colour after adding the diffused error, then spread the new error
            /// with Sierra Lite: half to the right, a quarter below-left, a quarter below.
            fn quantize(&mut self, source: &RgbaImage) -> Result<IndexedGifImage> {
                let width = source.width() as usize;
                let height = source.height() as usize;
                let mut indices = vec![0_u8; width * height];
                let mut current = vec![0_i32; (width + 2) * 3];
                let mut below = vec![0_i32; (width + 2) * 3];

                for y in 0..height {
                    let row = y * width;
                    for x in 0..width {
                        let pixel = source.get_pixel(x as u32, y as u32);
                        if pixel.0[3] < 128 {
                            if self.transparent_index < 0 {
                                bail!(
                                    "transparent pixels cannot map into a palette without a transparent colour"
                                );
                            }
                            indices[row + x] = self.transparent_index as u8;
                            continue;
                        }

                        // Never let error from a neighbouring gradient dither a colour the palette
                        // can already reproduce exactly, such as a flat window background.
                        let original_color = (i32::from(pixel.0[0]) << 16)
                            | (i32::from(pixel.0[1]) << 8)
                            | i32::from(pixel.0[2]);
                        if let Some(&exact) = self.exact_colors.get(&(original_color as u32)) {
                            indices[row + x] = exact;
                            continue;
                        }

                        let error = (x + 1) * 3;
                        let red =
                            (i32::from(pixel.0[0]) + ((current[error] + 2) >> 2)).clamp(0, 255);
                        let green =
                            (i32::from(pixel.0[1]) + ((current[error + 1] + 2) >> 2)).clamp(0, 255);
                        let blue =
                            (i32::from(pixel.0[2]) + ((current[error + 2] + 2) >> 2)).clamp(0, 255);
                        let index = self.nearest(red, green, blue);
                        indices[row + x] = index;
                        let color = self.rgb[usize::from(index)];
                        let red_error = red - ((color >> 16) & 255) as i32;
                        let green_error = green - ((color >> 8) & 255) as i32;
                        let blue_error = blue - (color & 255) as i32;
                        // Diffuse(current, below, offset, error): right, below-left, below.
                        current[error + 3] += red_error * 2;
                        below[error - 3] += red_error;
                        below[error] += red_error;
                        current[error + 4] += green_error * 2;
                        below[error - 2] += green_error;
                        below[error + 1] += green_error;
                        current[error + 5] += blue_error * 2;
                        below[error - 1] += blue_error;
                        below[error + 2] += blue_error;
                    }
                    // Swap the rows and clear the one that becomes the next one's below-row.
                    std::mem::swap(&mut current, &mut below);
                    below.fill(0);
                }

                IndexedGifImage::new(
                    source.width(),
                    source.height(),
                    indices,
                    self.palette.clone(),
                )
            }
        }
    }

    /// `SkiaOctreeQuantizer` and its `Octree`: two passes, the first adding every pixel's colour to
    /// the tree, the palette then reduced to the deepest reducible nodes until it fits, and the second
    /// mapping each pixel down its path to the leaf that holds it.
    mod octree {
        use super::*;
        use std::collections::VecDeque;

        /// `SkiaOctreeQuantizer.Quantize` with `max_colors` and `max_color_bits` (legacy's calls are
        /// `(255, 4)` and `(15, 4)`): the palette has `max_colors - 1` octree colours, black padding,
        /// and a transparent entry at index `max_colors` for the pixels with no alpha at all.
        pub(super) fn quantize(
            source: &RgbaImage,
            max_colors: usize,
            max_color_bits: u32,
        ) -> Result<IndexedGifImage> {
            let mut octree = Octree::new(max_color_bits);
            for pixel in source.pixels() {
                octree.add_color(pixel);
            }

            let mut palette = vec![Rgba([0, 0, 0, 255]); 256]; // Enumerable.Repeat(Color.Black, 256).
            let colors = octree.palletize(max_colors - 1);
            for (index, &color) in colors.iter().enumerate() {
                palette[index] = color;
            }
            palette[max_colors] = Rgba([0, 0, 0, 0]);

            let mut pixels = Vec::with_capacity(source.width() as usize * source.height() as usize);
            for pixel in source.pixels() {
                // `QuantizePixel`: only a pixel with no alpha at all takes the transparent entry.
                pixels.push(if pixel.0[3] > 0 {
                    octree.get_palette_index(pixel)? as u8
                } else {
                    max_colors as u8
                });
            }
            IndexedGifImage::new(source.width(), source.height(), pixels, palette)
        }

        /// One node of the octree: either a leaf holding a colour sum, or a parent of up to eight
        /// children indexed by the sign bits of red, green and blue at its level.
        struct OctreeNode {
            leaf: bool,
            pixel_count: i64,
            red: i64,
            green: i64,
            blue: i64,
            palette_index: usize,
            children: [Option<usize>; 8],
        }

        /// The octree, with the reducible-node lists per level that `Reduce` draws from.
        struct Octree {
            nodes: Vec<OctreeNode>,
            reducible: [VecDeque<usize>; 9],
            leaf_count: i64,
            max_color_bits: u32,
            previous_color: u32,
            previous_node: Option<usize>,
        }

        impl Octree {
            /// The C# constructor allows 1 to 8 significant bits, but its mask arithmetic only works
            /// to 6 (a non-leaf at level 6 would shift by a negative amount); legacy only ever calls
            /// it with 4, and this port keeps the same working range.
            fn new(max_color_bits: u32) -> Self {
                assert!(
                    (1..=6).contains(&max_color_bits),
                    "maxColorBits must be between 1 and 6"
                );
                let mut octree = Self {
                    nodes: Vec::new(),
                    reducible: Default::default(),
                    leaf_count: 0,
                    max_color_bits,
                    previous_color: 0,
                    previous_node: None,
                };
                octree.create_node(0); // The root, level 0.
                octree
            }

            /// `AddColor`: add the pixel's colour, reusing the last node when the colour repeats.
            fn add_color(&mut self, pixel: &Rgba<u8>) {
                let argb = (u32::from(pixel.0[3]) << 24)
                    | (u32::from(pixel.0[0]) << 16)
                    | (u32::from(pixel.0[1]) << 8)
                    | u32::from(pixel.0[2]);
                if argb == self.previous_color {
                    if let Some(node) = self.previous_node {
                        self.increment(node, pixel);
                    } else {
                        self.add_color_at(0, pixel, 0);
                    }
                } else {
                    self.previous_color = argb;
                    self.add_color_at(0, pixel, 0);
                }
            }

            /// The root's `AddColor`: descend to the leaf for this colour, creating children as
            /// needed, and track the leaf for the repeat shortcut.
            fn add_color_at(&mut self, node_index: usize, pixel: &Rgba<u8>, level: u32) {
                if self.nodes[node_index].leaf {
                    self.increment(node_index, pixel);
                    self.previous_node = Some(node_index);
                    return;
                }

                // The child index is the level's three sign bits, blue highest.
                let mask = 0x80u32 >> level;
                let shift = 7 - level;
                let index = ((u32::from(pixel.0[0]) & mask) >> (shift - 2))
                    | ((u32::from(pixel.0[1]) & mask) >> (shift - 1))
                    | ((u32::from(pixel.0[2]) & mask) >> shift);
                let child = match self.nodes[node_index].children[index as usize] {
                    Some(child) => child,
                    None => {
                        let child = self.create_node(level + 1);
                        self.nodes[node_index].children[index as usize] = Some(child);
                        child
                    }
                };
                self.add_color_at(child, pixel, level + 1);
            }

            /// `OctreeNode.Increment`.
            fn increment(&mut self, node_index: usize, pixel: &Rgba<u8>) {
                let node = &mut self.nodes[node_index];
                node.pixel_count += 1;
                node.red += i64::from(pixel.0[0]);
                node.green += i64::from(pixel.0[1]);
                node.blue += i64::from(pixel.0[2]);
            }

            /// The node constructor: a leaf at the maximum depth, otherwise a new entry at the front
            /// of its level's reducible list.
            fn create_node(&mut self, level: u32) -> usize {
                let leaf = level == self.max_color_bits;
                let index = self.nodes.len();
                self.nodes.push(OctreeNode {
                    leaf,
                    pixel_count: 0,
                    red: 0,
                    green: 0,
                    blue: 0,
                    palette_index: 0,
                    children: [None; 8],
                });
                if leaf {
                    self.leaf_count += 1;
                } else {
                    self.reducible[level as usize].push_front(index);
                }
                index
            }

            /// `Reduce`: merge the most recently added reducible node at the deepest level that has
            /// one into a single leaf, and forget the repeat shortcut, since the tree just changed.
            fn reduce(&mut self) {
                let mut level = self.max_color_bits - 1;
                while level > 0 && self.reducible[level as usize].is_empty() {
                    level -= 1;
                }
                let node_index = self.reducible[level as usize]
                    .pop_front()
                    .expect("a reducible node exists while the leaf count exceeds the target");

                let children: Vec<usize> = self.nodes[node_index]
                    .children
                    .iter()
                    .flatten()
                    .copied()
                    .collect();
                let mut red = 0_i64;
                let mut green = 0_i64;
                let mut blue = 0_i64;
                let mut pixel_count = 0_i64;
                for child in &children {
                    let node = &self.nodes[*child];
                    red += node.red;
                    green += node.green;
                    blue += node.blue;
                    pixel_count += node.pixel_count;
                }
                let node = &mut self.nodes[node_index];
                node.red = red;
                node.green = green;
                node.blue = blue;
                node.pixel_count = pixel_count;
                node.children = [None; 8];
                node.leaf = true;
                self.leaf_count -= children.len() as i64 - 1;
                self.previous_node = None;
            }

            /// `Palletize`: reduce the tree to `color_count` leaves, then walk it depth-first,
            /// assigning palette indices in traversal order and taking each leaf's average colour.
            fn palletize(&mut self, color_count: usize) -> Vec<Rgba<u8>> {
                while self.leaf_count > color_count as i64 {
                    self.reduce();
                }
                let mut palette = Vec::with_capacity(self.leaf_count.max(0) as usize);
                self.construct_palette(0, &mut palette);
                palette
            }

            /// `ConstructPalette` from the root.
            fn construct_palette(&mut self, node_index: usize, palette: &mut Vec<Rgba<u8>>) {
                if self.nodes[node_index].leaf {
                    self.nodes[node_index].palette_index = palette.len();
                    let node = &self.nodes[node_index];
                    palette.push(Rgba([
                        (node.red / node.pixel_count) as u8,
                        (node.green / node.pixel_count) as u8,
                        (node.blue / node.pixel_count) as u8,
                        255,
                    ]));
                    return;
                }
                let children = self.nodes[node_index].children; // Copy: no borrow held over the recursion.
                for child in children.iter().flatten() {
                    self.construct_palette(*child, palette);
                }
            }

            /// `GetPaletteIndex`: walk the colour's path; every added colour finds a leaf, because
            /// reducing a node only ever turns it into one.
            fn get_palette_index(&self, pixel: &Rgba<u8>) -> Result<usize> {
                let mut node_index = 0;
                let mut level = 0;
                loop {
                    let node = &self.nodes[node_index];
                    if node.leaf {
                        return Ok(node.palette_index);
                    }
                    let mask = 0x80u32 >> level;
                    let shift = 7 - level;
                    let index = ((u32::from(pixel.0[0]) & mask) >> (shift - 2))
                        | ((u32::from(pixel.0[1]) & mask) >> (shift - 1))
                        | ((u32::from(pixel.0[2]) & mask) >> shift);
                    match node.children[index as usize] {
                        Some(child) => {
                            node_index = child;
                            level += 1;
                        }
                        None => bail!("the colour was not added to the octree"),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{solid, temp_folder};
    use image::{ColorType, GenericImageView};
    use std::collections::HashSet;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
    const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
    const TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);

    fn options(format: ImageConverterOutputFormat) -> ConvertOptions {
        ConvertOptions {
            format,
            ..ConvertOptions::default()
        }
    }

    fn gif_options(quality: GifQuality) -> ConvertOptions {
        ConvertOptions {
            format: ImageConverterOutputFormat::Gif,
            gif_quality: quality,
            ..ConvertOptions::default()
        }
    }

    fn encode_to_cursor(image: &RgbaImage, options: &ConvertOptions) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        encode(image, &mut bytes, options).expect("encode");
        bytes.into_inner()
    }

    #[test]
    fn formats_and_options_resolve_from_combo_indices() {
        for (format, index) in [
            (ImageConverterOutputFormat::Png, 0),
            (ImageConverterOutputFormat::Jpeg, 1),
            (ImageConverterOutputFormat::Webp, 2),
            (ImageConverterOutputFormat::Gif, 3),
            (ImageConverterOutputFormat::Bmp, 4),
        ] {
            assert_eq!(ImageConverterOutputFormat::from_index(index), format);
            assert_eq!(format.index(), index);
        }
        // Out-of-range selections clamp, like Math.Clamp in the view model.
        assert_eq!(
            ImageConverterOutputFormat::from_index(-1),
            ImageConverterOutputFormat::Png
        );
        assert_eq!(
            ImageConverterOutputFormat::from_index(99),
            ImageConverterOutputFormat::Bmp
        );
        assert_eq!(
            ImageConverterOutputFormat::default(),
            ImageConverterOutputFormat::Png
        );
        // GetFileExtension.
        assert_eq!(ImageConverterOutputFormat::Png.extension(), "png");
        assert_eq!(ImageConverterOutputFormat::Jpeg.extension(), "jpg");
        assert_eq!(ImageConverterOutputFormat::Webp.extension(), "webp");
        assert_eq!(ImageConverterOutputFormat::Gif.extension(), "gif");
        assert_eq!(ImageConverterOutputFormat::Bmp.extension(), "bmp");

        // GifQualities = Enum.GetValues<GIFQuality>() in declaration order, Adaptive preselected.
        for (quality, index) in [
            (GifQuality::Default, 0),
            (GifQuality::Bit8, 1),
            (GifQuality::Bit4, 2),
            (GifQuality::Grayscale, 3),
            (GifQuality::Adaptive, 4),
        ] {
            assert_eq!(GifQuality::from_index(index), quality);
            assert_eq!(quality.index(), index);
        }
        assert_eq!(GifQuality::from_index(-5), GifQuality::Default);
        assert_eq!(GifQuality::from_index(50), GifQuality::Adaptive);
        assert_eq!(GifQuality::default(), GifQuality::Adaptive);

        // PngBitDepths = [Automatic, Bit32, Bit24]; the window cannot select legacy's Default.
        for (depth, index) in [
            (PngBitDepth::Automatic, 0),
            (PngBitDepth::Bit32, 1),
            (PngBitDepth::Bit24, 2),
        ] {
            assert_eq!(PngBitDepth::from_index(index), depth);
            assert_eq!(depth.index(), index);
        }
        assert_eq!(PngBitDepth::from_index(7), PngBitDepth::Bit24);
        assert_eq!(PngBitDepth::default(), PngBitDepth::Automatic);

        for (depth, index) in [
            (BmpBitDepth::Automatic, 0),
            (BmpBitDepth::Bit32, 1),
            (BmpBitDepth::Bit24, 2),
        ] {
            assert_eq!(BmpBitDepth::from_index(index), depth);
            assert_eq!(depth.index(), index);
        }
        assert_eq!(BmpBitDepth::default(), BmpBitDepth::Bit24); // SelectedBmpBitDepthIndex.

        for (filter, index) in [
            (PngFilter::AllFilters, 0),
            (PngFilter::None, 1),
            (PngFilter::Sub, 2),
            (PngFilter::Up, 3),
            (PngFilter::Avg, 4),
            (PngFilter::Paeth, 5),
        ] {
            assert_eq!(PngFilter::from_index(index), filter);
            assert_eq!(filter.index(), index);
        }
        assert_eq!(PngFilter::default(), PngFilter::AllFilters);

        for (subsampling, index) in [
            (JpegSubsampling::Downsample420, 0),
            (JpegSubsampling::Downsample422, 1),
            (JpegSubsampling::Downsample444, 2),
        ] {
            assert_eq!(JpegSubsampling::from_index(index), subsampling);
            assert_eq!(subsampling.index(), index);
        }
        assert_eq!(JpegSubsampling::default(), JpegSubsampling::Downsample420);

        // The view model's starting state, field by field.
        assert_eq!(
            ConvertOptions::default(),
            ConvertOptions {
                format: ImageConverterOutputFormat::Png,
                quality: 90,
                webp_lossless: false,
                webp_compression_effort: 75,
                png_filter: PngFilter::AllFilters,
                png_compression_level: 1,
                png_bit_depth: PngBitDepth::Automatic,
                bmp_bit_depth: BmpBitDepth::Bit24,
                jpeg_subsampling: JpegSubsampling::Downsample420,
                gif_quality: GifQuality::Adaptive,
                background_color: WHITE,
            }
        );
    }

    #[test]
    fn build_output_path_forces_the_format_extension() {
        // The default template: the extension is added.
        let path = build_output_path(
            Path::new("out"),
            DEFAULT_OUTPUT_FILE_NAME,
            "photo",
            ImageConverterOutputFormat::Jpeg,
        );
        assert_eq!(path.parent(), Some(Path::new("out")));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("photo_converted.jpg")
        );

        // The template's own extension is replaced.
        let path = build_output_path(
            Path::new("out"),
            "$filename.png",
            "photo",
            ImageConverterOutputFormat::Gif,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("photo.gif")
        );

        // Path.ChangeExtension semantics: only the part after the last dot goes, so a dotted source
        // name writes my.png from the default template, as legacy does.
        let path = build_output_path(
            Path::new("out"),
            DEFAULT_OUTPUT_FILE_NAME,
            "my.photo",
            ImageConverterOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("my.png")
        );

        // A source that is only an extension (the .gitignore case) fills the token with an empty
        // stem; an empty name leaves the folder itself, and the extension lands on it, as
        // Path.Combine and Path.ChangeExtension do in legacy.
        let path = build_output_path(
            Path::new("out"),
            DEFAULT_OUTPUT_FILE_NAME,
            "",
            ImageConverterOutputFormat::Webp,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("_converted.webp")
        );
        let path = build_output_path(
            Path::new("out"),
            "$filename",
            "",
            ImageConverterOutputFormat::Bmp,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("out.bmp")
        );

        // ChangeExtension cuts at the last dot even when it is the name's first character: a hidden
        // source name or a template that is only an extension is replaced whole, not appended to.
        let path = build_output_path(
            Path::new("out"),
            "$filename.png",
            "",
            ImageConverterOutputFormat::Jpeg,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(".jpg")
        );
        let path = build_output_path(
            Path::new("out"),
            ".jpg",
            "photo",
            ImageConverterOutputFormat::Png,
        );
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(".png")
        );
    }

    #[test]
    fn can_convert_needs_images_folder_and_name() {
        let folder = temp_folder("image-converter", "can-convert");
        assert!(can_convert(true, &folder, DEFAULT_OUTPUT_FILE_NAME));
        assert!(!can_convert(false, &folder, DEFAULT_OUTPUT_FILE_NAME));
        assert!(!can_convert(true, &folder, "  "));
        assert!(!can_convert(
            true,
            Path::new("/does-not-exist"),
            DEFAULT_OUTPUT_FILE_NAME
        ));
    }

    #[test]
    fn create_preview_encodes_the_capped_size_and_reports_source_dimensions() {
        let folder = temp_folder("image-converter", "preview");
        let source_path = folder.join("big.png");
        solid(3200, 2000, RED)
            .save(&source_path)
            .expect("save the source image");

        let preview =
            create_preview(&source_path, &options(ImageConverterOutputFormat::Png)).unwrap();
        assert_eq!((preview.width, preview.height), (3200, 2000)); // The source's size.
        let decoded = image::load_from_memory(&preview.data).unwrap();
        assert_eq!(decoded.dimensions(), (1600, 1000)); // The capped size.
        assert_eq!(decoded.to_rgba8().get_pixel(800, 500), &RED);
    }

    #[test]
    fn create_preview_at_one_to_one_copies_exactly() {
        // A preview the size of its source is a copy: Catmull-Rom passes through the pixels, and PNG
        // keeps them, so every pixel comes back as it went in. Semi-transparent pixels survive the
        // premultiply-and-back round trip exactly; a colour hidden under zero alpha does not, so the
        // faint pixels here keep a mid alpha.
        let folder = temp_folder("image-converter", "preview-copy");
        let mut source = RgbaImage::new(8, 8);
        for y in 0..8u32 {
            for x in 0..8u32 {
                let alpha = if (x + y) % 2 == 0 { 255 } else { 127 };
                source.put_pixel(x, y, Rgba([(x * 30) as u8, (y * 30) as u8, 128, alpha]));
            }
        }
        source
            .save(folder.join("small.png"))
            .expect("save the source");

        let preview = create_preview(
            &folder.join("small.png"),
            &options(ImageConverterOutputFormat::Png),
        )
        .unwrap();
        let decoded = image::load_from_memory(&preview.data).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (8, 8));
        for y in 0..8u32 {
            for x in 0..8u32 {
                assert_eq!(
                    decoded.get_pixel(x, y),
                    source.get_pixel(x, y),
                    "at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn create_preview_of_an_undecodable_file_is_empty() {
        let folder = temp_folder("image-converter", "preview-broken");
        let broken = folder.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();

        let preview = create_preview(&broken, &options(ImageConverterOutputFormat::Png)).unwrap();
        assert!(preview.data.is_empty());
        assert_eq!((preview.width, preview.height), (0, 0));
    }

    #[test]
    fn convert_images_writes_the_pattern_into_the_same_folder() {
        let folder = temp_folder("image-converter", "convert");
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

        let outputs = convert_images(
            [&first, &missing, &broken, &second],
            &ConvertOptions::default(), // The view model's default: PNG, Automatic bit depth.
            default_output_folder(&first), // AddFiles' rule: output lands in the sources' folder.
            DEFAULT_OUTPUT_FILE_NAME,
        )
        .unwrap();

        // The missing and undecodable files are skipped; the rest convert in order.
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].parent(), Some(folder.as_path()));
        assert_eq!(outputs[1].parent(), Some(folder.as_path()));
        assert_eq!(
            outputs[0].file_name().and_then(|name| name.to_str()),
            Some("alpha_converted.png")
        );
        assert_eq!(
            outputs[1].file_name().and_then(|name| name.to_str()),
            Some("beta_converted.png")
        );

        let saved = image::open(&outputs[0]).unwrap();
        assert_eq!(saved.dimensions(), (60, 30));
        assert_eq!(saved.to_rgba8().get_pixel(0, 0), &RED);
        // Automatic keeps a PNG opaque only when the image is; a solid red is opaque, so the file
        // has no alpha channel, as Skia's opaque PNG output does.
        assert_eq!(saved.color(), ColorType::Rgb8);
    }

    #[test]
    fn convert_images_overwrites_an_existing_output() {
        // Legacy opens the output with FileMode.Create, so an existing file is replaced, never given
        // a unique name.
        let folder = temp_folder("image-converter", "overwrite");
        let source = folder.join("alpha.png");
        solid(4, 4, RED)
            .save(&source)
            .expect("save the source image");
        let output = folder.join("alpha_converted.png");
        fs::write(&output, b"junk that is not a PNG").unwrap();

        let outputs = convert_images(
            [&source],
            &ConvertOptions::default(),
            &folder,
            DEFAULT_OUTPUT_FILE_NAME,
        )
        .unwrap();

        assert_eq!(outputs, vec![output.clone()]);
        assert_eq!(image::open(&output).unwrap().dimensions(), (4, 4));
    }

    #[test]
    fn convert_images_stops_at_the_first_error() {
        // A GIF of more than 65535 pixels across cannot be written, as ValidateGifSize refuses it;
        // the batch stops there, with the files before it written and the ones after it untouched,
        // and no empty output left behind for the failing image, because legacy encodes to memory
        // before opening the file.
        let folder = temp_folder("image-converter", "first-error");
        let good = folder.join("a.png");
        solid(2, 2, RED).save(&good).expect("save the source image");
        let wide = folder.join("wide.png");
        solid(65_536, 1, BLUE)
            .save(&wide)
            .expect("save the wide source");
        let after = folder.join("b.png");
        solid(2, 2, GREEN)
            .save(&after)
            .expect("save the source image");

        let error = convert_images(
            [&good, &wide, &after],
            &gif_options(GifQuality::Adaptive),
            &folder,
            DEFAULT_OUTPUT_FILE_NAME,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("65535"), "{error}");

        assert!(folder.join("a_converted.gif").is_file());
        assert!(!folder.join("wide_converted.gif").exists()); // No empty file.
        assert!(!folder.join("b_converted.gif").exists()); // Never reached.
    }

    #[test]
    fn save_writes_png_bit_depths() {
        let folder = temp_folder("image-converter", "png-depths");
        // A fit-like image with transparent margins, as the resizer's output would have.
        let mut source = RgbaImage::new(2, 2);
        source.put_pixel(0, 0, TRANSPARENT);
        source.put_pixel(1, 0, TRANSPARENT);
        source.put_pixel(0, 1, RED);
        source.put_pixel(1, 1, RED);

        // Automatic: the image is transparent, so alpha is kept.
        let path = folder.join("automatic.png");
        save(&source, &path, &options(ImageConverterOutputFormat::Png)).unwrap();
        let saved = image::open(&path).unwrap();
        assert_eq!(saved.color(), ColorType::Rgba8);
        assert_eq!(saved.to_rgba8().get_pixel(0, 0), &TRANSPARENT);
        assert_eq!(saved.to_rgba8().get_pixel(1, 1), &RED);

        // Automatic over an opaque image: no alpha channel, as Skia's opaque PNG output.
        let path = folder.join("automatic-opaque.png");
        save(
            &solid(2, 2, RED),
            &path,
            &options(ImageConverterOutputFormat::Png),
        )
        .unwrap();
        assert_eq!(image::open(&path).unwrap().color(), ColorType::Rgb8);

        // Bit32: alpha is always kept, even when the image is opaque.
        let path = folder.join("bit32.png");
        let mut settings = options(ImageConverterOutputFormat::Png);
        settings.png_bit_depth = PngBitDepth::Bit32;
        save(&solid(2, 2, RED), &path, &settings).unwrap();
        assert_eq!(image::open(&path).unwrap().color(), ColorType::Rgba8);

        // Bit24: flattened onto the background, no alpha channel.
        let path = folder.join("bit24.png");
        settings.png_bit_depth = PngBitDepth::Bit24;
        save(&source, &path, &settings).unwrap();
        let saved = image::open(&path).unwrap();
        assert_eq!(saved.color(), ColorType::Rgb8);
        // Half-transparent blue over white flattens to (127, 127, 255), as the integer composite
        // gives in the resizer's tests for the same helper.
        let mut semi = RgbaImage::new(2, 2);
        semi.put_pixel(0, 0, Rgba([0, 0, 255, 128]));
        let path = folder.join("bit24-semi.png");
        save(&semi, &path, &settings).unwrap();
        assert_eq!(
            image::open(&path).unwrap().to_rgb8().get_pixel(0, 0),
            &image::Rgb([127, 127, 255])
        );

        // Legacy's Default depth, unreachable from the window: pixels as they come.
        let path = folder.join("default.png");
        settings.png_bit_depth = PngBitDepth::Default;
        save(&source, &path, &settings).unwrap();
        assert_eq!(image::open(&path).unwrap().color(), ColorType::Rgba8);
        assert_eq!(
            image::open(&path).unwrap().to_rgba8().get_pixel(0, 0),
            &TRANSPARENT
        );
    }

    /// The chunk types of a PNG file, in order.
    fn png_chunk_types(bytes: &[u8]) -> Vec<String> {
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let mut types = Vec::new();
        let mut at = 8;
        while at + 8 <= bytes.len() {
            let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            types.push(String::from_utf8_lossy(&bytes[at + 4..at + 8]).into_owned());
            at += 12 + len;
        }
        types
    }

    /// `PNGStripColorSpaceInformation` (#1765) strips gAMA, cHRM, sRGB and iCCP from Skia's PNG. Our encoder never
    /// writes them, at any bit depth, filter or level, so the setting has nothing to strip. C#'s task images carry no
    /// colour space either (`SkiaImageHelpers.CreateBitmap`, also under `Decode`), so neither does its PNG.
    #[test]
    fn png_output_has_no_colour_space_chunks() {
        let mut transparent = solid(3, 2, RED);
        transparent.put_pixel(0, 0, TRANSPARENT);
        for image in [solid(3, 2, RED), transparent] {
            for depth in [PngBitDepth::Default, PngBitDepth::Automatic, PngBitDepth::Bit32, PngBitDepth::Bit24] {
                for filter in (0..6).map(PngFilter::from_index) {
                    for level in [0, 1, 9] {
                        let mut settings = options(ImageConverterOutputFormat::Png);
                        settings.png_bit_depth = depth;
                        settings.png_filter = filter;
                        settings.png_compression_level = level;
                        let types = png_chunk_types(&encode_to_vec(&image, &settings).unwrap());
                        assert_eq!(types.first().map(String::as_str), Some("IHDR"));
                        assert_eq!(types.last().map(String::as_str), Some("IEND"));
                        for chunk in ["gAMA", "cHRM", "sRGB", "iCCP"] {
                            assert!(!types.iter().any(|t| t == chunk), "{depth:?} {filter:?} level {level} wrote {chunk}: {types:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn save_accepts_every_png_filter_and_level() {
        let folder = temp_folder("image-converter", "png-filters");
        let image = solid(20, 10, RED);
        for filter in [
            PngFilter::AllFilters,
            PngFilter::None,
            PngFilter::Sub,
            PngFilter::Up,
            PngFilter::Avg,
            PngFilter::Paeth,
        ] {
            for level in [0_u8, 1, 6, 9, 10] {
                let mut settings = options(ImageConverterOutputFormat::Png);
                settings.png_filter = filter;
                // Math.Clamp(level, 0, 9): 10 becomes 9.
                settings.png_compression_level = level;
                let path = folder.join(format!("{filter:?}-{level}.png"));
                save(&image, &path, &settings).unwrap();
                assert_eq!(
                    image::open(&path).unwrap().to_rgba8().get_pixel(0, 0),
                    &RED,
                    "filter {filter:?} level {level}"
                );
            }
        }
    }

    #[test]
    fn the_jpeg_writer_flattens_as_flatten_background_does() {
        for background in [Rgba([255, 255, 255, 255]), Rgba([30, 60, 90, 255]), Rgba([0, 0, 0, 7])] {
            let mut image = RgbaImage::new(256, 256);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = Rgba([x as u8, (x as u8).wrapping_mul(7), 255 - x as u8, y as u8]);
            }
            let flattened = flatten_background(&image, background);
            let rgb = [background.0[0], background.0[1], background.0[2]];
            for (source, expected) in image.pixels().zip(flattened.pixels()) {
                assert_eq!(jpeg::over(source.0, rgb), [expected.0[0], expected.0[1], expected.0[2]], "{source:?} over {background:?}");
            }
        }
    }

    #[test]
    fn save_writes_jpeg_flattened_onto_the_background() {
        let folder = temp_folder("image-converter", "jpeg");
        // Transparent margins, so the flatten is visible: a 2x2 with red in the bottom row.
        let mut source = RgbaImage::new(2, 2);
        source.put_pixel(0, 1, RED);
        source.put_pixel(1, 1, RED);

        let path = folder.join("out.jpg");
        // 4:4:4, so the 2x2 block's colours are not averaged together.
        let mut settings = options(ImageConverterOutputFormat::Jpeg);
        settings.jpeg_subsampling = JpegSubsampling::Downsample444;
        save(&source, &path, &settings).unwrap();

        let saved = image::open(&path).unwrap();
        assert_eq!(saved.color(), ColorType::Rgb8); // JPEG has no alpha.
        assert_eq!(saved.dimensions(), (2, 2));
        let pixels = saved.to_rgb8();
        // The transparent margin is the white background; the red row stays red at quality 90.
        let margin = pixels.get_pixel(0, 0);
        assert!(
            margin[0] > 200 && margin[1] > 200 && margin[2] > 200,
            "{margin:?}"
        );
        let red = pixels.get_pixel(1, 1);
        assert!(i32::from(red[0]) > 200 && i32::from(red[1]) < 60, "{red:?}");
    }

    #[test]
    fn save_writes_lossless_and_lossy_webp() {
        let folder = temp_folder("image-converter", "webp");
        let mut source = RgbaImage::new(3, 2);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, Rgba([0, 255, 0, 128])); // Semi-transparent green.
        source.put_pixel(2, 0, TRANSPARENT);

        // Lossless WebP is exact: every pixel, alpha included, comes back as it went in.
        let path = folder.join("out.webp");
        let mut settings = options(ImageConverterOutputFormat::Webp);
        settings.webp_lossless = true;
        settings.webp_compression_effort = 75; // GetEncoderQuality sends the effort.
        save(&source, &path, &settings).unwrap();
        let saved = image::open(&path).unwrap().to_rgba8();
        assert_eq!(saved.dimensions(), (3, 2));
        for y in 0..2 {
            for x in 0..3 {
                assert_eq!(
                    saved.get_pixel(x, y),
                    source.get_pixel(x, y),
                    "at ({x}, {y})"
                );
            }
        }

        // Lossy WebP (#157): a VP8 bitstream with an alpha chunk, close to the source, and smaller
        // at a lower quality.
        settings.webp_lossless = false;
        let photo = RgbaImage::from_fn(64, 64, |x, y| Rgba([(x * 4) as u8, (y * 4) as u8, ((x ^ y) * 4) as u8, if x < 8 { 0 } else { 255 }]));
        let lossy = |quality: u8| {
            let mut settings = settings;
            settings.quality = quality;
            let path = folder.join(format!("lossy{quality}.webp"));
            save(&photo, &path, &settings).unwrap();
            fs::read(&path).unwrap()
        };
        let (high, low) = (lossy(90), lossy(10));
        assert_eq!(&high[..4], b"RIFF");
        assert_eq!(&high[8..12], b"WEBP");
        assert_eq!(&high[12..16], b"VP8X", "a lossy image with alpha has the extended header");
        assert!(high.windows(4).any(|w| w == b"VP8 "), "lossy, not VP8L");
        assert!(low.len() < high.len(), "{} >= {}", low.len(), high.len());
        let saved = image::load_from_memory(&high).unwrap().to_rgba8();
        assert_eq!(saved.dimensions(), (64, 64));
        assert_eq!(saved.get_pixel(0, 10)[3], 0, "alpha kept");
        let p = saved.get_pixel(40, 20);
        assert!(p[0].abs_diff(160) < 16 && p[1].abs_diff(80) < 16 && p[3] == 255, "{p:?}");
    }

    /// The sampling factors of a baseline JPEG's three components, from its SOF0 marker.
    fn jpeg_sampling(bytes: &[u8]) -> Vec<u8> {
        let at = bytes.windows(2).position(|w| w == [0xFF, 0xC0]).expect("SOF0");
        (0..3).map(|i| bytes[at + 11 + i * 3]).collect()
    }

    /// `SKJpegEncoderDownsample`: 4:2:0 (the default), 4:2:2 and 4:4:4 are written as chosen (#157).
    #[test]
    fn save_writes_jpeg_with_the_chosen_subsampling() {
        let folder = temp_folder("image-converter", "jpeg-subsampling");
        let image = RgbaImage::from_fn(32, 32, |x, y| Rgba([(x * 8) as u8, (y * 8) as u8, 128, 255]));
        let mut settings = options(ImageConverterOutputFormat::Jpeg);
        let mut sizes = Vec::new();
        for (subsampling, luma) in [(JpegSubsampling::Downsample420, 0x22), (JpegSubsampling::Downsample422, 0x21), (JpegSubsampling::Downsample444, 0x11)] {
            settings.jpeg_subsampling = subsampling;
            let path = folder.join(format!("{luma:x}.jpg"));
            save(&image, &path, &settings).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert_eq!(jpeg_sampling(&bytes), [luma, 0x11, 0x11], "{subsampling:?}");
            assert_eq!(image::load_from_memory(&bytes).unwrap().dimensions(), (32, 32));
            sizes.push(bytes.len());
        }
        assert!(sizes[0] < sizes[2], "4:2:0 is smaller than 4:4:4: {sizes:?}");
    }

    #[test]
    fn save_writes_bmp_bit_depths() {
        let folder = temp_folder("image-converter", "bmp");
        let red = solid(1, 1, RED);

        // 24-bit: BITMAPINFOHEADER (40 bytes), bottom-up BGR rows padded to 4 bytes.
        let path = folder.join("red24.bmp");
        save(&red, &path, &options(ImageConverterOutputFormat::Bmp)).unwrap(); // Default: Bit24.
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bytes[2..6].try_into().unwrap()), 58); // 14 + 40 + 4.
        assert_eq!(u32::from_le_bytes(bytes[10..14].try_into().unwrap()), 54); // Pixel offset.
        assert_eq!(u32::from_le_bytes(bytes[14..18].try_into().unwrap()), 40); // Header size.
        assert_eq!(u32::from_le_bytes(bytes[18..22].try_into().unwrap()), 1); // Width.
        assert_eq!(i32::from_le_bytes(bytes[22..26].try_into().unwrap()), 1); // Height.
        assert_eq!(u16::from_le_bytes(bytes[26..28].try_into().unwrap()), 1); // Planes.
        assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 24); // Bits per pixel.
        assert_eq!(u32::from_le_bytes(bytes[30..34].try_into().unwrap()), 0); // BI_RGB.
        assert_eq!(u32::from_le_bytes(bytes[34..38].try_into().unwrap()), 4); // Pixel size.
        assert_eq!(u32::from_le_bytes(bytes[38..42].try_into().unwrap()), 3780); // 72 DPI.
        assert_eq!(&bytes[54..57], &[0, 0, 255]); // BGR red.
        assert_eq!(bytes[57], 0); // Row padding.
        assert_eq!(image::open(&path).unwrap().to_rgba8().get_pixel(0, 0), &RED);

        // Automatic: an opaque image is 24-bit.
        let path = folder.join("auto24.bmp");
        let mut settings = options(ImageConverterOutputFormat::Bmp);
        settings.bmp_bit_depth = BmpBitDepth::Automatic;
        save(&red, &path, &settings).unwrap();
        assert_eq!(
            u16::from_le_bytes(fs::read(&path).unwrap()[28..30].try_into().unwrap()),
            24
        );

        // Automatic: a transparent image is 32-bit, and the alpha is kept.
        let path = folder.join("auto32.bmp");
        let mut transparent = solid(1, 1, TRANSPARENT);
        transparent.put_pixel(0, 0, Rgba([1, 2, 3, 4]));
        save(&transparent, &path, &settings).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(bytes[30..34].try_into().unwrap()), 3); // BI_BITFIELDS.
        assert_eq!(u32::from_le_bytes(bytes[14..18].try_into().unwrap()), 108); // V4 header.
        // The bit field masks at 54, the LCS_sRGB tag at 70, the pixel row at 122.
        assert_eq!(&bytes[54..58], &0x00FF0000u32.to_le_bytes());
        assert_eq!(&bytes[58..62], &0x0000FF00u32.to_le_bytes());
        assert_eq!(&bytes[62..66], &0x000000FFu32.to_le_bytes());
        assert_eq!(&bytes[66..70], &0xFF000000u32.to_le_bytes());
        assert_eq!(&bytes[70..74], &0x73524742u32.to_le_bytes()); // LCS_sRGB.
        assert_eq!(&bytes[74..122], &[0; 48]); // Unused endpoints and gammas.
        assert_eq!(&bytes[122..126], &[3, 2, 1, 4]); // BGRA pixel.
        assert_eq!(
            image::open(&path).unwrap().to_rgba8().get_pixel(0, 0),
            &Rgba([1, 2, 3, 4])
        );

        // Bit32 over an opaque image: still 32-bit with the V4 header.
        let path = folder.join("bit32.bmp");
        settings.bmp_bit_depth = BmpBitDepth::Bit32;
        save(&red, &path, &settings).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(bytes[14..18].try_into().unwrap()), 108);

        // Bit24 over a transparent image: flattened onto the background. Half-transparent blue
        // over white is (127, 127, 255), the same value the resizer's tests pin for this helper.
        let path = folder.join("bit24.bmp");
        settings.bmp_bit_depth = BmpBitDepth::Bit24;
        let mut semi = solid(1, 1, TRANSPARENT);
        semi.put_pixel(0, 0, Rgba([0, 0, 255, 128]));
        save(&semi, &path, &settings).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(u16::from_le_bytes(bytes[28..30].try_into().unwrap()), 24);
        assert_eq!(&bytes[54..57], &[255, 127, 127]); // BGR: blue first.
        assert_eq!(
            image::open(&path).unwrap().to_rgb8().get_pixel(0, 0),
            &image::Rgb([127, 127, 255])
        );
    }

    #[test]
    fn gif_bytes_match_the_legacy_writer() {
        // A 2x1 red, blue image takes the exact-colour path of the adaptive quantizer, so the whole
        // GIF is known byte for byte: palette sorted ascending (blue 0x0000FF before red 0xFF0000),
        // one local colour table of two entries, and the LZW stream of indices [1, 0].
        let mut source = RgbaImage::new(2, 1);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, BLUE);

        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Adaptive));
        let expected: Vec<u8> = [
            b'G', b'I', b'F', b'8', b'9', b'a', // Header.
            0x02, 0x00, 0x01, 0x00, // Width 2, height 1.
            0x70, 0x00, 0x00, // No global palette, background 0, aspect 0.
            0x21, 0xF9, 0x04, 0x08, 0x00, 0x00, 0x00,
            0x00, // Graphic control, no transparency.
            0x2C, 0x00, 0x00, 0x00, 0x00, // Image descriptor at 0, 0.
            0x02, 0x00, 0x01, 0x00, 0x80, // 2x1, local palette of 2 entries.
            0x00, 0x00, 0xFF, // Blue.
            0xFF, 0x00, 0x00, // Red.
            0x02, // LZW minimum code size 2.
            0x02, 0x0C, 0x0A, // Codes 4 (clear), 1, 0, 5 (end) at 3 bits each.
            0x00, // Block terminator.
            0x3B, // Trailer.
        ]
        .to_vec();
        assert_eq!(bytes, expected);

        // And it decodes back to the two source pixels.
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0), &RED);
        assert_eq!(decoded.get_pixel(1, 0), &BLUE);
    }

    #[test]
    fn gif_adaptive_keeps_small_palettes_exact_and_marks_transparency() {
        let mut source = RgbaImage::new(2, 2);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, BLUE);
        source.put_pixel(0, 1, TRANSPARENT); // Alpha below the 128 threshold.
        source.put_pixel(1, 1, GREEN);

        // Three colours plus transparency: the exact-colour palette gets a transparent entry
        // appended at the end.
        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Adaptive));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0), &RED);
        assert_eq!(decoded.get_pixel(1, 0), &BLUE);
        assert_eq!(decoded.get_pixel(1, 1), &GREEN);
        assert_eq!(decoded.get_pixel(0, 1), &TRANSPARENT);

        // A fully transparent image has no colours at all: CreatePalette returns black, and the
        // transparent entry follows it.
        let empty = solid(1, 1, TRANSPARENT);
        let bytes = encode_to_cursor(&empty, &gif_options(GifQuality::Adaptive));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0), &TRANSPARENT);
    }

    #[test]
    fn gif_adaptive_reserves_large_flat_areas() {
        // 390 ramp colours, so the exact-colour set is dropped, plus a 10-pixel flat run of green:
        // the run is reserved in the palette before the cubes split the rest, so those pixels come
        // back exactly, without dithering.
        let mut source = RgbaImage::new(400, 1);
        for x in 0..390 {
            let red = (x & 0xFF) as u8;
            let green = (x >> 8) as u8;
            source.put_pixel(x, 0, Rgba([red, green, 0, 255]));
        }
        for x in 390..400 {
            source.put_pixel(x, 0, GREEN);
        }

        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Adaptive));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        for x in 390..400 {
            assert_eq!(decoded.get_pixel(x, 0), &GREEN, "at ({x}, 0)");
        }
        // The palette fits a GIF: at most 256 colours come back out.
        let colors: HashSet<_> = decoded.pixels().collect();
        assert!(
            colors.len() <= 256,
            "{} distinct decoded colours",
            colors.len()
        );
    }

    #[test]
    fn gif_adaptive_quantizes_many_colors_to_a_full_palette() {
        // More than 256 distinct colours with no flat runs: the cubes split them into a full
        // palette, and the dithered result still decodes.
        let mut source = RgbaImage::new(24, 24);
        for y in 0..24u32 {
            for x in 0..24u32 {
                let color = y * 24 + x;
                source.put_pixel(
                    x,
                    y,
                    Rgba([
                        (color & 0xFF) as u8,
                        ((color >> 4) & 0x7F) as u8,
                        ((color >> 11) & 0x1F) as u8,
                        255,
                    ]),
                );
            }
        }
        let colors: HashSet<_> = source.pixels().collect();
        assert!(colors.len() > 256, "the source must have too many colours");

        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Adaptive));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (24, 24));
        let decoded_colors: HashSet<_> = decoded.pixels().collect();
        assert!(
            decoded_colors.len() <= 256,
            "{} distinct decoded colours",
            decoded_colors.len()
        );
    }

    #[test]
    fn gif_adaptive_keeps_the_colors_of_an_opaque_gradient() {
        // Opaque, so all 256 palette entries are colours.
        let source = RgbaImage::from_fn(128, 128, |x, y| Rgba([(x * 2) as u8, (y * 2) as u8, (x + y) as u8, 255]));

        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Adaptive));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();

        let used: HashSet<_> = decoded.pixels().collect();
        assert!(used.len() > 200, "{} distinct decoded colours", used.len());
        let error: u64 = source.as_raw().iter().zip(decoded.as_raw()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
        let mean = error as f64 / (128.0 * 128.0 * 3.0);
        assert!(mean < 12.0, "mean error {mean} per channel");
    }

    #[test]
    fn gif_octree_qualities_match_legacy() {
        let mut source = RgbaImage::new(4, 1);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, BLUE);
        source.put_pixel(2, 0, GREEN);
        source.put_pixel(3, 0, TRANSPARENT);

        // Default and Bit8 are the same 255-colour octree: four colours make four leaves, the
        // transparent pixel takes the transparent entry, and everything decodes back exactly.
        for quality in [GifQuality::Default, GifQuality::Bit8] {
            let bytes = encode_to_cursor(&source, &gif_options(quality));
            let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(decoded.get_pixel(0, 0), &RED, "{quality:?}");
            assert_eq!(decoded.get_pixel(1, 0), &BLUE, "{quality:?}");
            assert_eq!(decoded.get_pixel(2, 0), &GREEN, "{quality:?}");
            assert_eq!(decoded.get_pixel(3, 0), &TRANSPARENT, "{quality:?}");
        }

        // Bit4 keeps at most 15 colours: twenty source colours are reduced to fit.
        let mut many = RgbaImage::new(20, 1);
        for x in 0..20 {
            many.put_pixel(x, 0, Rgba([x as u8, 0, 0, 255]));
        }
        let bytes = encode_to_cursor(&many, &gif_options(GifQuality::Bit4));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let decoded_colors: HashSet<_> = decoded.pixels().collect();
        assert!(
            decoded_colors.len() <= 15,
            "{} distinct decoded colours",
            decoded_colors.len()
        );

        // The octree palette is always written 256 entries wide, with the transparent entry at
        // _maxColors: 8-bit LZW codes for Bit8, and the transparency flag set. The control
        // extension's packed byte is at 13 + 3, the image descriptor's at 21 + 9, and the LZW
        // minimum code size follows the descriptor and the 768 palette bytes.
        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Bit8));
        assert_eq!(bytes[16], 0x08 | 1); // Transparency flag in the control extension.
        assert_eq!(bytes[30], 0x80 | 7); // Local palette of 256 entries.
        assert_eq!(bytes[21 + 10 + 768], 8); // LZW minimum code size 8.
    }

    #[test]
    fn gif_grayscale_uses_luminance() {
        // QuantizePixel: (byte)(0.299 R + 0.587 G + 0.114 B + 0.5), so red is 76 and blue is 29.
        let mut source = RgbaImage::new(2, 1);
        source.put_pixel(0, 0, RED);
        source.put_pixel(1, 0, BLUE);

        let bytes = encode_to_cursor(&source, &gif_options(GifQuality::Grayscale));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0), &Rgba([76, 76, 76, 255]));
        assert_eq!(decoded.get_pixel(1, 0), &Rgba([29, 29, 29, 255]));
    }

    #[test]
    fn the_flatten_background_is_opaque_whatever_alpha_the_colour_has() {
        // Legacy builds it with `new SKColor(r, g, b)`: a half transparent white must flatten like opaque white.
        let source = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 0]));
        let flattened = flatten_background(&source, Rgba([255, 255, 255, 128]));
        assert!(
            flattened
                .pixels()
                .all(|pixel| pixel == &Rgba([255, 255, 255, 255]))
        );
    }
}
