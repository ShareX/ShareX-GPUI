//! PNG pixels the way the C# core reads and writes them through SkiaSharp.
//!
//! `SKBitmap.Encode` unpremultiplies with skcms (floats: the colour times 1/alpha, clamped, then `(int)(v * 255 + 0.5)`)
//! and writes straight RGBA. `SKBitmap.Decode` premultiplies straight pixels with `SkMulDiv255Round`. So a translucent
//! pixel saved and opened again comes back rounded through both, here as in C#.

use tiny_skia::Pixmap;

use crate::cut_off;

/// The most memory one decoded image may take: 4 GiB, far above anything the C# app writes. Skia has no limit; the
/// `image` crate's default (512 MiB) would refuse a large layer, and no limit would let a damaged header ask for more
/// memory than there is, which Rust cannot recover from.
pub(crate) const MAX_DECODE_BYTES: u64 = 4 << 30;
/// The error past it.
pub(crate) const TOO_LARGE: &str = "the image is too large to decode";

/// `SkMulDiv255Round(c, a)`.
#[inline]
fn premultiply_channel(c: u32, a: u32) -> u8 {
    let prod = c * a + 128;
    ((prod + (prod >> 8)) >> 8) as u8
}

/// skcms unpremultiplying a premultiplied 8-bit channel for the PNG encoder.
#[inline]
fn unpremultiply_channel(p: u8, a: u8) -> u8 {
    let k = 1.0f32 / 255.0;
    let fa = a as f32 * k;
    let inv = 1.0f32 / fa;
    let scale = if inv < f32::INFINITY { inv } else { 0.0 };
    let v = (p as f32 * k * scale).clamp(0.0, 1.0);
    (v * 255.0 + 0.5) as u8
}

/// Decodes an image file (any format the `image` crate reads) to premultiplied RGBA, as `SKBitmap.Decode` does.
pub(crate) fn decode_premultiplied(bytes: &[u8]) -> Result<Pixmap, String> {
    decode(bytes, false)
}

/// `SkiaImageHelpers.Decode(stream, true)`: decoded and premultiplied, with the EXIF orientation applied to the
/// pixels (mirrored orientations included). The colours are sRGB, converted from the file's profile when it has one: what
/// is saved has no profile, and a phone's photo (Display P3) came out duller, as it does in C#.
pub(crate) fn decode_oriented(bytes: &[u8]) -> Result<Pixmap, String> {
    decode(bytes, true)
}

fn decode(bytes: &[u8], orient: bool) -> Result<Pixmap, String> {
    let format = image::guess_format(bytes).ok();
    // C# opens TIFF through GDI+, which expands a colour map; `image` refuses palette TIFFs.
    if format == Some(image::ImageFormat::Tiff)
        && let Some(result) = decode_palette_tiff(bytes)
    {
        return result;
    }
    // Skia keeps the high byte of a 16-bit PNG's samples (libpng's `png_set_strip_16` for grey, its swizzler for
    // colour), where `image` rounds.
    let png = format == Some(image::ImageFormat::Png);
    // Neither decoder may allocate past the limit: `image` sizes a PNG's buffer from its header before reading.
    if png && png_over_limit(bytes) {
        return Err(TOO_LARGE.into());
    }
    // Skia reads BMP and GIF sides up to 65535, which can ask for more than the limit too.
    let (bmp, gif) = (format == Some(image::ImageFormat::Bmp), format == Some(image::ImageFormat::Gif));
    if (bmp && cut_off::bmp_over_limit(bytes)) || (gif && cut_off::gif_over_limit(bytes)) {
        return Err(TOO_LARGE.into());
    }
    // A BMP or GIF cut off part way opens with what Skia's codec decoded, and an RLE BMP decodes as Skia's does.
    if bmp && let Some(result) = cut_off::decode_bmp(bytes, |b| decode_whole(b, format, orient)) {
        return result;
    }
    if gif && let Some(result) = cut_off::decode_gif(bytes) {
        return result;
    }
    let wide = png && png_strips_16(bytes);
    if wide && let Some(pixmap) = decode_cut_png(bytes, orient) {
        return Ok(pixmap);
    }
    // A JPEG cut off part way keeps the rows Skia's codec decoded; the rest is transparent (#931).
    let keep_rows = if format == Some(image::ImageFormat::Jpeg) { crate::cut_off_jpeg::jpeg_kept_rows(bytes) } else { None };
    match decode_rows(bytes, format, orient, keep_rows) {
        // Skia's PNG codec opens a file cut off part way with the rows it read.
        Err(e) if png && !wide => decode_cut_png(bytes, orient).ok_or(e),
        result => result,
    }
}

fn decode_whole(bytes: &[u8], format: Option<image::ImageFormat>, orient: bool) -> Result<Pixmap, String> {
    decode_rows(bytes, format, orient, None)
}

/// [`decode_whole`], with only the top `keep_rows` rows of the decoded image kept (the rest transparent), before the
/// EXIF orientation turns it, as `SkCodec` fills what it did not decode before `Decode` orients the bitmap.
fn decode_rows(bytes: &[u8], format: Option<image::ImageFormat>, orient: bool, keep_rows: Option<u32>) -> Result<Pixmap, String> {
    use image::ImageDecoder;
    // A picture the user opens, not a layer of a project.
    let opened = orient;
    // Skia opens an icon at its largest entry; the `image` crate would choose by the directory's bit counts.
    let icon;
    let bytes = if format == Some(image::ImageFormat::Ico) {
        icon = largest_icon_entry(bytes).ok_or("the icon has no image")?;
        &icon[..]
    } else {
        bytes
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let webp = format == Some(image::ImageFormat::WebP);
    // Skia's JPEG and WebP codecs apply an EXIF orientation; its PNG codec does not read one, and C# opens TIFF
    // through GDI+, which ignores it.
    let orient = orient && matches!(format, Some(image::ImageFormat::Jpeg | image::ImageFormat::WebP));
    // A TIFF with associated alpha stores premultiplied samples, which GDI+ keeps as they are.
    let premultiplied = format == Some(image::ImageFormat::Tiff) && tiff_alpha_is_associated(bytes);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    // `into_decoder` hands the limits to the decoder, but only `ImageReader::decode` reserves the image's own buffer
    // against `max_alloc`: `from_decoder` allocates whatever the header claims (a damaged TIFF asked for 2 TB and
    // aborted the app). The RGBA copy below needs four bytes a pixel too.
    let (w, h) = decoder.dimensions();
    if decoder.total_bytes() > MAX_DECODE_BYTES || u64::from(w) * u64::from(h) * 4 > MAX_DECODE_BYTES {
        return Err(TOO_LARGE.into());
    }
    let orientation = if orient { decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms) } else { image::metadata::Orientation::NoTransforms };
    // The samples of a premultiplied TIFF are no colours of their own.
    let profile = if opened && !premultiplied { decoder.icc_profile().ok().flatten() } else { None };
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(keep) = keep_rows {
        let mut rgba = image.into_rgba8();
        let width = rgba.width() as usize;
        let start = (keep as usize).min(rgba.height() as usize) * width * 4;
        rgba.as_mut()[start..].fill(0);
        image = image::DynamicImage::ImageRgba8(rgba);
    }
    image.apply_orientation(orientation);
    let mut decoded = image.into_rgba8();
    if let Some(profile) = profile {
        sharex_imaging::convert_icc_to_srgb(&mut decoded, &profile);
    }
    let (w, h) = decoded.dimensions();
    let mut pixmap = Pixmap::new(w, h).ok_or("the image has no pixels")?;
    premultiply_into(&mut pixmap, decoded.as_raw(), premultiplied, webp);
    Ok(pixmap)
}

/// A HEIF file (HEIC, AVIF) through the system's decoder (`sys::decode_heif`), premultiplied as `SKBitmap.Decode`
/// premultiplies the PNG C#'s fallback hands it, in sRGB as [`decode_oriented`] gives it.
pub(crate) fn decode_system_heif(bytes: &[u8]) -> Option<Pixmap> {
    let image = crate::sys::decode_heif(bytes, MAX_DECODE_BYTES)?;
    let mut pixmap = Pixmap::new(image.width, image.height)?;
    let mut rgba = image::RgbaImage::from_raw(image.width, image.height, image.bgra)?;
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    if let Some(profile) = image.profile {
        sharex_imaging::convert_icc_to_srgb(&mut rgba, &profile);
    }
    premultiply_into(&mut pixmap, rgba.as_raw(), false, false);
    Some(pixmap)
}

/// Straight RGBA into `pixmap` (from the top, as far as `rgba` goes) premultiplied as Skia's codecs do, or copied for
/// a TIFF whose alpha is already associated.
fn premultiply_into(pixmap: &mut Pixmap, rgba: &[u8], premultiplied: bool, webp: bool) {
    for (dst, src) in pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
        let a = src[3] as u32;
        if premultiplied {
            dst.copy_from_slice(&[src[0].min(src[3]), src[1].min(src[3]), src[2].min(src[3]), src[3]]);
            continue;
        }
        // Skia has libwebp premultiply WebP (`MODE_bgrA`): `(c * a * 0x8081) >> 23`, a shade below rounding.
        let premultiply = if webp { |c: u32, a: u32| ((c * a * 0x8081) >> 23) as u8 } else { premultiply_channel };
        dst.copy_from_slice(&[premultiply(src[0] as u32, a), premultiply(src[1] as u32, a), premultiply(src[2] as u32, a), src[3]]);
    }
}

// --- Cut-off PNGs ----------------------------------------------------------------------------------------------------

/// Adam7: each pass's first column and row and their steps.
const ADAM7: [(usize, usize, usize, usize); 7] = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];
/// The block a pixel of each pass fills in libpng's progressive "blocky" display (`png_combine_row` with display 1
/// over the row `png_do_read_interlace` replicated), and the rows each of its rows is handed over for.
const ADAM7_BLOCK: [(usize, usize); 7] = [(8, 8), (4, 8), (4, 4), (2, 4), (2, 2), (1, 2), (1, 1)];

/// A PNG cut off part way, as `SkiaImageHelpers.Decode` opens it: Skia's codec returns `IncompleteInput` and keeps the
/// rows it read, the rest transparent. The codec exists once libpng has read the first IDAT chunk's header; before
/// that, or when the data is damaged rather than cut short, this gives `None`. An interlaced file is read as
/// `SkPngInterlacedDecoder` reads it: each row handed over by libpng's progressive reader fills its pixels' blocks
/// (the "blocky" display), and the rows the first pass has reached are kept.
/// With `opened`, a picture the user opens, its colours are made sRGB.
fn decode_cut_png(bytes: &[u8], opened: bool) -> Option<Pixmap> {
    if !reaches_first_idat(bytes) {
        return None;
    }
    let be = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (be(16)?, be(20)?);
    if png_over_limit(bytes) {
        return None;
    }
    let rows = read_png_rows(bytes, w, h)?;
    let mut pixmap = Pixmap::new(w, h)?;
    if rows.kept > 0 {
        let mut rgba = raw_png_image(rows.color, rows.depth, w, h, rows.raw)?.into_rgba8();
        if let Some(profile) = rows.profile.filter(|_| opened) {
            sharex_imaging::convert_icc_to_srgb(&mut rgba, &profile);
        }
        premultiply_into(&mut pixmap, &rgba.as_raw()[..rows.kept * w as usize * 4], false, false);
    }
    Some(pixmap)
}

/// The rows of a PNG read as far as they go, in the `png` reader's output format.
struct PngRows {
    color: png::ColorType,
    depth: png::BitDepth,
    raw: Vec<u8>,
    /// The image rows filled from the top.
    kept: usize,
    /// The colour profile of the file.
    profile: Option<Vec<u8>>,
}

/// Reads `file`'s rows until it ends: an interlaced file's rows fill their pixels' blocks as in libpng's progressive
/// "blocky" display, and the rows its first pass has reached are kept. `None` when the data is damaged rather than cut
/// short. (zlib hands libpng every byte whose bits have arrived, where `png`'s inflater holds the last symbols back
/// until more input comes: on the very byte that completes a row of a compressed file, that row comes a byte later
/// here.)
fn read_png_rows(file: &[u8], w: u32, h: u32) -> Option<PngRows> {
    let (wu, hu) = (w as usize, h as usize);
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(file), png::Limits { bytes: MAX_DECODE_BYTES as usize });
    // As `image` reads PNGs (low bit depths and palettes expanded), with 16-bit samples cut to their high byte as Skia
    // does.
    let strip = if png_strips_16(file) { png::Transformations::STRIP_16 } else { png::Transformations::IDENTITY };
    decoder.set_transformations(png::Transformations::EXPAND | strip);
    let cut = |e: &png::DecodingError| matches!(e, png::DecodingError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof);
    let mut reader = match decoder.read_info() {
        Ok(reader) => reader,
        // Cut before the first row.
        Err(e) if cut(&e) => return Some(PngRows { color: png::ColorType::Rgba, depth: png::BitDepth::Eight, raw: Vec::new(), kept: 0, profile: None }),
        Err(_) => return None,
    };
    let (color, depth) = reader.output_color_type();
    let bpp = color.samples() * if depth == png::BitDepth::Sixteen { 2 } else { 1 };
    let stride = wu.checked_mul(bpp)?;
    let mut raw = vec![0u8; stride.checked_mul(hu)?];
    let mut kept = 0;
    let interlaced = reader.info().interlaced;
    let profile = reader.info().icc_profile.as_ref().map(|profile| profile.to_vec());
    // The rows of each pass in the order they come: pass, image row, first column and column step.
    let mut passes = (0..7usize).flat_map(|p| {
        let (x0, y0, dx, dy) = ADAM7[p];
        let rows = if x0 < wu { (y0..hu).step_by(dy).collect::<Vec<_>>() } else { Vec::new() };
        rows.into_iter().map(move |y| (p, y, x0, dx))
    });
    loop {
        let row = match reader.next_row() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(e) if cut(&e) => break,
            Err(_) => return None,
        };
        let data = row.data();
        if !interlaced {
            if kept >= hu || data.len() != stride {
                break;
            }
            raw[kept * stride..(kept + 1) * stride].copy_from_slice(data);
            kept += 1;
            continue;
        }
        let Some((pass, y, x0, dx)) = passes.next() else { break };
        let (bw, bh) = ADAM7_BLOCK[pass];
        for (i, px) in data.chunks_exact(bpp).enumerate() {
            let x = x0 + i * dx;
            for yy in y..(y + bh).min(hu) {
                for xx in x..(x + bw).min(wu) {
                    raw[yy * stride + xx * bpp..][..bpp].copy_from_slice(px);
                }
            }
        }
        if pass == 0 {
            kept = (y + 8).min(hu);
        }
    }
    Some(PngRows { color, depth, raw, kept, profile })
}

/// Whether a PNG's header asks for more than the decode limit: its pixels at the bytes the largest buffer holds them
/// in, `image`'s 16-bit samples or RGBA at 8 bits.
fn png_over_limit(bytes: &[u8]) -> bool {
    let be = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64);
    let (Some(w), Some(h)) = (be(16), be(20)) else { return false };
    let samples = match bytes.get(25) {
        Some(0) => 1,
        Some(4) => 2,
        Some(2) => 3,
        _ => 4,
    };
    let per_pixel = if bytes.get(24) == Some(&16) { (samples * 2).max(4) } else { 4 };
    w.saturating_mul(h).saturating_mul(per_pixel) > MAX_DECODE_BYTES
}

/// Whether a PNG has 16-bit samples, which Skia cuts to their high byte: libpng's `png_set_strip_16` for grey, and
/// for colour its swizzler, which reads the first byte of each sample.
fn png_strips_16(bytes: &[u8]) -> bool {
    bytes.get(24) == Some(&16)
}

/// Whether the file goes as far as the end of its first IDAT chunk's header (length and type).
fn reaches_first_idat(bytes: &[u8]) -> bool {
    let mut at = 8usize;
    while let Some(head) = bytes.get(at..at + 8) {
        if &head[4..8] == b"IDAT" {
            return true;
        }
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        at = match at.checked_add(12).and_then(|a| a.checked_add(length)) {
            Some(next) => next,
            None => return false,
        };
    }
    false
}

/// The PNG reader's output as the image `image` makes of it.
fn raw_png_image(color: png::ColorType, depth: png::BitDepth, w: u32, h: u32, raw: Vec<u8>) -> Option<image::DynamicImage> {
    use image::{DynamicImage as D, ImageBuffer};
    let wide = |raw: &[u8]| raw.as_chunks::<2>().0.iter().map(|&b| u16::from_be_bytes(b)).collect::<Vec<u16>>();
    Some(match (color, depth) {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => D::ImageLuma8(ImageBuffer::from_raw(w, h, raw)?),
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => D::ImageLumaA8(ImageBuffer::from_raw(w, h, raw)?),
        (png::ColorType::Rgb, png::BitDepth::Eight) => D::ImageRgb8(ImageBuffer::from_raw(w, h, raw)?),
        (png::ColorType::Rgba, png::BitDepth::Eight) => D::ImageRgba8(ImageBuffer::from_raw(w, h, raw)?),
        (png::ColorType::Grayscale, png::BitDepth::Sixteen) => D::ImageLuma16(ImageBuffer::from_raw(w, h, wide(&raw))?),
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Sixteen) => D::ImageLumaA16(ImageBuffer::from_raw(w, h, wide(&raw))?),
        (png::ColorType::Rgb, png::BitDepth::Sixteen) => D::ImageRgb16(ImageBuffer::from_raw(w, h, wide(&raw))?),
        (png::ColorType::Rgba, png::BitDepth::Sixteen) => D::ImageRgba16(ImageBuffer::from_raw(w, h, wide(&raw))?),
        _ => return None,
    })
}

// --- Palette TIFFs ---------------------------------------------------------------------------------------------------

/// The 16-bit and 32-bit values of a TIFF by offset, in the file's byte order, and whether that is little-endian.
fn tiff_reader(bytes: &[u8]) -> (impl Fn(usize) -> Option<u16> + '_, impl Fn(usize) -> Option<u32> + '_, bool) {
    let le = bytes.starts_with(b"II");
    let u16_at = move |i: usize| bytes.get(i..i + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = move |i: usize| bytes.get(i..i + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    (u16_at, u32_at, le)
}

/// A palette TIFF as GDI+ opens it (`DecodeWithSystemDrawing`): 1-, 2-, 4- or 8-bit indices, at 8 bits with extra
/// samples too (ignored), through the first `3 << bits` entries of the colour map, each 16-bit entry made 8-bit by
/// dividing by 257, opaque. GDI+ refuses other palette layouts and a colour map shorter than that. `None` when the file
/// isn't a palette TIFF. The indices are read by the TIFF decoder as greyscale samples of the same layout.
fn decode_palette_tiff(bytes: &[u8]) -> Option<Result<Pixmap, String>> {
    const UNSUPPORTED: &str = "this palette TIFF layout is not supported";
    let (u16_at, u32_at, le) = tiff_reader(bytes);
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let entry = |tag: u16| (0..count).map(|i| ifd + 2 + i * 12).find(|&at| u16_at(at) == Some(tag));
    // The photometric interpretation (one SHORT in the entry): 3 is a palette.
    let photometric = entry(262)?;
    if u16_at(photometric + 2) != Some(3) || u16_at(photometric + 8) != Some(3) {
        return None;
    }
    // SHORT values: in the entry when they fit in four bytes, else at the offset it holds.
    let shorts = |tag: u16| -> Option<Vec<u16>> {
        let at = entry(tag)?;
        if u16_at(at + 2) != Some(3) {
            return None;
        }
        let n = u32_at(at + 4)? as usize;
        let start = if n <= 2 { at + 8 } else { u32_at(at + 8)? as usize };
        (0..n).map(|i| u16_at(start + i * 2)).collect()
    };
    // A tag's first value, its default when it is missing; `None` when it is there but not SHORT.
    let first = |tag: u16, default: u16| if entry(tag).is_some() { shorts(tag)?.first().copied() } else { Some(default) };
    let (Some(bits), Some(samples), Some(planar)) = (first(258, 1), first(277, 1), first(284, 1)) else {
        return Some(Err(UNSUPPORTED.into()));
    };
    let samples = samples as usize;
    let map = shorts(320).unwrap_or_default();
    let supported = match (bits, samples) {
        (1 | 2 | 4 | 8, 1) => true,
        // Extra samples stored in planes of their own aren't read here.
        (8, s) => s > 1 && planar == 1,
        _ => false,
    };
    let n = 1usize << bits.min(15);
    if !supported || map.len() < 3 * n {
        return Some(Err(UNSUPPORTED.into()));
    }
    // The same file read as greyscale.
    let mut grey = bytes.to_vec();
    let value = photometric + 8;
    grey[value..value + 2].copy_from_slice(&if le { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() });
    let read = || -> Result<(u32, u32, Vec<u8>), String> {
        let mut limits = tiff::decoder::Limits::default();
        limits.decoding_buffer_size = MAX_DECODE_BYTES as usize;
        limits.intermediate_buffer_size = MAX_DECODE_BYTES as usize;
        let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(&grey)).map_err(|e| e.to_string())?.with_limits(limits);
        let (w, h) = decoder.dimensions().map_err(|e| e.to_string())?;
        if w as u64 * h as u64 * 4 > MAX_DECODE_BYTES {
            return Err("the image is too large".into());
        }
        match decoder.read_image().map_err(|e| e.to_string())? {
            tiff::decoder::DecodingResult::U8(data) => Ok((w, h, data)),
            _ => Err(UNSUPPORTED.into()),
        }
    };
    let (w, h, data) = match read() {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    let Some(mut pixmap) = Pixmap::new(w, h) else { return Some(Err("the image has no pixels".into())) };
    let row_bytes = (w as usize * bits as usize * samples).div_ceil(8);
    let colour = |i: usize| [(map[i] / 257) as u8, (map[n + i] / 257) as u8, (map[2 * n + i] / 257) as u8, 255];
    for (y, out) in pixmap.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
        let Some(row) = data.get(y * row_bytes..(y + 1) * row_bytes) else { return Some(Err(UNSUPPORTED.into())) };
        for (x, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let index = if bits == 8 {
                row[x * samples] as usize
            } else {
                let bit = x * bits as usize;
                ((row[bit / 8] >> (8 - bits as usize - bit % 8)) as usize) & (n - 1)
            };
            px.copy_from_slice(&colour(index));
        }
    }
    Some(Ok(pixmap))
}

/// `SkIcoCodec`'s choice of entry: the entries in file order, the one whose decoded pixels take the most bytes (the
/// first of equals), returned as an icon holding only that entry. PNG entries take their size and depth from their
/// header (one byte a pixel for 8-bit grey, eight for 16-bit, four otherwise), bitmap entries four bytes a pixel.
fn largest_icon_entry(bytes: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |i: usize| bytes.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let count = u16_at(4)? as usize;
    let mut entries: Vec<(usize, usize, usize)> = (0..count)
        .filter_map(|i| {
            let at = 6 + i * 16;
            Some((u32_at(at + 12)? as usize, u32_at(at + 8)? as usize, at))
        })
        .collect();
    entries.sort_by_key(|e| e.0);
    let mut best: Option<(u64, (usize, usize, usize))> = None;
    let mut read = 6 + count * 16;
    for (offset, size, at) in entries {
        if offset < read || offset >= bytes.len() || offset + size > bytes.len() {
            continue;
        }
        read = offset + size;
        let payload = &bytes[offset..offset + size];
        let pixels = if payload.starts_with(b"\x89PNG\r\n\x1a\n") && payload.len() >= 26 {
            let be = |i: usize| u32::from_be_bytes([payload[i], payload[i + 1], payload[i + 2], payload[i + 3]]) as u64;
            let (depth, colour) = (payload[24], payload[25]);
            let bpp = if depth == 16 { 8 } else if colour == 0 { 1 } else { 4 };
            be(16).saturating_mul(be(20)).saturating_mul(bpp)
        } else if payload.len() >= 12 {
            let w = i32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]).unsigned_abs() as u64;
            let h = i32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]).unsigned_abs() as u64 / 2;
            w.saturating_mul(h).saturating_mul(4)
        } else {
            continue;
        };
        if best.is_none_or(|(b, _)| pixels > b) {
            best = Some((pixels, (offset, size, at)));
        }
    }
    let (_, (offset, size, at)) = best?;
    let mut out = Vec::with_capacity(22 + size);
    out.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    out.extend_from_slice(&bytes[at..at + 12]);
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(&bytes[offset..offset + size]);
    Some(out)
}

/// Whether a TIFF's first image declares its alpha associated (premultiplied): `ExtraSamples` (tag 338) is 1.
fn tiff_alpha_is_associated(bytes: &[u8]) -> bool {
    let (u16_at, u32_at, _) = tiff_reader(bytes);
    let Some(ifd) = u32_at(4).map(|v| v as usize) else { return false };
    let Some(count) = u16_at(ifd) else { return false };
    (0..count as usize).any(|i| {
        let at = ifd + 2 + i * 12;
        // A SHORT value of one or two samples sits in the entry itself.
        u16_at(at) == Some(338) && u16_at(at + 2) == Some(3) && u32_at(at + 4).is_some_and(|n| (1..=2).contains(&n)) && u16_at(at + 8) == Some(1)
    })
}

/// Straight RGBA as Skia's image encoders unpremultiply (skcms).
pub(crate) fn unpremultiply_for_encoder(pixmap: &Pixmap) -> Vec<u8> {
    pixmap
        .data()
        .chunks_exact(4)
        .flat_map(|p| [unpremultiply_channel(p[0], p[3]), unpremultiply_channel(p[1], p[3]), unpremultiply_channel(p[2], p[3]), p[3]])
        .collect()
}

/// A PNG of premultiplied pixels, unpremultiplied as Skia's encoder does. The bytes differ from Skia's; the pixels
/// they hold are the same.
pub(crate) fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    let straight = unpremultiply_for_encoder(pixmap);
    let mut out = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(&mut out, &straight, pixmap.width(), pixmap.height(), image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1 x 1 PNG whose header says it is `width` x `height` (the header's CRC fixed up).
    fn png_claiming(width: u32, height: u32) -> Vec<u8> {
        png_claiming_depth(width, height, 8)
    }

    fn png_claiming_depth(width: u32, height: u32, depth: u8) -> Vec<u8> {
        let mut png = encode_png(&Pixmap::new(1, 1).unwrap()).unwrap();
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        png[24] = depth;
        let mut crc = !0u32;
        for &byte in &png[12..29] {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        png
    }

    #[test]
    fn an_image_over_the_decode_limit_does_not_open() {
        // 40000 x 40000 RGBA is 6.4 GB: the header reads, the limit refuses it before anything is allocated, also when
        // the file goes on to be read row by row (as a cut-off or 16-bit file is).
        assert!(decode_premultiplied(&png_claiming(40_000, 40_000)).is_err());
        assert!(decode_premultiplied(&png_claiming_depth(40_000, 40_000, 16)).is_err());
        assert!(decode_cut_png(&png_claiming(40_000, 40_000), true).is_none());
        // A header past what u64 holds is over the limit, not a panic.
        assert!(decode_premultiplied(&png_claiming_depth(u32::MAX, u32::MAX, 16)).is_err());
        // Under the limit the header is fine; the missing pixel data is what fails.
        assert!(decode_premultiplied(&png_claiming(300, 300)).is_err());
        assert!(decode_premultiplied(&png_claiming(1, 1)).is_ok());
    }

    /// An icon of PNG entries, each with the bit count its directory entry claims.
    fn icon(entries: &[(u32, u32, u16)]) -> Vec<u8> {
        let pngs: Vec<Vec<u8>> = entries.iter().map(|&(w, h, _)| encode_png(&Pixmap::new(w, h).unwrap()).unwrap()).collect();
        let mut out = vec![0, 0, 1, 0, entries.len() as u8, 0];
        let mut offset = 6 + 16 * entries.len();
        for (&(w, h, bits), png) in entries.iter().zip(&pngs) {
            out.extend_from_slice(&[w as u8, h as u8, 0, 0, 1, 0]);
            out.extend_from_slice(&bits.to_le_bytes());
            out.extend_from_slice(&(png.len() as u32).to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += png.len();
        }
        for png in pngs {
            out.extend_from_slice(&png);
        }
        out
    }

    #[test]
    fn an_icon_opens_at_its_largest_entry() {
        // The `image` crate alone would take the 10 x 10 entry for its larger declared bit count.
        let pixmap = decode_oriented(&icon(&[(10, 10, 32), (48, 48, 0)])).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (48, 48));
        let pixmap = decode_oriented(&icon(&[(48, 48, 32), (16, 16, 32), (48, 48, 32)])).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (48, 48));
    }

    /// A 1 x 1 uncompressed RGBA TIFF whose `ExtraSamples` is `extra` (1 associated, 2 unassociated alpha).
    fn tiff(pixel: [u8; 4], extra: u16) -> Vec<u8> {
        let mut out = b"II*\0".to_vec();
        out.extend_from_slice(&8u32.to_le_bytes());
        let tags: [(u16, u16, u32, u32); 10] = [
            (256, 3, 1, 1),
            (257, 3, 1, 1),
            (258, 3, 4, 134),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, 142),
            (277, 3, 1, 4),
            (278, 3, 1, 1),
            (279, 4, 1, 4),
            (338, 3, 1, extra as u32),
        ];
        out.extend_from_slice(&(tags.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in tags {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(out.len(), 134);
        out.extend_from_slice(&[8, 0, 8, 0, 8, 0, 8, 0]);
        out.extend_from_slice(&pixel);
        out
    }

    /// An icon entry whose PNG header claims the largest 16-bit image is measured without overflowing (found by
    /// fuzzing: `width * height * 8` overflowed `u64` and panicked a debug build).
    #[test]
    fn an_icon_entry_claiming_the_largest_png_does_not_overflow() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&u32::MAX.to_be_bytes());
        png.extend_from_slice(&u32::MAX.to_be_bytes());
        png.extend_from_slice(&[16, 6, 0, 0, 0]);
        let mut icon = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
        icon.extend_from_slice(&(png.len() as u32).to_le_bytes());
        icon.extend_from_slice(&22u32.to_le_bytes());
        icon.extend_from_slice(&png);
        assert!(largest_icon_entry(&icon).is_some());
    }

    #[test]
    fn a_tiff_with_associated_alpha_keeps_its_samples() {
        assert_eq!(decode_oriented(&tiff([100, 50, 25, 128], 2)).unwrap().data(), &[50, 25, 13, 128], "unassociated: premultiplied on open");
        assert_eq!(decode_oriented(&tiff([100, 50, 25, 128], 1)).unwrap().data(), &[100, 50, 25, 128], "associated: kept as stored");
    }

    #[test]
    fn a_png_keeps_its_pixels_whatever_its_exif_orientation() {
        // Skia's PNG codec reads no orientation, so C# opens a 30 x 10 PNG tagged "rotate 90" as 30 x 10.
        let png = encode_png(&Pixmap::new(30, 10).unwrap()).unwrap();
        let exif: [u8; 26] = [0x49, 0x49, 0x2A, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0];
        let mut chunk = (exif.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(b"eXIf");
        chunk.extend_from_slice(&exif);
        let mut crc = !0u32;
        for &byte in &chunk[4..] {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        chunk.extend_from_slice(&(!crc).to_be_bytes());
        // After the signature and the IHDR chunk (8 + 25 bytes).
        let tagged = [&png[..33], &chunk[..], &png[33..]].concat();
        let pixmap = decode_oriented(&tagged).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (30, 10));
    }

    /// A phone's photo (Display P3) keeps its colours, as sRGB; a project's layer is taken as it is.
    #[test]
    fn an_opened_picture_is_converted_from_its_profile() {
        use image::{ExtendedColorType, ImageEncoder};
        let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let encode = |samples: &[u8], kind| {
            let mut png = Vec::new();
            let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
            encoder.set_icc_profile(profile.clone()).unwrap();
            encoder.write_image(samples, 1, 1, kind).unwrap();
            png
        };
        let mut srgb = image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 100, 50, 255]));
        sharex_imaging::convert_icc_to_srgb(&mut srgb, &profile);
        assert_ne!(srgb.as_raw(), &[200, 100, 50, 255]);
        let png = encode(&[200, 100, 50, 255], ExtendedColorType::Rgba8);
        assert_eq!(decode_oriented(&png).unwrap().data(), srgb.as_raw().as_slice());
        assert_eq!(decode_premultiplied(&png).unwrap().data(), &[200, 100, 50, 255]);
        // One with 16-bit samples, which is read another way.
        let samples: Vec<u8> = [200u16, 100, 50].iter().flat_map(|c| (c * 257).to_ne_bytes()).collect();
        assert_eq!(decode_oriented(&encode(&samples, ExtendedColorType::Rgb16)).unwrap().data(), srgb.as_raw().as_slice());
    }

    #[test]
    fn opaque_and_transparent_pixels_round_trip() {
        let mut pixmap = Pixmap::new(3, 1).unwrap();
        pixmap.data_mut().copy_from_slice(&[10, 20, 30, 255, 0, 0, 0, 0, 40, 50, 60, 128]);
        let back = decode_premultiplied(&encode_png(&pixmap).unwrap()).unwrap();
        assert_eq!(&back.data()[..8], &pixmap.data()[..8]);
        assert_eq!(back.data()[11], 128);
    }
}
