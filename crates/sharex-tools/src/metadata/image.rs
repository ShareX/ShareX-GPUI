//! `ImageMetadataReader`: JPEG, PNG, GIF, BMP and ICO (TIFF and WebP go to
//! their readers), Photoshop resources and IPTC.
//!
//! The file is read through a `Source`: headers and metadata segments are read (each one capped at
//! `MAXIMUM_CHUNK`), and pixel data (PNG `IDAT`, the JPEG scan, GIF image data) is stepped over, never loaded.

use std::collections::BTreeMap;
use std::io;

use super::stream::Source;
use super::tiff::{read_icc, read_xmp};
use super::{Collector, MetadataFormat, V, be16, be32, decode_text, fmt, format_duration, latin1, le16, le32};

const MAXIMUM_CHUNK: usize = 32 * 1024 * 1024;

/// A BMP's file header (14 bytes) and the `BITMAPINFOHEADER` fields that are read (40 bytes).
const BMP_HEADER: usize = 54;

pub(super) fn read(path: &std::path::Path, format: MetadataFormat, c: &mut Collector) -> io::Result<()> {
    match format {
        MetadataFormat::Tiff => return super::tiff::read_file(path, c),
        MetadataFormat::WebP => return super::riff::read_webp(path, c),
        _ => {}
    }
    let mut s = Source::open(path)?;
    match format {
        MetadataFormat::Jpeg => read_jpeg(&mut s, c)?,
        MetadataFormat::Png => read_png(&mut s, c)?,
        MetadataFormat::Gif => read_gif(&mut s, c)?,
        MetadataFormat::Bmp => read_bmp(&s.bytes(BMP_HEADER)?, c),
        MetadataFormat::Icon => read_icon(&mut s, c)?,
        _ => {}
    }
    Ok(())
}

/// `TryReadJpegMarker`: skips to the next 0xFF, then fill bytes. `None` at the end of the file or at a stuffed
/// 0xFF 0x00.
pub(super) fn next_marker(s: &mut Source) -> io::Result<Option<u8>> {
    loop {
        match s.byte()? {
            None => return Ok(None),
            Some(0xFF) => break,
            Some(_) => {}
        }
    }
    loop {
        match s.byte()? {
            None => return Ok(None),
            Some(0xFF) => {}
            Some(m) => return Ok((m != 0).then_some(m)),
        }
    }
}

fn is_sof(m: u8) -> bool {
    matches!(m, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
}

fn jpeg_encoding(m: u8) -> String {
    match m {
        0xC0 => "Baseline DCT, Huffman coding",
        0xC1 => "Extended sequential DCT, Huffman coding",
        0xC2 => "Progressive DCT, Huffman coding",
        0xC3 => "Lossless, Huffman coding",
        0xC5 => "Differential sequential DCT, Huffman coding",
        0xC6 => "Differential progressive DCT, Huffman coding",
        0xC7 => "Differential lossless, Huffman coding",
        0xC9 => "Extended sequential DCT, arithmetic coding",
        0xCA => "Progressive DCT, arithmetic coding",
        0xCB => "Lossless, arithmetic coding",
        _ => return format!("SOF marker 0x{m:02X}"),
    }
    .into()
}

/// The segments whose content is read; the others are stepped over.
fn is_read_jpeg_segment(m: u8) -> bool {
    is_sof(m) || matches!(m, 0xE0 | 0xE1 | 0xE2 | 0xED | 0xEE | 0xFE)
}

/// Reads the segments up to the start of the scan, so the compressed image data is never read.
fn read_jpeg(src: &mut Source, c: &mut Collector) -> io::Result<()> {
    if src.bytes(2)? != [0xFF, 0xD8] {
        return Ok(());
    }
    let mut icc: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    let mut icc_count = 0u8;
    while let Some(m) = next_marker(src)? {
        if m == 0xD9 || m == 0xDA {
            break;
        }
        if m == 0x01 || (0xD0..=0xD7).contains(&m) {
            continue;
        }
        let len_bytes = src.bytes(2)?;
        if len_bytes.len() < 2 {
            break;
        }
        let len = be16(&len_bytes, 0) as i64 - 2;
        if len < 0 || len as usize > MAXIMUM_CHUNK || len as u64 > src.remaining() {
            break;
        }
        let segment = if is_read_jpeg_segment(m) {
            src.bytes(len as usize)?
        } else {
            src.skip(len as u64);
            Vec::new()
        };
        let s = segment.as_slice();
        if is_sof(m) && s.len() >= 6 {
            c.add("JPEG", "Encoding Process", jpeg_encoding(m));
            c.add("JPEG", "Bits Per Sample", s[0]);
            c.add_size("JPEG", be16(s, 3) as i64, be16(s, 1) as i64);
            c.add("JPEG", "Color Components", s[5]);
        } else if m == 0xE0 && s.starts_with(b"JFIF\0") && s.len() >= 14 {
            c.add("JFIF", "JFIF Version", format!("{}.{:02}", s[5], s[6]));
            c.add(
                "JFIF",
                "Resolution Unit",
                match s[7] {
                    1 => "inches",
                    2 => "centimeters",
                    _ => "none",
                },
            );
            c.add("JFIF", "X Resolution", be16(s, 8));
            c.add("JFIF", "Y Resolution", be16(s, 10));
            c.add("JFIF", "Thumbnail Size", format!("{} x {}", s[12], s[13]));
        } else if m == 0xE1 && s.starts_with(b"Exif\0\0") {
            super::tiff::read(&s[6..], c, "EXIF");
        } else if m == 0xE1 && s.starts_with(b"http://ns.adobe.com/xap/1.0/\0") {
            read_xmp(&s[29..], c);
        } else if m == 0xE2 && s.starts_with(b"ICC_PROFILE\0") && s.len() >= 14 {
            let seq = s[12];
            icc_count = icc_count.max(s[13]);
            if seq > 0 {
                icc.entry(seq).or_insert_with(|| s[14..].to_vec());
            }
        } else if m == 0xED && s.starts_with(b"Photoshop 3.0\0") {
            read_photoshop(&s[14..], c);
        } else if m == 0xEE && s.starts_with(b"Adobe") && s.len() >= 12 {
            c.add("Adobe", "DCT Encode Version", be16(s, 5));
            c.add(
                "Adobe",
                "Color Transform",
                match s[11] {
                    0 => V::from("Unknown (RGB or CMYK)"),
                    1 => V::from("YCbCr"),
                    2 => V::from("YCCK"),
                    v => V::from(v),
                },
            );
        } else if m == 0xFE {
            c.add("JPEG", "Comment", decode_text(s));
        }
    }
    if icc_count > 0 && icc.len() == icc_count as usize {
        let profile: Vec<u8> = icc.values().flatten().copied().collect();
        read_icc(&profile, c);
    }
    Ok(())
}

/// `TryDecompress` (zlib, at most 32 MiB).
fn inflate(b: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut z = flate2::read::ZlibDecoder::new(b);
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = z.read(&mut buf).ok()?;
        if n == 0 {
            return Some(out);
        }
        if out.len() + n > MAXIMUM_CHUNK {
            return None;
        }
        out.extend_from_slice(&buf[..n]);
    }
}

fn png_point(s: &[u8]) -> String {
    format!("{}, {}", fmt(be32(s, 0) as f64 / 100000.0, "0.#####"), fmt(be32(s, 4) as f64 / 100000.0, "0.#####"))
}

fn add_text(keyword: &str, value: &str, c: &mut Collector) {
    if keyword.eq_ignore_ascii_case("XML:com.adobe.xmp") {
        read_xmp(value.as_bytes(), c);
    } else {
        c.add("PNG Text", keyword, value);
    }
}

/// Reads the metadata chunks and steps over the rest (`IDAT` and anything unknown).
fn read_png(src: &mut Source, c: &mut Collector) -> io::Result<()> {
    src.seek(8);
    while src.remaining() >= 12 {
        let header = src.bytes(8)?;
        if header.len() < 8 {
            break;
        }
        let len = be32(&header, 0) as u64;
        let ty = super::ascii(&header[4..8]);
        if len > i32::MAX as u64 || len + 4 > src.remaining() {
            break;
        }
        let len = len as usize;
        let read = len <= MAXIMUM_CHUNK
            && matches!(
                ty.as_str(),
                "IHDR" | "pHYs" | "gAMA" | "sRGB" | "cHRM" | "cICP" | "tIME" | "tEXt" | "zTXt" | "iTXt" | "eXIf" | "iCCP" | "acTL"
            );
        let chunk = if read {
            src.bytes(len)?
        } else {
            src.skip(len as u64);
            Vec::new()
        };
        let s = chunk.as_slice();
        // The CRC.
        src.skip(4);
        match ty.as_str() {
            "IHDR" if s.len() == 13 => {
                c.add_size("PNG", be32(s, 0) as i32 as i64, be32(s, 4) as i32 as i64);
                c.add("PNG", "Bit Depth", s[8]);
                c.add(
                    "PNG",
                    "Color Type",
                    match s[9] {
                        0 => "Grayscale".to_string(),
                        2 => "Truecolor".to_string(),
                        3 => "Indexed color".to_string(),
                        4 => "Grayscale with alpha".to_string(),
                        6 => "Truecolor with alpha".to_string(),
                        v => format!("Unknown ({v})"),
                    },
                );
                c.add("PNG", "Interlace", if s[12] == 1 { "Adam7" } else { "None" });
            }
            "pHYs" if s.len() == 9 => {
                let (x, y) = (be32(s, 0), be32(s, 4));
                c.add("PNG", "Pixels Per Unit X", x);
                c.add("PNG", "Pixels Per Unit Y", y);
                c.add("PNG", "Pixel Units", if s[8] == 1 { "meters" } else { "unknown" });
                if s[8] == 1 {
                    c.add("PNG", "Resolution", format!("{} x {} DPI", fmt(x as f64 * 0.0254, "0.##"), fmt(y as f64 * 0.0254, "0.##")));
                }
            }
            "gAMA" if s.len() == 4 => c.add("PNG", "Gamma", be32(s, 0) as f64 / 100000.0),
            "sRGB" if s.len() == 1 => c.add(
                "PNG",
                "Rendering Intent",
                match s[0] {
                    0 => "Perceptual".to_string(),
                    1 => "Relative colorimetric".to_string(),
                    2 => "Saturation".to_string(),
                    3 => "Absolute colorimetric".to_string(),
                    v => v.to_string(),
                },
            ),
            "cHRM" if s.len() == 32 => {
                c.add("PNG", "White Point", png_point(&s[0..]));
                c.add("PNG", "Red Primary", png_point(&s[8..]));
                c.add("PNG", "Green Primary", png_point(&s[16..]));
                c.add("PNG", "Blue Primary", png_point(&s[24..]));
            }
            "cICP" if s.len() == 4 => {
                c.add("PNG", "Color Primaries", s[0]);
                c.add("PNG", "Transfer Characteristics", s[1]);
                c.add("PNG", "Matrix Coefficients", s[2]);
                c.add("PNG", "Video Full Range Flag", s[3]);
            }
            "tIME" if s.len() == 7 => {
                let year = be16(s, 0);
                if (1..=9999).contains(&year)
                    && let Some(t) = chrono::NaiveDate::from_ymd_opt(year as i32, s[2] as u32, s[3] as u32)
                        .and_then(|d| d.and_hms_opt(s[4] as u32, s[5] as u32, s[6] as u32))
                    {
                        c.add("PNG", "Modification Time", V::Utc(t));
                    }
            }
            "tEXt" | "zTXt" => {
                let Some(sep) = s.iter().position(|&b| b == 0).filter(|&p| p > 0) else { continue };
                let keyword = latin1(&s[..sep]);
                let mut value: Vec<u8> = s[sep + 1..].to_vec();
                if ty == "zTXt" {
                    if value.len() < 2 || value[0] != 0 {
                        continue;
                    }
                    let Some(v) = inflate(&value[1..]) else { continue };
                    value = v;
                }
                add_text(&keyword, &decode_text(&value), c);
            }
            "iTXt" => read_itxt(s, c),
            "eXIf" => super::tiff::read(s, c, "EXIF"),
            "iCCP" => {
                let Some(sep) = s.iter().position(|&b| b == 0).filter(|&p| p > 0) else { continue };
                if sep + 2 > s.len() || s[sep + 1] != 0 {
                    continue;
                }
                c.add("ICC Profile", "Profile Name", latin1(&s[..sep]));
                if let Some(p) = inflate(&s[sep + 2..]) {
                    read_icc(&p, c);
                }
            }
            "acTL" if s.len() == 8 => {
                c.add("PNG", "Animation Frames", be32(s, 0));
                let plays = be32(s, 4);
                c.add("PNG", "Animation Plays", if plays == 0 { V::from("Infinite") } else { V::from(plays) });
            }
            _ => {}
        }
        if ty == "IEND" {
            break;
        }
    }
    Ok(())
}

fn read_itxt(s: &[u8], c: &mut Collector) {
    let Some(kend) = s.iter().position(|&b| b == 0).filter(|&p| p > 0) else { return };
    if kend + 5 > s.len() {
        return;
    }
    let keyword = latin1(&s[..kend]);
    let mut p = kend + 1;
    let compressed = s[p] == 1;
    p += 1;
    if s[p] != 0 {
        return;
    }
    p += 1;
    let Some(lend) = s[p..].iter().position(|&b| b == 0) else { return };
    let language = super::ascii(&s[p..p + lend]);
    p += lend + 1;
    let Some(tend) = s[p..].iter().position(|&b| b == 0) else { return };
    p += tend + 1;
    let mut value = s[p..].to_vec();
    if compressed {
        let Some(v) = inflate(&value) else { return };
        value = v;
    }
    let tag = if language.trim().is_empty() { keyword } else { format!("{keyword} ({language})") };
    add_text(&tag, &String::from_utf8_lossy(&value), c);
}

/// A GIF extension's sub-blocks joined, at most `MAXIMUM_CHUNK` of them (the rest are stepped over).
fn sub_blocks(src: &mut Source) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    while src.remaining() > 0 {
        let size = src.byte()?.unwrap_or(0) as usize;
        if size == 0 {
            break;
        }
        if out.len() + size > MAXIMUM_CHUNK {
            src.skip(size as u64);
            skip_sub_blocks(src)?;
            break;
        }
        out.extend_from_slice(&src.bytes(size)?);
    }
    Ok(out)
}

/// A GIF's XMP. The packet is written as it is, not cut into sub-blocks: what steps over sub-blocks takes bytes of the
/// text for their sizes, and lands in the ramp from 0xFF down to 0 after it, whose every byte leads to the end. So the
/// size bytes are part of the text (legacy drops them, which leaves nothing that parses). Written as true sub-blocks,
/// without the ramp, their content is the packet.
fn xmp_packet(src: &mut Source) -> io::Result<Vec<u8>> {
    let mut whole = Vec::new();
    let mut content = Vec::new();
    while src.remaining() > 0 {
        let size = src.byte()?.unwrap_or(0);
        if size == 0 {
            break;
        }
        if content.len() + size as usize > MAXIMUM_CHUNK {
            src.skip(size as u64);
            skip_sub_blocks(src)?;
            break;
        }
        let block = src.bytes(size as usize)?;
        whole.push(size);
        whole.extend_from_slice(&block);
        content.extend_from_slice(&block);
    }
    let ramp = std::iter::once(1).chain((0..=u8::MAX).rev());
    let text = whole.len().saturating_sub(257);
    if whole.len() > 257 && whole[text..].iter().copied().eq(ramp) {
        whole.truncate(text);
        return Ok(whole);
    }
    Ok(content)
}

/// Steps over sub-blocks (image data and extensions that are not read) by their size bytes alone.

fn skip_sub_blocks(src: &mut Source) -> io::Result<()> {
    while src.remaining() > 0 {
        let size = src.byte()?.unwrap_or(0);
        if size == 0 {
            break;
        }
        src.skip(size as u64);
    }
    Ok(())
}

fn read_gif(src: &mut Source, c: &mut Collector) -> io::Result<()> {
    let d = src.bytes(13)?;
    if d.len() < 13 {
        return Ok(());
    }
    c.add("GIF", "Version", super::ascii(&d[3..6]));
    c.add_size("GIF", le16(&d, 6) as i64, le16(&d, 8) as i64);
    c.add("GIF", "Color Resolution", ((d[10] >> 4) & 7) + 1);
    c.add("GIF", "Background Color Index", d[11]);
    if d[10] & 0x80 != 0 {
        let table = 3usize << ((d[10] & 7) + 1);
        src.skip(table as u64);
        c.add("GIF", "Global Color Table", format!("{} colors", table / 3));
    }
    let mut frames: i32 = 0;
    let mut duration = 0.0f64;
    while src.remaining() > 0 {
        let Some(intro) = src.byte()? else { break };
        if intro == 0x3B {
            break;
        }
        if intro == 0x2C {
            if src.remaining() < 9 {
                break;
            }
            let desc = src.bytes(9)?;
            if desc.len() < 9 {
                break;
            }
            frames += 1;
            if desc[8] & 0x80 != 0 {
                src.skip(3u64 << ((desc[8] & 7) + 1));
            }
            if src.remaining() == 0 {
                break;
            }
            // The LZW minimum code size, then the image data.
            src.skip(1);
            skip_sub_blocks(src)?;
        } else if intro == 0x21 {
            let Some(label) = src.byte()? else { break };
            if label == 0xF9 {
                let size = src.byte()?.unwrap_or(0) as usize;
                let block = src.bytes(size)?;
                src.skip(1);
                if block.len() >= 3 {
                    duration += le16(&block, 1) as f64 / 100.0;
                }
            } else if label == 0xFF {
                let size = src.byte()?.unwrap_or(0) as usize;
                let app = super::ascii(&src.bytes(size)?);
                if app.starts_with("NETSCAPE2.0") {
                    let content = sub_blocks(src)?;
                    if content.len() >= 3 && content[0] == 1 {
                        let loops = le16(&content, 1);
                        c.add("GIF", "Animation Loop Count", if loops == 0 { V::from("Infinite") } else { V::from(loops) });
                    }
                } else if app.starts_with("XMP DataXMP") {
                    read_xmp(&xmp_packet(src)?, c);
                } else {
                    skip_sub_blocks(src)?;
                    c.add("GIF", "Application Extension", app);
                }
            } else if label == 0xFE {
                let content = sub_blocks(src)?;
                c.add("GIF", "Comment", decode_text(&content));
            } else {
                skip_sub_blocks(src)?;
            }
        } else {
            break;
        }
    }
    c.add("GIF", "Frame Count", frames);
    if duration > 0.0 {
        c.add("GIF", "Duration", format_duration(duration));
    }
    Ok(())
}

fn read_bmp(d: &[u8], c: &mut Collector) {
    if d.len() < 54 {
        return;
    }
    let dib = le32(d, 14);
    c.add(
        "BMP",
        "DIB Header",
        match dib {
            12 => "BITMAPCOREHEADER".to_string(),
            40 => "BITMAPINFOHEADER".to_string(),
            108 => "BITMAPV4HEADER".to_string(),
            124 => "BITMAPV5HEADER".to_string(),
            v => format!("{v} bytes"),
        },
    );
    if dib >= 40 {
        let w = le32(d, 18) as i32;
        let h = (le32(d, 22) as i32).unsigned_abs() as i64;
        c.add_size("BMP", w as i64, h);
        c.add("BMP", "Bits Per Pixel", le16(d, 28));
        c.add(
            "BMP",
            "Compression",
            match le32(d, 30) {
                0 => "Uncompressed".to_string(),
                1 => "RLE 8-bit".to_string(),
                2 => "RLE 4-bit".to_string(),
                3 => "Bit fields".to_string(),
                4 => "JPEG".to_string(),
                5 => "PNG".to_string(),
                6 => "Alpha bit fields".to_string(),
                v => format!("Unknown ({v})"),
            },
        );
        c.add("BMP", "Image Data Offset", le32(d, 10));
    }
}

fn read_icon(src: &mut Source, c: &mut Collector) -> io::Result<()> {
    let head = src.bytes(6)?;
    if head.len() < 6 {
        return Ok(());
    }
    let ty = le16(&head, 2);
    let count = le16(&head, 4);
    c.add("ICO", "Resource Type", if ty == 2 { "Cursor" } else { "Icon" });
    c.add("ICO", "Image Count", count);
    let dir = src.bytes(count.min(256) as usize * 16)?;
    for (i, e) in dir.as_chunks::<16>().0.iter().enumerate() {
        let w = if e[0] == 0 { 256 } else { e[0] as i32 };
        let h = if e[1] == 0 { 256 } else { e[1] as i32 };
        c.add("ICO", &format!("Image {}", i + 1), format!("{w} x {h}, {} colors, {} bpp, {} bytes", e[2], le16(e, 6), le32(e, 8)));
    }
    Ok(())
}

fn read_photoshop(d: &[u8], c: &mut Collector) {
    let mut pos = 0usize;
    while pos + 12 <= d.len() && &d[pos..pos + 4] == b"8BIM" {
        let id = be16(d, pos + 4);
        let name_len = d[pos + 6] as usize;
        let mut field = 1 + name_len;
        if field & 1 != 0 {
            field += 1;
        }
        let size_pos = pos + 6 + field;
        if size_pos + 4 > d.len() {
            break;
        }
        let size = be32(d, size_pos) as u64;
        let vpos = size_pos + 4;
        if size > i32::MAX as u64 || vpos as u64 + size > d.len() as u64 {
            break;
        }
        let v = &d[vpos..vpos + size as usize];
        if id == 0x0404 {
            read_iptc(v, c);
        } else if id == 0x0424 {
            read_xmp(v, c);
        }
        pos = vpos + size as usize + (size as usize & 1);
    }
}

fn read_iptc(d: &[u8], c: &mut Collector) {
    let name = |ds: u8| -> Option<&'static str> {
        Some(match ds {
            5 => "Object Name",
            7 => "Edit Status",
            10 => "Urgency",
            15 => "Category",
            20 => "Supplemental Category",
            25 => "Keywords",
            40 => "Special Instructions",
            55 => "Date Created",
            60 => "Time Created",
            65 => "Originating Program",
            70 => "Program Version",
            80 => "By-line",
            85 => "By-line Title",
            90 => "City",
            92 => "Sub-location",
            95 => "Province/State",
            100 => "Country Code",
            101 => "Country",
            103 => "Original Transmission Reference",
            105 => "Headline",
            110 => "Credit",
            115 => "Source",
            116 => "Copyright Notice",
            118 => "Contact",
            120 => "Caption/Abstract",
            122 => "Writer/Editor",
            _ => return None,
        })
    };
    let mut pos = 0;
    while pos + 5 <= d.len() {
        if d[pos] != 0x1C {
            pos += 1;
            continue;
        }
        let (record, ds) = (d[pos + 1], d[pos + 2]);
        let len = be16(d, pos + 3) as usize;
        pos += 5;
        if pos + len > d.len() {
            break;
        }
        if record == 2
            && let Some(n) = name(ds) {
                c.add("IPTC", n, decode_text(&d[pos..pos + len]));
            }
        pos += len;
    }
}
