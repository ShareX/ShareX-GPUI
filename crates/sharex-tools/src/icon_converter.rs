//! Icon converter (`legacy/ShareX.Tools/Tools/IconConverter`): turn one image into a multi-size `.ico`.
//!
//! Port of `IconConverterService` (`IconConverterService.cs`) plus the save-name rule of the
//! window's save dialog (`IconConverterWindow.SaveIconAsync`), without the window or its view
//! model. Legacy behaviour kept exactly:
//!
//! - The sizes on offer are 16, 32, 48, 64, 128 and 256 (`SupportedSizes`), the window starts with
//!   all six checked at 32-bit true colour (`SelectedBitDepth`), and `Convert` deduplicates whatever
//!   selection it is given and writes it in ascending order.
//! - The source always keeps its aspect ratio: it is scaled to the largest size that fits the
//!   square and centred on a transparent canvas (`ResizeToSquare`), letterboxing a non-square image
//!   the way legacy's antialiased `SKCanvas.DrawImage` does, fractional edges included.
//! - Only the 256 entry is PNG; 16 to 128 are `BITMAPINFOHEADER` BMP data, bottom-up, with the
//!   palette (8-bit) or straight BGRA (32-bit) XOR image and the 1-bit AND transparency mask, rows
//!   padded to a multiple of four bytes (`EncodeBitmap`).
//! - 8-bit colour is legacy's own 6 x 7 x 6 colour cube with a transparent index 0 and a three-step
//!   grey ramp at the top (`GetPaletteIndex`, `GetPaletteColor`); its 256 PNG is an indexed PNG
//!   written chunk by chunk (`EncodeIndexedPng`), as legacy hand-writes it, because no encoder here
//!   writes indexed PNGs either.
//! - The save dialog offers `icon.ico` with no source image and the source's own name with `.ico`
//!   otherwise.
//!
//! Differences, all in bytes rather than decoded results: legacy filters on premultiplied colour
//! and unpremultiplies on every `SKBitmap.GetPixel`, with Skia's own rounding; this port filters
//! the same way and rounds with its own arithmetic, so a partially transparent pixel can differ in
//! its last bit (opaque pixels are exact). The indexed PNG's zlib stream is compressed with `flate2`
//! at its default level 6, the level .NET's `ZLibStream` uses for `Optimal`: the same indices
//! decode out of both, and the sizes are close, but the deflate bytes are not .NET's. The 32-bit 256 PNG goes through the `image`
//! crate's encoder, which is likewise not byte-for-byte Skia's.
//!
//! `load_image` mirrors `SKBitmap.Decode`, which the view model's `LoadImage` calls: no EXIF
//! orientation is applied, unlike the image resizer's loader, so an oriented phone photo keeps the
//! same wrong way round here that it keeps in legacy.

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use crc32fast::Hasher as Crc32;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::codecs::png::PngEncoder;
use image::{ImageReader, Rgba, RgbaImage};

use crate::image_resizer::unpremultiply;

/// The sizes `IconConverterService.SupportedSizes` offers, in ascending order.
pub const SUPPORTED_SIZES: &[u32] = &[16, 32, 48, 64, 128, 256];

/// The sizes the window starts with checked: `Is16Selected` to `Is256Selected`, all `true`.
pub const DEFAULT_SIZES: &[u32] = SUPPORTED_SIZES;

/// The bit depth the view model starts with (`SelectedBitDepth = IconBitDepth.TrueColor32`).
pub const DEFAULT_BIT_DEPTH: IconBitDepth = IconBitDepth::TrueColor32;

/// The file name the save dialog offers when no source image is loaded (`SaveIconAsync`).
pub const DEFAULT_FILE_NAME: &str = "icon.ico";

/// The only size stored as PNG; every smaller one is BMP (`Convert`).
const PNG_SIZE: u32 = 256;

/// The icon's colour mode (`IconBitDepth`): how each entry's pixels are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconBitDepth {
    /// 8-bit palette: every pixel becomes an index into the legacy colour cube.
    Palette8,
    /// 32-bit true colour: every pixel is stored as straight BGRA with its own alpha.
    TrueColor32,
}

impl IconBitDepth {
    /// The number legacy writes into an icon directory entry (`(ushort)bitDepth`): 8 or 32.
    pub fn bits(self) -> u16 {
        match self {
            Self::Palette8 => 8,
            Self::TrueColor32 => 32,
        }
    }
}

/// `SelectedBitDepth`'s starting value.
impl Default for IconBitDepth {
    fn default() -> Self {
        Self::TrueColor32
    }
}

/// `CanConvert`'s pure half: an image and at least one size. The window's other conditions, its
/// busy flag and its handlers, stay with the window.
pub fn can_convert(has_image: bool, selected_sizes: &[u32]) -> bool {
    has_image && !selected_sizes.is_empty()
}

/// `SKBitmap.Decode`, which the view model's `LoadImage` calls: decode `file_path` into pixels,
/// with no EXIF orientation applied, and no image at all when the file is missing or not one
/// legacy could decode either. What legacy then says in its status line, the window says to the
/// user.
pub fn load_image(file_path: &Path) -> Option<RgbaImage> {
    let reader = ImageReader::open(file_path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    sharex_imaging::decode_oriented(reader, false).ok()
}

/// `ResizeToSquare`'s rectangle arithmetic: where the scaled source lands on the `size` x `size`
/// canvas, as (left, top, width, height). The scale is the smaller of the two that fit, so the
/// larger source dimension fills the square and the smaller letterboxes; the fit is centred.
/// Legacy keeps these as `float`s, fractions and all, and so does the port.
pub fn fit_rectangle(source_width: u32, source_height: u32, size: u32) -> (f32, f32, f32, f32) {
    let scale = (size as f32 / source_width as f32).min(size as f32 / source_height as f32);
    let width = source_width as f32 * scale;
    let height = source_height as f32 * scale;
    let left = (size as f32 - width) / 2.0;
    let top = (size as f32 - height) / 2.0;
    (left, top, width, height)
}

/// `ResizeToSquare`: the source fitted into a `size` x `size` transparent square, keeping its
/// aspect ratio, centred, and resampled with legacy's `SKCubicResampler.CatmullRom`. The drawn
/// rectangle can land between pixels, so its edges are antialiased: a canvas pixel the rectangle
/// only partly covers gets that fraction of the sampled colour, as Skia's antialiased
/// `SKCanvas.DrawImage` dims it. A source that is already the square, unchanged, resamples to
/// itself: Catmull-Rom is 0 at a whole-pixel offset of 1.
pub fn resize_to_square(source: &RgbaImage, size: u32) -> RgbaImage {
    let mut canvas = RgbaImage::new(size, size);
    let (source_width, source_height) = source.dimensions();
    if source_width == 0 || source_height == 0 || size == 0 {
        // Drawing from an empty source leaves the cleared canvas, as legacy's DrawImage does.
        return canvas;
    }

    let (left, top, width, height) = fit_rectangle(source_width, source_height, size);
    let raw = source.as_raw();
    let source_stride = source_width as usize * 4;

    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let coverage = axis_coverage(x as f32, left, width) * axis_coverage(y as f32, top, height);
        if coverage <= 0.0 {
            continue; // The cleared canvas is the result: the square's letterbox margins.
        }

        // A canvas pixel centre maps back into the source rectangle, in source pixel units, pixel
        // centres at whole numbers, as Skia's rectangle sampling works.
        let source_x = (x as f32 + 0.5 - left) * (source_width as f32 / width) - 0.5;
        let source_y = (y as f32 + 0.5 - top) * (source_height as f32 / height) - 0.5;
        let (column_taps, column_weights) = sample_taps(source_x, source_width);
        let (row_taps, row_weights) = sample_taps(source_y, source_height);

        // Premultiplied colour, times 255, so unpremultiplying is one division per channel at the
        // end; the coverage of a partly covered pixel scales the premultiplied sample.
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
        for value in &mut accumulator {
            *value *= coverage;
        }
        *pixel = unpremultiply(&accumulator);
    }

    canvas
}

/// `IconConverterService.Convert`: the bytes of a `.ico` holding `source` at every one of `sizes`,
/// in `bit_depth` colour.
///
/// The sizes are deduplicated and written in ascending order, whatever order they arrive in; an
/// empty selection, a size off [`SUPPORTED_SIZES`] or an empty source image is an error, like the
/// legacy argument checks. Each size is the source fitted into its square ([`resize_to_square`]);
/// the 256 entry is PNG and the smaller ones BMP, whatever the depth.
pub fn convert(source: &RgbaImage, sizes: &[u32], bit_depth: IconBitDepth) -> Result<Vec<u8>> {
    let (source_width, source_height) = source.dimensions();
    if source_width == 0 || source_height == 0 {
        bail!("the source image is empty");
    }

    let mut selected_sizes = sizes.to_vec();
    selected_sizes.sort_unstable();
    selected_sizes.dedup();
    if selected_sizes.is_empty() {
        bail!("select at least one icon size");
    }
    if let Some(&size) = selected_sizes
        .iter()
        .find(|&size| !SUPPORTED_SIZES.contains(size))
    {
        bail!("unsupported icon size {size}; the supported sizes are 16, 32, 48, 64, 128 and 256");
    }

    let mut entries = Vec::with_capacity(selected_sizes.len());
    for size in selected_sizes {
        let square = resize_to_square(source, size);
        let data = if size == PNG_SIZE {
            encode_png(&square, bit_depth)?
        } else {
            encode_bitmap(&square, bit_depth)
        };
        entries.push(IconEntry {
            size,
            bit_depth,
            data,
        });
    }

    Ok(write_icon(&entries))
}

/// `SaveIconAsync`'s name for the save dialog: `icon.ico` with no source image, the source's own
/// name with `.ico` otherwise, cut at the last dot of its final component, as
/// `Path.GetFileNameWithoutExtension` does.
pub fn suggested_file_name(source_path: Option<&Path>) -> String {
    let Some(path) = source_path else {
        return DEFAULT_FILE_NAME.to_string();
    };
    if path.to_string_lossy().trim().is_empty() {
        return DEFAULT_FILE_NAME.to_string();
    }
    format!("{}.ico", crate::image_resizer::source_stem(path))
}

/// `File.WriteAllBytesAsync`, the write half of `SaveIconAsync`: write the icon bytes, creating or
/// overwriting `file_path`. The folder is not created, as the save dialog hands legacy a path in
/// an existing folder; a missing folder is an error here, as it is an exception there.
pub fn save_icon(icon: &[u8], file_path: &Path) -> Result<()> {
    fs::write(file_path, icon).with_context(|| format!("failed to write {}", file_path.display()))
}

/// One directory entry and its stored image (`IconConverterService`'s private `IconEntry`).
struct IconEntry {
    /// The entry's square edge in pixels.
    size: u32,
    /// The colour mode both the directory line and the data are written in.
    bit_depth: IconBitDepth,
    /// The stored image: PNG at 256, BMP below.
    data: Vec<u8>,
}

/// `WriteIcon`: the file around the entries: the six-byte header, a sixteen-byte directory line per
/// entry, then each entry's data in the same order. A 256-pixel edge is stored as the directory
/// byte 0, the format's way of saying 256.
fn write_icon(entries: &[IconEntry]) -> Vec<u8> {
    let mut icon = Vec::with_capacity(
        6 + 16 * entries.len() + entries.iter().map(|entry| entry.data.len()).sum::<usize>(),
    );
    icon.extend_from_slice(&0u16.to_le_bytes()); // reserved
    icon.extend_from_slice(&1u16.to_le_bytes()); // 1: an icon, not a cursor
    icon.extend_from_slice(&(entries.len() as u16).to_le_bytes());

    let mut offset = 6 + entries.len() * 16;
    for entry in entries {
        let edge = if entry.size == PNG_SIZE {
            0
        } else {
            entry.size as u8
        };
        icon.push(edge); // width
        icon.push(edge); // height
        icon.push(0); // 0 colours: 256 or more, as the format has no byte for 256
        icon.push(0); // reserved
        icon.extend_from_slice(&1u16.to_le_bytes()); // colour planes
        icon.extend_from_slice(&entry.bit_depth.bits().to_le_bytes());
        icon.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        icon.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += entry.data.len();
    }

    for entry in entries {
        icon.extend_from_slice(&entry.data);
    }
    icon
}

/// `EncodeBitmap`: one entry's BMP data: a `BITMAPINFOHEADER` with the height doubled for the
/// transparency mask, the palette for 8-bit colour, then the XOR image and the AND mask, both stored
/// bottom-up with rows padded to a multiple of four bytes. The 32-bit pixels are the straight BGRA
/// that legacy's `GetPixel` unpremultiplied into; the AND mask marks every pixel whose alpha is
/// below 128, the level at which legacy also turns the palette index to the transparent 0.
fn encode_bitmap(bitmap: &RgbaImage, bit_depth: IconBitDepth) -> Vec<u8> {
    let palette8 = bit_depth == IconBitDepth::Palette8;
    let width = bitmap.width() as usize;
    let height = bitmap.height() as usize;
    let xor_stride = if palette8 {
        align_to_four(width)
    } else {
        width * 4
    };
    let mask_stride = align_to_four(width.div_ceil(8)); // AlignToFourBytes((Width + 7) / 8)
    let image_size = (xor_stride + mask_stride) * height;

    let mut data = Vec::with_capacity(40 + if palette8 { 256 * 4 } else { 0 } + image_size);
    data.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER size
    data.extend_from_slice(&(width as u32).to_le_bytes());
    data.extend_from_slice(&((height * 2) as u32).to_le_bytes()); // XOR image plus AND mask
    data.extend_from_slice(&1u16.to_le_bytes()); // colour planes
    data.extend_from_slice(&bit_depth.bits().to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    data.extend_from_slice(&(image_size as u32).to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes()); // horizontal pixels per meter
    data.extend_from_slice(&0u32.to_le_bytes()); // vertical pixels per meter
    let colors_used: u32 = if palette8 { 256 } else { 0 };
    data.extend_from_slice(&colors_used.to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes()); // important colours

    if palette8 {
        // WriteBitmapPalette: BGRA per entry, the reserved byte 0.
        for index in 0..256u32 {
            let Rgba([red, green, blue, _]) = palette_color(index);
            data.extend_from_slice(&[blue, green, red, 0]);
        }
    }

    // The XOR image, bottom-up, rows padded to the stride with zeros.
    let mut row = vec![0_u8; xor_stride];
    for y in (0..height).rev() {
        row.fill(0);
        for x in 0..width {
            let pixel = bitmap.get_pixel(x as u32, y as u32);
            if palette8 {
                row[x] = palette_index(pixel);
            } else {
                let offset = x * 4;
                row[offset] = pixel[2]; // blue
                row[offset + 1] = pixel[1];
                row[offset + 2] = pixel[0];
                row[offset + 3] = pixel[3];
            }
        }
        data.extend_from_slice(&row);
    }

    // WriteTransparencyMask: the AND mask, one bit per pixel, set below 128 alpha, bottom-up too.
    let mut mask_row = vec![0_u8; mask_stride];
    for y in (0..height).rev() {
        mask_row.fill(0);
        for x in 0..width {
            if bitmap.get_pixel(x as u32, y as u32)[3] < 128 {
                mask_row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        data.extend_from_slice(&mask_row);
    }

    data
}

/// `EncodePng`: the 256 entry, PNG. True colour goes through the `image` crate's encoder, as
/// legacy's goes through Skia's; palette colour goes through the hand-built indexed PNG below, as
/// legacy's does, for the same reason: no encoder here writes indexed PNGs either.
fn encode_png(bitmap: &RgbaImage, bit_depth: IconBitDepth) -> Result<Vec<u8>> {
    match bit_depth {
        IconBitDepth::Palette8 => Ok(encode_indexed_png(bitmap)),
        IconBitDepth::TrueColor32 => {
            let mut png = Cursor::new(Vec::new());
            bitmap
                .write_with_encoder(PngEncoder::new(&mut png))
                .with_context(|| "failed to encode the 256 entry as PNG")?;
            Ok(png.into_inner())
        }
    }
}

/// `EncodeIndexedPng`: an 8-bit indexed PNG written chunk by chunk, exactly the chunks legacy
/// writes: `IHDR`, a 256-colour `PLTE` of the cube, `tRNS` making index 0 transparent, `IDAT` and
/// `IEND`. Only the `IDAT` zlib stream's bytes differ from legacy's: `flate2` at level 6 here, .NET's
/// `Optimal` (also level 6) there; the same indices decode out of both.
fn encode_indexed_png(bitmap: &RgbaImage) -> Vec<u8> {
    let (width, height) = bitmap.dimensions();
    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // the PNG signature

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.push(8); // bit depth
    header.push(3); // indexed colour
    header.push(0); // compression
    header.push(0); // filter
    header.push(0); // interlace
    write_chunk(&mut png, b"IHDR", &header);

    let mut palette = vec![0_u8; 256 * 3];
    for index in 0..256u32 {
        let Rgba([red, green, blue, _]) = palette_color(index);
        palette[index as usize * 3..][..3].copy_from_slice(&[red, green, blue]);
    }
    write_chunk(&mut png, b"PLTE", &palette);

    let mut alpha = [255_u8; 256];
    alpha[0] = 0;
    write_chunk(&mut png, b"tRNS", &alpha);

    let mut indices = Vec::with_capacity((width as usize + 1) * height as usize);
    for y in 0..height {
        indices.push(0); // no PNG filter
        for x in 0..width {
            indices.push(palette_index(bitmap.get_pixel(x, y)));
        }
    }
    write_chunk(&mut png, b"IDAT", &zlib_compress(&indices));
    write_chunk(&mut png, b"IEND", &[]);
    png
}

/// `WritePngChunk`: length, type, data, then the CRC-32 of type and data, all big-endian, as a PNG
/// chunk is. Legacy folds its own CRC; `crc32fast` is the same one.
fn write_chunk(png: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(chunk_type);
    png.extend_from_slice(data);

    let mut crc = Crc32::new();
    crc.update(chunk_type);
    crc.update(data);
    png.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// The `IDAT` zlib stream: `ZLibStream` at `CompressionLevel.Optimal`, which .NET maps to zlib's
/// level 6, `flate2`'s default.
fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::default());
    encoder.write_all(data).expect("writing to a Vec cannot fail");
    encoder.finish().expect("writing to a Vec cannot fail")
}

/// `GetPaletteIndex`: the cube index of a straight-colour pixel: the transparent 0 below 128
/// alpha, and 1 + red * 42 + green * 6 + blue above, each component rounded to its cube level.
fn palette_index(color: &Rgba<u8>) -> u8 {
    if color[3] < 128 {
        return 0;
    }

    let red = (i32::from(color[0]) * 5 + 127) / 255;
    let green = (i32::from(color[1]) * 6 + 127) / 255;
    let blue = (i32::from(color[2]) * 5 + 127) / 255;
    (1 + red * 42 + green * 6 + blue) as u8
}

/// `GetPaletteColor`: the straight colour of cube index `index`: transparent at 0, a 6 x 7 x 6
/// cube of evenly spaced levels from 1, and a three-step grey ramp from 253.
fn palette_color(index: u32) -> Rgba<u8> {
    if index == 0 {
        return Rgba([0, 0, 0, 0]); // SKColors.Transparent
    }

    if index > 252 {
        let gray = ((index - 252) * 255 / 3) as u8;
        return Rgba([gray, gray, gray, 255]);
    }

    let value = index - 1;
    let red = value / 42;
    let green = value / 6 % 7;
    let blue = value % 6;
    Rgba([
        (red * 255 / 5) as u8,
        (green * 255 / 6) as u8,
        (blue * 255 / 5) as u8,
        255,
    ])
}

/// `AlignToFourBytes`.
fn align_to_four(value: usize) -> usize {
    (value + 3) & !3
}

/// The fraction of the canvas pixel at `pixel` covered by the span [`start`, `start` + `length`]:
/// Skia's analytic antialiasing of an axis-aligned edge, which takes from a partly covered pixel
/// exactly its covered fraction.
fn axis_coverage(pixel: f32, start: f32, length: f32) -> f32 {
    let near = pixel.max(start);
    let far = (pixel + 1.0).min(start + length);
    (far - near).clamp(0.0, 1.0)
}

/// The BC-spline cubic kernel of Catmull and Rom at B = 0, C = 1/2: the exact sampling of
/// `SKCubicResampler.CatmullRom`, which legacy holds for every icon resize. It is 0 at a
/// whole-pixel offset of 1, so an exact fit resamples to itself.
fn catmull_rom_kernel(x: f32) -> f32 {
    let a = x.abs();
    let k = if a < 1.0 {
        9.0 * a.powi(3) - 15.0 * a.powi(2) + 6.0
    } else if a < 2.0 {
        -3.0 * a.powi(3) + 15.0 * a.powi(2) - 24.0 * a + 12.0
    } else {
        0.0
    };
    k / 6.0
}

/// The four source pixels a Catmull-Rom sample of `position` blends, and their weights: the pixels
/// at `floor(position) - 1` to `floor(position) + 2`, clamped into `size`, with weights normalised
/// so they always sum to one. `position` is in source pixels, pixel centres at whole numbers, as
/// Skia's rectangle sampling works. Clamped taps are normalised, where Skia keeps their raw
/// weights: this port's own edge arithmetic, as the image resizer's already is.
fn sample_taps(position: f32, size: u32) -> ([u32; 4], [f32; 4]) {
    crate::image_resizer::sample_taps_with(catmull_rom_kernel, position, size)
}


#[cfg(test)]
mod tests {
    use image::GenericImageView;

    use super::*;
    use crate::test_support::{solid, temp_folder};

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
    const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);
    const TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);

    fn assert_close(actual: f32, expected: f64) {
        assert!(
            (f64::from(actual) - expected).abs() < 1e-4,
            "{actual} is not close to {expected}"
        );
    }

    /// One directory line of the written icon, the fields the layout depends on.
    struct DirectoryEntry {
        edge: u8,
        color_count: u8,
        planes: u16,
        bit_count: u16,
        length: u32,
        offset: u32,
    }

    fn directory(icon: &[u8]) -> Vec<DirectoryEntry> {
        assert_eq!(u16::from_le_bytes([icon[0], icon[1]]), 0); // reserved
        assert_eq!(u16::from_le_bytes([icon[2], icon[3]]), 1); // an icon, not a cursor
        let count = u16::from_le_bytes([icon[4], icon[5]]) as usize;
        (0..count)
            .map(|i| {
                let base = 6 + i * 16;
                DirectoryEntry {
                    edge: icon[base],
                    color_count: icon[base + 2],
                    planes: u16::from_le_bytes([icon[base + 4], icon[base + 5]]),
                    bit_count: u16::from_le_bytes([icon[base + 6], icon[base + 7]]),
                    length: u32::from_le_bytes(icon[base + 8..base + 12].try_into().unwrap()),
                    offset: u32::from_le_bytes(icon[base + 12..base + 16].try_into().unwrap()),
                }
            })
            .collect()
    }

    fn entry_bytes<'a>(icon: &'a [u8], entry: &DirectoryEntry) -> &'a [u8] {
        let start = entry.offset as usize;
        &icon[start..start + entry.length as usize]
    }

    /// The byte offset of pixel (`x`, `source_y`) in a BMP entry's XOR image, the palette, both
    /// strides and the bottom-up row order included.
    fn xor_offset(bpp: u16, width: usize, height: usize, x: usize, source_y: usize) -> usize {
        let xor_stride = if bpp == 8 {
            (width + 3) & !3
        } else {
            width * 4
        };
        let palette = if bpp == 8 { 256 * 4 } else { 0 };
        let stored_row = height - 1 - source_y; // rows are stored bottom-up
        40 + palette + stored_row * xor_stride + if bpp == 8 { x } else { x * 4 }
    }

    /// Whether a BMP entry's AND mask marks pixel (`x`, `source_y`) transparent.
    fn mask_bit(
        data: &[u8],
        bpp: u16,
        width: usize,
        height: usize,
        x: usize,
        source_y: usize,
    ) -> bool {
        let xor_stride = if bpp == 8 {
            (width + 3) & !3
        } else {
            width * 4
        };
        let mask_stride = (width.div_ceil(8) + 3) & !3;
        let palette = if bpp == 8 { 256 * 4 } else { 0 };
        let mask_start = 40 + palette + xor_stride * height;
        let stored_row = height - 1 - source_y;
        let byte = data[mask_start + stored_row * mask_stride + x / 8];
        byte & (0x80 >> (x % 8)) != 0
    }

    /// The 16x16 source of the byte-level BMP tests: mostly opaque black, with the pixels that
    /// exercise legacy's every branch, at positions the tests then read back.
    fn crafted_16() -> RgbaImage {
        let mut image = solid(16, 16, BLACK);
        image.put_pixel(0, 0, RED);
        image.put_pixel(1, 0, GREEN);
        image.put_pixel(15, 0, WHITE);
        image.put_pixel(0, 1, Rgba([0, 0, 255, 100])); // below 128: masked, alpha kept
        image.put_pixel(1, 1, BLACK);
        image.put_pixel(2, 1, Rgba([127, 127, 127, 127])); // exactly the mask boundary's far side
        image.put_pixel(3, 1, Rgba([0, 0, 0, 128])); // exactly 128: not masked
        image.put_pixel(15, 15, TRANSPARENT);
        image
    }

    #[test]
    fn the_palette_matches_legacy_known_values() {
        // GetPaletteIndex: below 128 alpha is the transparent 0, at 128 it is already colour.
        assert_eq!(palette_index(&Rgba([255, 0, 0, 0])), 0);
        assert_eq!(palette_index(&Rgba([255, 0, 0, 127])), 0);
        assert_eq!(palette_index(&Rgba([0, 0, 0, 128])), 1);

        // 1 + red * 42 + green * 6 + blue, each level rounded: red is 211, green 37, white 252.
        assert_eq!(palette_index(&RED), 211);
        assert_eq!(palette_index(&GREEN), 37);
        assert_eq!(palette_index(&WHITE), 252);
        assert_eq!(palette_index(&BLACK), 1);

        // GetPaletteColor: the transparent 0, the cube's first steps, and the grey ramp.
        assert_eq!(palette_color(0), TRANSPARENT);
        assert_eq!(palette_color(1), BLACK);
        assert_eq!(palette_color(2), Rgba([0, 0, 51, 255])); // blue level 1
        assert_eq!(palette_color(7), Rgba([0, 42, 0, 255])); // green level 1
        assert_eq!(palette_color(211), RED);
        assert_eq!(palette_color(37), GREEN);
        assert_eq!(palette_color(252), WHITE);
        assert_eq!(palette_color(253), Rgba([85, 85, 85, 255]));
        assert_eq!(palette_color(254), Rgba([170, 170, 170, 255]));
        assert_eq!(palette_color(255), Rgba([255, 255, 255, 255]));

        // The cube round-trips its own levels: every level colour indexes to itself.
        for red in 0..=5u32 {
            for green in 0..=6u32 {
                for blue in 0..=5u32 {
                    let color = Rgba([
                        (red * 255 / 5) as u8,
                        (green * 255 / 6) as u8,
                        (blue * 255 / 5) as u8,
                        255,
                    ]);
                    let index = palette_index(&color);
                    assert_eq!(palette_color(u32::from(index)), color, "index {index}");
                }
            }
        }
    }

    #[test]
    fn convert_refuses_what_the_service_refuses() {
        let image = solid(2, 2, RED);

        // The source image check comes first, as in Convert.
        let error = convert(&RgbaImage::new(0, 0), DEFAULT_SIZES, DEFAULT_BIT_DEPTH)
            .unwrap_err()
            .to_string();
        assert!(error.contains("source image is empty"), "{error}");

        // An empty selection, then any size off the list.
        let error = convert(&image, &[], DEFAULT_BIT_DEPTH)
            .unwrap_err()
            .to_string();
        assert!(error.contains("at least one icon size"), "{error}");
        for sizes in [&[24_u32][..], &[0_u32, 16][..], &[512_u32][..]] {
            let error = convert(&image, sizes, DEFAULT_BIT_DEPTH)
                .unwrap_err()
                .to_string();
            assert!(error.contains("unsupported icon size"), "{error}");
        }

        // CanConvert's pure half: an image and at least one size.
        assert!(can_convert(true, &[16]));
        assert!(!can_convert(false, &[16]));
        assert!(!can_convert(true, &[]));
        assert!(!can_convert(false, &[]));

        // The defaults: every size, true colour.
        assert_eq!(DEFAULT_SIZES, &[16, 32, 48, 64, 128, 256]);
        assert_eq!(DEFAULT_BIT_DEPTH, IconBitDepth::TrueColor32);
        assert_eq!(IconBitDepth::default(), IconBitDepth::TrueColor32);
        assert_eq!(IconBitDepth::Palette8.bits(), 8);
        assert_eq!(IconBitDepth::TrueColor32.bits(), 32);
    }

    #[test]
    fn convert_deduplicates_and_orders_the_sizes() {
        let icon = convert(&solid(2, 2, RED), &[64, 16, 64, 32], DEFAULT_BIT_DEPTH).unwrap();
        let entries = directory(&icon);
        assert_eq!(
            entries.iter().map(|entry| entry.edge).collect::<Vec<_>>(),
            [16, 32, 64]
        );

        // The entries follow the directory in one block, first at 6 + 3 lines of 16.
        assert_eq!(entries[0].offset, 6 + 3 * 16);
        assert_eq!(entries[1].offset, entries[0].offset + entries[0].length);
        assert_eq!(entries[2].offset, entries[1].offset + entries[1].length);
        assert_eq!(icon.len() as u32, entries[2].offset + entries[2].length);
    }

    #[test]
    fn the_default_icon_carries_the_six_sizes_with_the_legacy_directory() {
        let icon = convert(&solid(32, 32, RED), DEFAULT_SIZES, DEFAULT_BIT_DEPTH).unwrap();
        let entries = directory(&icon);
        assert_eq!(entries.len(), 6);

        let expected_lengths = [
            40 + (16 * 4 + 4) * 16,    // 16: 1128
            40 + (32 * 4 + 4) * 32,    // 32: 4264
            40 + (48 * 4 + 8) * 48,    // 48: 9640
            40 + (64 * 4 + 8) * 64,    // 64: 16936
            40 + (128 * 4 + 16) * 128, // 128: 67624
        ];
        let mut offset = 6 + 6 * 16;
        for (i, entry) in entries.iter().enumerate() {
            // 256 has no directory byte and is written as 0, the format's way of saying 256.
            let edge = [16, 32, 48, 64, 128, 0][i];
            assert_eq!(entry.edge, edge, "entry {i}");
            assert_eq!(entry.color_count, 0, "entry {i}");
            assert_eq!(entry.planes, 1, "entry {i}");
            assert_eq!(entry.bit_count, 32, "entry {i}");
            assert_eq!(entry.offset, offset, "entry {i}");
            if i < 5 {
                assert_eq!(entry.length, expected_lengths[i], "entry {i}");
                offset += entry.length;
            } else {
                assert_eq!(entry.length, icon.len() as u32 - offset, "entry {i}");
            }
        }

        // The BMP entries start with the header legacy writes: 40, the edge, the doubled height.
        for entry in &entries[..5] {
            let data = entry_bytes(&icon, entry);
            assert_eq!(u32::from_le_bytes(data[0..4].try_into().unwrap()), 40);
            assert_eq!(
                u32::from_le_bytes(data[4..8].try_into().unwrap()),
                u32::from(entry.edge),
                "the width, at {}",
                entry.edge
            );
            assert_eq!(
                u32::from_le_bytes(data[8..12].try_into().unwrap()),
                u32::from(entry.edge) * 2,
                "the doubled height, at {}",
                entry.edge
            );
            assert_eq!(u16::from_le_bytes(data[14..16].try_into().unwrap()), 32);
            assert_eq!(u32::from_le_bytes(data[32..36].try_into().unwrap()), 0);
        }

        // The 256 entry is PNG, and the whole icon decodes to that largest entry.
        let png_entry = entry_bytes(&icon, &entries[5]);
        assert_eq!(&png_entry[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let decoded = image::load_from_memory(&icon).unwrap();
        assert_eq!(decoded.dimensions(), (256, 256));
    }

    #[test]
    fn a_true_colour_16_entry_matches_legacy_bytes() {
        let source = crafted_16();
        let icon = convert(&source, &[16], IconBitDepth::TrueColor32).unwrap();
        let entries = directory(&icon);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].offset, 6 + 16);
        assert_eq!(entries[0].length, 40 + (16 * 4 + 4) * 16);
        let data = entry_bytes(&icon, &entries[0]);

        // The header: 40 bytes, the doubled height, BI_RGB, the exact image size, no palette.
        assert_eq!(u32::from_le_bytes(data[20..24].try_into().unwrap()), 1088);
        assert_eq!(u32::from_le_bytes(data[32..36].try_into().unwrap()), 0);

        // The XOR image is straight BGRA, stored bottom-up: source row 1 is the second row from
        // the end of the data.
        let offset = xor_offset(32, 16, 16, 0, 1);
        assert_eq!(&data[offset..offset + 4], &[255, 0, 0, 100]); // blue, alpha kept
        let offset = xor_offset(32, 16, 16, 1, 1);
        assert_eq!(&data[offset..offset + 4], &[0, 0, 0, 255]); // opaque black
        let offset = xor_offset(32, 16, 16, 2, 1);
        assert_eq!(&data[offset..offset + 4], &[127, 127, 127, 127]); // straight colour, kept
        let offset = xor_offset(32, 16, 16, 3, 1);
        assert_eq!(&data[offset..offset + 4], &[0, 0, 0, 128]); // 128 alpha kept too
        let offset = xor_offset(32, 16, 16, 0, 0);
        assert_eq!(&data[offset..offset + 4], &[0, 0, 255, 255]); // red, blue byte first

        // The AND mask marks exactly the pixels below 128 alpha: 100 and 127 are set, 128 is not.
        assert!(mask_bit(data, 32, 16, 16, 0, 1));
        assert!(!mask_bit(data, 32, 16, 16, 1, 1));
        assert!(mask_bit(data, 32, 16, 16, 2, 1));
        assert!(!mask_bit(data, 32, 16, 16, 3, 1));
        assert!(mask_bit(data, 32, 16, 16, 15, 15)); // the transparent corner
        assert!(!mask_bit(data, 32, 16, 16, 0, 0)); // opaque red
    }

    #[test]
    fn a_palette8_16_entry_matches_legacy_bytes() {
        let source = crafted_16();
        let icon = convert(&source, &[16], IconBitDepth::Palette8).unwrap();
        let entries = directory(&icon);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].bit_count, 8);
        // 40 header + 256 palette entries + 16 stride of indices + 4 stride of mask, 16 rows each.
        assert_eq!(entries[0].length, 40 + 256 * 4 + (16 + 4) * 16);
        let data = entry_bytes(&icon, &entries[0]);

        // The header says the palette: 8 bits, 256 colours used.
        assert_eq!(u16::from_le_bytes(data[14..16].try_into().unwrap()), 8);
        assert_eq!(u32::from_le_bytes(data[32..36].try_into().unwrap()), 256);
        assert_eq!(u32::from_le_bytes(data[20..24].try_into().unwrap()), 320);

        // The palette is BGRA per entry, reserved byte 0: the cube colours legacy derives.
        let palette = |index: usize| &data[40 + index * 4..44 + index * 4];
        assert_eq!(palette(0), &[0, 0, 0, 0]); // transparent
        assert_eq!(palette(1), &[0, 0, 0, 0]); // black
        assert_eq!(palette(37), &[0, 255, 0, 0]); // green
        assert_eq!(palette(211), &[0, 0, 255, 0]); // red
        assert_eq!(palette(252), &[255, 255, 255, 0]); // white
        assert_eq!(palette(253), &[85, 85, 85, 0]); // the grey ramp
        assert_eq!(palette(255), &[255, 255, 255, 0]);

        // The XOR image holds one palette index per pixel, bottom-up; every pixel below 128 alpha
        // became the transparent index 0.
        let offset = xor_offset(8, 16, 16, 0, 0);
        assert_eq!(data[offset], 211); // red
        let offset = xor_offset(8, 16, 16, 1, 0);
        assert_eq!(data[offset], 37); // green
        let offset = xor_offset(8, 16, 16, 15, 0);
        assert_eq!(data[offset], 252); // white
        let offset = xor_offset(8, 16, 16, 0, 1);
        assert_eq!(data[offset], 0); // blue at 100 alpha
        let offset = xor_offset(8, 16, 16, 1, 1);
        assert_eq!(data[offset], 1); // black
        let offset = xor_offset(8, 16, 16, 2, 1);
        assert_eq!(data[offset], 0); // grey at 127 alpha
        let offset = xor_offset(8, 16, 16, 3, 1);
        assert_eq!(data[offset], 1); // black at 128 alpha: colour again

        // The mask and the index agree on transparency.
        assert!(mask_bit(data, 8, 16, 16, 0, 1));
        assert!(mask_bit(data, 8, 16, 16, 2, 1));
        assert!(!mask_bit(data, 8, 16, 16, 3, 1));
        assert!(mask_bit(data, 8, 16, 16, 15, 15));

        // The mask's rows are padded to four bytes: 16 pixels are 2 bytes, the other 2 are zero.
        let mask_start = 40 + 256 * 4 + 16 * 16;
        assert_eq!(&data[mask_start..mask_start + 2], &[0, 1]); // bottom row: only the corner
        assert_eq!(&data[mask_start + 2..mask_start + 4], &[0, 0]); // the padding
    }

    #[test]
    fn a_square_source_round_trips_through_the_icon() {
        // A 16x16 source is already its 16 entry: Catmull-Rom at an exact fit is the identity, so
        // the icon decodes back to the very pixels of the source.
        let mut source = RgbaImage::new(16, 16);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = Rgba([x as u8 * 15, y as u8 * 15, (x ^ y) as u8 * 15, 255]);
        }
        let icon = convert(&source, &[16], DEFAULT_BIT_DEPTH).unwrap();
        let decoded = image::load_from_memory(&icon).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (16, 16));
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(
                    decoded.get_pixel(x, y),
                    source.get_pixel(x, y),
                    "at ({x}, {y})"
                );
            }
        }

        // A partly transparent pixel does not survive the round trip as partly transparent: the
        // AND mask Windows and this decoder both honour zeroes its alpha, leaving the colour the
        // XOR data carries, exactly as they do with legacy's icons.
        let mut source = solid(16, 16, RED);
        source.put_pixel(8, 8, Rgba([255, 0, 0, 100]));
        let icon = convert(&source, &[16], DEFAULT_BIT_DEPTH).unwrap();
        let decoded = image::load_from_memory(&icon).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(8, 8), &Rgba([255, 0, 0, 0]));
        assert_eq!(decoded.get_pixel(0, 0), &RED);
    }

    #[test]
    fn every_entry_decodes_back_at_its_own_size() {
        // One entry per icon, every size and both depths: each decodes back at its own square
        // edge, the 8-bit BMP entries below 256 as well as the PNG at 256.
        for depth in [IconBitDepth::TrueColor32, IconBitDepth::Palette8] {
            for &size in SUPPORTED_SIZES {
                let icon = convert(&solid(16, 16, RED), &[size], depth).unwrap();
                let decoded = image::load_from_memory(&icon).unwrap().to_rgba8();
                assert_eq!(decoded.dimensions(), (size, size), "size {size}, {depth:?}");
                // Red is exact in both depths: every pixel comes back opaque red.
                assert!(decoded.pixels().all(|pixel| pixel == &RED), "size {size}, {depth:?}");
            }
        }

        // The palette depths: the 256 indexed PNG decodes, and so does the whole icon, whose best
        // entry it is.
        let icon = convert(&solid(16, 16, RED), &[256], IconBitDepth::Palette8).unwrap();
        let decoded = image::load_from_memory(&icon).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (256, 256));
        // Red's cube colour is red exactly: every pixel comes back opaque red.
        assert!(decoded.pixels().all(|pixel| pixel == &RED));
    }

    #[test]
    fn the_256_entry_is_a_png_in_both_depths() {
        // True colour: a PNG the decoder confirms, pixel for pixel, at its size.
        let source = solid(32, 32, BLUE);
        let icon = convert(&source, &[256], DEFAULT_BIT_DEPTH).unwrap();
        let entries = directory(&icon);
        assert_eq!(entries[0].edge, 0); // 256, written as the format's 0
        let png = entry_bytes(&icon, &entries[0]);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let decoded = image::load_from_memory(png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (256, 256));
        let resized = resize_to_square(&source, 256);
        for y in 0..256 {
            for x in 0..256 {
                assert_eq!(decoded.get_pixel(x, y), resized.get_pixel(x, y));
            }
        }

        // Palette: the same PNG shape, with legacy's chunks: IHDR of 8-bit indexed colour, the
        // 256-colour PLTE, tRNS making index 0 transparent.
        let icon = convert(&source, &[256], IconBitDepth::Palette8).unwrap();
        let entries = directory(&icon);
        assert_eq!(entries[0].bit_count, 8);
        let png = entry_bytes(&icon, &entries[0]);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(
            u32::from_be_bytes(png[16..20].try_into().unwrap()),
            256 // width
        );
        assert_eq!(
            u32::from_be_bytes(png[20..24].try_into().unwrap()),
            256 // height
        );
        assert_eq!(&png[24..29], &[8, 3, 0, 0, 0]); // 8-bit, indexed, no filter, no interlace

        let plte_at = 8 + 4 + 4 + 13 + 4; // signature, IHDR's length, type, data and CRC
        assert_eq!(&png[plte_at + 4..plte_at + 8], b"PLTE");
        assert_eq!(
            u32::from_be_bytes(png[plte_at..plte_at + 4].try_into().unwrap()),
            768
        );
        assert_eq!(&png[plte_at + 8..plte_at + 11], &[0, 0, 0]); // index 0
        assert_eq!(
            &png[plte_at + 8 + 211 * 3..plte_at + 11 + 211 * 3],
            &[255, 0, 0] // red, at its cube index
        );

        let trns_at = plte_at + 12 + 768; // length + type + PLTE data
        assert_eq!(&png[trns_at + 4..trns_at + 8], b"tRNS");
        assert_eq!(
            u32::from_be_bytes(png[trns_at..trns_at + 4].try_into().unwrap()),
            256
        );
        assert_eq!(png[trns_at + 8], 0); // index 0 transparent
        assert_eq!(png[trns_at + 9], 255); // everything else opaque

        // The compressed zlib stream decodes to the same solid blue the true-colour one does.
        let decoded = image::load_from_memory(png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (256, 256));
        // Blue's cube colour (0, 0, 255) is exact: the icon comes back solid opaque blue.
        assert!(decoded.pixels().all(|pixel| pixel == &BLUE));
    }

    #[test]
    fn the_8_bit_256_png_is_compressed() {
        // 256 rows of 257 bytes are 65,792 bytes of indices; stored blocks were larger than that.
        // Compressed, a solid colour is a few hundred bytes (#158).
        let icon = convert(&solid(32, 32, BLUE), &[256], IconBitDepth::Palette8).unwrap();
        let entries = directory(&icon);
        let png = entry_bytes(&icon, &entries[0]);
        assert!(png.len() < 2_000, "{} bytes", png.len());

        // The default sizes: the 8-bit icon is now smaller than the 32-bit one, as legacy's is.
        let source = RgbaImage::from_fn(300, 200, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]));
        let true_colour = convert(&source, SUPPORTED_SIZES, IconBitDepth::TrueColor32).unwrap();
        let palette = convert(&source, SUPPORTED_SIZES, IconBitDepth::Palette8).unwrap();
        assert!(palette.len() < true_colour.len());
    }

    #[test]
    fn resize_to_square_fits_and_centres_a_non_square_image() {
        // Landscape: the width fills the square, the height letterboxes, centred.
        let output = resize_to_square(&solid(8, 4, RED), 16);
        assert_eq!(output.dimensions(), (16, 16));
        for y in 0..16 {
            for x in 0..16 {
                let expected = if (4..12).contains(&y) {
                    &RED
                } else {
                    &TRANSPARENT
                };
                assert_eq!(output.get_pixel(x, y), expected, "at ({x}, {y})");
            }
        }

        // Portrait is centred the same way.
        let output = resize_to_square(&solid(4, 8, RED), 16);
        for y in 0..16 {
            for x in 0..16 {
                let expected = if (4..12).contains(&x) {
                    &RED
                } else {
                    &TRANSPARENT
                };
                assert_eq!(output.get_pixel(x, y), expected, "at ({x}, {y})");
            }
        }

        // The rectangle arithmetic behind it, legacy's floats kept.
        assert_eq!(fit_rectangle(8, 4, 16), (0.0, 4.0, 16.0, 8.0));
        assert_eq!(fit_rectangle(4, 8, 16), (4.0, 0.0, 8.0, 16.0));
        assert_eq!(fit_rectangle(16, 16, 16), (0.0, 0.0, 16.0, 16.0));
        let (left, top, width, height) = fit_rectangle(100, 80, 8);
        assert_close(left, 0.0);
        assert_close(top, 0.8);
        assert_close(width, 8.0);
        assert_close(height, 6.4);
    }

    #[test]
    fn resize_to_square_antialiases_the_fractional_edges() {
        // 3x2 into 16: the fit is 16 by 10 2/3 at y = 2 2/3, so rows 2 and 13 are covered by one
        // third and antialiased to an alpha of 85, exactly the fraction legacy's antialiased draw
        // gives them; rows 0, 1, 14 and 15 stay blank.
        let output = resize_to_square(&solid(3, 2, RED), 16);
        assert_eq!(output.dimensions(), (16, 16));
        for y in 0..16 {
            for x in 0..16 {
                let expected = match y {
                    0 | 1 | 14 | 15 => &TRANSPARENT,
                    2 | 13 => &Rgba([255, 0, 0, 85]),
                    _ => &RED,
                };
                assert_eq!(output.get_pixel(x, y), expected, "at ({x}, {y})");
            }
        }

        // The same rectangle arithmetic in floats: the width lands on exactly 16.
        let (left, top, width, height) = fit_rectangle(3, 2, 16);
        assert_eq!(left, 0.0);
        assert_eq!(width, 16.0);
        assert_close(top, 8.0 / 3.0);
        assert_close(height, 32.0 / 3.0);
    }

    #[test]
    fn resize_to_square_resamples_premultiplied_colour() {
        // Half opaque red, half blue at alpha 127, into 2: the blend runs on premultiplied colour,
        // like Skia's, so the red half keeps its full strength where the two meet.
        let mut source = RgbaImage::new(4, 4);
        for y in 0..4 {
            for x in 0..4 {
                source.put_pixel(x, y, if x < 2 { RED } else { Rgba([0, 0, 255, 127]) });
            }
        }
        let output = resize_to_square(&source, 2);
        assert_eq!(output.dimensions(), (2, 2));
        for y in 0..2 {
            assert_eq!(
                output.get_pixel(0, y),
                &Rgba([255, 0, 0, 255]),
                "at (0, {y})"
            );
            assert_eq!(
                output.get_pixel(1, y),
                &Rgba([0, 0, 255, 119]),
                "at (1, {y})"
            );
        }
    }

    #[test]
    fn resize_to_square_grows_and_shrinks_a_single_pixel() {
        for &size in SUPPORTED_SIZES {
            let grown = resize_to_square(&solid(1, 1, RED), size);
            assert_eq!(grown.dimensions(), (size, size));
            assert!(grown.pixels().all(|pixel| pixel == &RED), "size {size}");
        }
        let shrunk = resize_to_square(&solid(64, 64, RED), 16);
        assert_eq!(shrunk.dimensions(), (16, 16));
        assert!(shrunk.pixels().all(|pixel| pixel == &RED));
    }

    #[test]
    fn suggested_file_name_matches_the_save_dialog() {
        // The source's own name with .ico, only the final component's last dot cut.
        assert_eq!(
            suggested_file_name(Some(Path::new("/photos/Pic.png"))),
            "Pic.ico"
        );
        assert_eq!(
            suggested_file_name(Some(Path::new("/photos/archive.tar.gz"))),
            "archive.tar.ico"
        );
        assert_eq!(
            suggested_file_name(Some(Path::new("/photos/README"))),
            "README.ico"
        );
        assert_eq!(
            suggested_file_name(Some(Path::new("/photos/photo."))),
            "photo.ico"
        );

        // Path.GetFileNameWithoutExtension of an only-extension name is empty, so the name is
        // just the extension, exactly as legacy's string interpolation leaves it.
        assert_eq!(
            suggested_file_name(Some(Path::new("/photos/.gitignore"))),
            ".ico"
        );

        // No image, a blank path or an all-whitespace one: icon.ico.
        assert_eq!(suggested_file_name(None), "icon.ico");
        assert_eq!(suggested_file_name(Some(Path::new(""))), "icon.ico");
        assert_eq!(suggested_file_name(Some(Path::new("   "))), "icon.ico");
        assert_eq!(DEFAULT_FILE_NAME, "icon.ico");
    }

    #[test]
    fn save_icon_writes_the_bytes_and_leaves_missing_folders_to_the_caller() {
        let folder = temp_folder("icon-converter", "save-icon");
        let icon = convert(&solid(2, 2, RED), &[16], DEFAULT_BIT_DEPTH).unwrap();

        let path = folder.join("logo.ico");
        save_icon(&icon, &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), icon);

        // The save dialog guarantees an existing folder, so none is created here.
        assert!(save_icon(&icon, &folder.join("missing/logo.ico")).is_err());
    }

    #[test]
    fn load_image_decodes_a_file_and_returns_nothing_for_rubbish() {
        let folder = temp_folder("icon-converter", "load-image");
        let path = folder.join("dot.png");
        solid(3, 2, RED).save(&path).expect("save the source image");

        let image = load_image(&path).unwrap();
        assert_eq!(image.dimensions(), (3, 2));

        let broken = folder.join("broken.png");
        std::fs::write(&broken, b"not an image").unwrap();
        assert!(load_image(&broken).is_none());
        assert!(load_image(&folder.join("missing.png")).is_none());
    }
}
