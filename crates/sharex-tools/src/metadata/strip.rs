//! `MetadataStripper`: JPEG, PNG and GIF are rewritten without their metadata
//! segments (through a temporary file, keeping the creation time and
//! attributes); WebP, AVI, MP4/MOV, Matroska and ASF are edited in place,
//! metadata turned into padding of the same size (JUNK, free, Void, Padding).
//!
//! Neither way loads the file: the rewrites stream the kept bytes from the original into the temporary file, and
//! the in-place edits seek to the headers and overwrite the metadata.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};

use super::stream::Source;

use super::asf;
use super::iso;
use super::matroska;
use super::{MetadataError, MetadataFormat, ascii, be16, be32, detect, extension, file_name, le16, le32, le64};

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// `MetadataStripper.IsIsoVideoPath`.
pub fn is_iso_video_path(path: impl AsRef<std::path::Path>) -> bool {
    let path = path.as_ref();
    matches!(extension(path).to_lowercase().as_str(), ".mp4" | ".m4v" | ".mov" | ".3gp" | ".3g2" | ".mqv")
}

/// `MetadataStripper.Strip` (`MetadataService.StripMetadataAsync`).
pub fn strip(path: impl AsRef<std::path::Path>) -> Result<(), MetadataError> {
    let path = path.as_ref();
    if !path.is_file() {
        return Err(MetadataError::FileNotFound);
    }
    Ok(strip_detected(path)?)
}

fn strip_detected(path: &std::path::Path) -> io::Result<()> {
    match detect(path)? {
        MetadataFormat::Jpeg => rewrite(path, rewrite_jpeg),
        MetadataFormat::Png => rewrite(path, rewrite_png),
        MetadataFormat::Gif => rewrite(path, rewrite_gif),
        MetadataFormat::WebP => strip_webp(path),
        MetadataFormat::Avi => strip_avi(path),
        MetadataFormat::IsoBaseMedia if is_iso_video_path(path) => strip_iso(path),
        MetadataFormat::Matroska => strip_matroska(path),
        MetadataFormat::Asf => strip_asf(path),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Metadata stripping is not supported for {} files.", extension(path)),
        )),
    }
}

// ------------------------------------------------------------ rewriting

/// Where a rewrite puts the bytes it keeps. The first pass ([`Check`]) puts them nowhere: it checks the file's
/// structure and finds out whether anything would be removed, reading only headers and seeking over the rest. The
/// second ([`Keep`]) streams them into the temporary file. Neither holds the image in memory.
trait Out {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// The next `n` bytes of the source, kept as they are; fails when the file has fewer.
    fn copy(&mut self, src: &mut Source, n: u64) -> io::Result<()>;
}

struct Check;

impl Out for Check {
    fn put(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn copy(&mut self, src: &mut Source, n: u64) -> io::Result<()> {
        src.skip_exact(n)
    }
}

struct Keep<'a>(&'a mut dyn Write);

impl Out for Keep<'_> {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }
    fn copy(&mut self, src: &mut Source, n: u64) -> io::Result<()> {
        src.copy_to(&mut *self.0, n)
    }
}

/// A rewrite: the bytes to keep go to `out`; `true` when something was left out.
type Rewriter = fn(&mut Source, &mut dyn Out) -> io::Result<bool>;

fn rewrite(path: &std::path::Path, f: Rewriter) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| invalid("The file has no parent directory."))?;
    let mut src = Source::open(path)?;
    if !f(&mut src, &mut Check)? {
        return Ok(());
    }
    let meta = std::fs::metadata(path)?;
    let created = meta.created().ok();
    let tmp = dir.join(format!(".{}.{:032x}.tmp", file_name(path), unique()));
    let file = File::options().write(true).create_new(true).open(&tmp)?;
    let written = write_temporary(file, &mut src, f);
    // The original is let go before it is replaced.
    drop(src);
    let result = written.and_then(|()| {
        // A read-only file is not made writable first: replacing it fails, as legacy's `File.Replace` does.
        crate::sys::replace_file(&tmp, path)?;
        crate::sys::restore_file_times_and_attributes(path, created, &meta)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The second pass: the kept bytes streamed from the original into the temporary file.
fn write_temporary(file: File, src: &mut Source, f: Rewriter) -> io::Result<()> {
    let mut w = BufWriter::with_capacity(64 * 1024, file);
    src.seek(0);
    f(src, &mut Keep(&mut w))?;
    let file = w.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.sync_all()
}

fn unique() -> u128 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    t ^ ((std::process::id() as u128) << 64)
}

/// The orientation an EXIF segment gives (tag 0x0112 of its first directory), when the picture has to be turned or
/// mirrored to stand upright (2 to 8).
fn exif_orientation(segment: &[u8]) -> Option<u8> {
    let tiff = segment.strip_prefix(b"Exif\0\0")?;
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| tiff.get(at..at.checked_add(2)?).map(|b| if little { le16(b, 0) } else { be16(b, 0) });
    let first = tiff.get(4..8).map(|b| if little { le32(b, 0) } else { be32(b, 0) })? as usize;
    let entry = (0..usize::from(u16_at(first)?)).map(|i| first + 2 + i * 12).find(|&at| u16_at(at) == Some(0x0112))?;
    u16_at(entry + 8).filter(|v| (2..=8).contains(v)).map(|v| v as u8)
}

/// An EXIF segment, marker and length included, that says nothing but the orientation.
fn orientation_segment(orientation: u8) -> [u8; 36] {
    let mut out = *b"\xFF\xE1\0\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\0\0\0\0\0\0\0\0";
    out[28] = orientation;
    out
}

/// `RewriteJpeg`: the segments before the scan are walked; APP1 (EXIF, XMP), APP13 (IPTC) and comments are left
/// out, and from the start of the scan the rest of the file is copied as it is. The orientation stays, alone in an EXIF
/// segment of its own: without it a phone's photo lies on its side.
fn rewrite_jpeg(src: &mut Source, out: &mut dyn Out) -> io::Result<bool> {
    let mut signature = [0u8; 2];
    if src.len() < 2 {
        return Err(invalid("Invalid JPEG header."));
    }
    src.read_exact(&mut signature)?;
    if signature != [0xFF, 0xD8] {
        return Err(invalid("Invalid JPEG header."));
    }
    out.put(&signature)?;
    let (mut changed, mut oriented) = (false, false);
    while let Some(m) = super::image::next_marker(src)? {
        if m == 0xD9 {
            out.put(&[0xFF, m])?;
            return Ok(changed);
        }
        if m == 0x01 || (0xD0..=0xD7).contains(&m) {
            out.put(&[0xFF, m])?;
            continue;
        }
        if src.remaining() < 2 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        let mut len_bytes = [0u8; 2];
        src.read_exact(&mut len_bytes)?;
        let len = be16(&len_bytes, 0) as i64 - 2;
        if len < 0 || len as u64 > src.remaining() {
            return Err(invalid("Invalid JPEG segment length."));
        }
        let len = len as u64;
        if m == 0xE1 {
            let segment = src.bytes(len as usize)?;
            let kept = exif_orientation(&segment).filter(|_| !oriented).map(orientation_segment);
            if let Some(kept) = &kept {
                oriented = true;
                out.put(kept)?;
            }
            changed |= kept.is_none_or(|kept| kept[4..] != segment[..]);
        } else if matches!(m, 0xED | 0xFE) {
            changed = true;
            src.skip(len);
        } else {
            out.put(&[0xFF, m])?;
            out.put(&len_bytes)?;
            out.copy(src, len)?;
        }
        if m == 0xDA {
            let rest = src.remaining();
            out.copy(src, rest)?;
            return Ok(changed);
        }
    }
    Err(invalid("JPEG end marker was not found."))
}

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// `RewritePng`: every chunk but eXIf, the text chunks and tIME is copied, header, data and CRC as they are.
fn rewrite_png(src: &mut Source, out: &mut dyn Out) -> io::Result<bool> {
    let mut signature = [0u8; 8];
    if src.len() < 8 {
        return Err(invalid("Invalid PNG header."));
    }
    src.read_exact(&mut signature)?;
    if signature != PNG_SIGNATURE {
        return Err(invalid("Invalid PNG header."));
    }
    out.put(&signature)?;
    let mut changed = false;
    while src.remaining() >= 12 {
        let mut header = [0u8; 8];
        src.read_exact(&mut header)?;
        let size = be32(&header, 0) as u64;
        let ty = ascii(&header[4..8]);
        // The data and its four-byte CRC.
        if size + 4 > src.remaining() {
            return Err(invalid("Invalid PNG chunk length."));
        }
        if matches!(ty.as_str(), "eXIf" | "tEXt" | "zTXt" | "iTXt" | "tIME") {
            changed = true;
            src.skip(size + 4);
        } else {
            out.put(&header)?;
            out.copy(src, size + 4)?;
        }
        if ty == "IEND" {
            return Ok(changed);
        }
    }
    Err(invalid("PNG end chunk was not found."))
}

/// Steps over GIF sub-blocks by their size bytes; fails at the end of the file.
fn skip_gif_sub_blocks(src: &mut Source) -> io::Result<()> {
    loop {
        let n = src.byte_exact()?;
        if n == 0 {
            return Ok(());
        }
        src.skip(n as u64);
    }
}

fn copy_gif_sub_blocks(src: &mut Source, out: &mut dyn Out) -> io::Result<()> {
    loop {
        let n = src.byte_exact()?;
        out.put(&[n])?;
        if n == 0 {
            return Ok(());
        }
        out.copy(src, n as u64)?;
    }
}

/// `RewriteGif`: comments, plain text and XMP extensions are left out; the image data is copied a sub-block at a
/// time.
fn rewrite_gif(src: &mut Source, out: &mut dyn Out) -> io::Result<bool> {
    let mut header = [0u8; 13];
    src.read_exact(&mut header)?;
    if &header[..6] != b"GIF87a" && &header[..6] != b"GIF89a" {
        return Err(invalid("Invalid GIF header."));
    }
    out.put(&header)?;
    if header[10] & 0x80 != 0 {
        out.copy(src, 3 << ((header[10] & 7) + 1))?;
    }
    let mut changed = false;
    while src.remaining() > 0 {
        let intro = src.byte_exact()?;
        match intro {
            0x3B => {
                out.put(&[intro])?;
                return Ok(changed);
            }
            0x2C => {
                out.put(&[intro])?;
                let mut desc = [0u8; 9];
                src.read_exact(&mut desc)?;
                out.put(&desc)?;
                if desc[8] & 0x80 != 0 {
                    out.copy(src, 3 << ((desc[8] & 7) + 1))?;
                }
                // The LZW minimum code size.
                out.put(&[src.byte_exact()?])?;
                copy_gif_sub_blocks(src, out)?;
            }
            0x21 => {
                let label = src.byte_exact()?;
                if label == 0xFE || label == 0x01 {
                    // The first block is a sub-block like the rest, so walking the sub-blocks also handles an empty
                    // extension, whose first size byte is already the terminator (legacy's `SkipGifExtension`
                    // reads one block too many there).
                    skip_gif_sub_blocks(src)?;
                    changed = true;
                } else if label == 0xFF {
                    let size = src.byte_exact()?;
                    let mut id = [0u8; 255];
                    let id = &mut id[..size as usize];
                    src.read_exact(id)?;
                    if ascii(id).starts_with("XMP DataXMP") {
                        skip_gif_sub_blocks(src)?;
                        changed = true;
                    } else {
                        out.put(&[0x21, label, size])?;
                        out.put(id)?;
                        copy_gif_sub_blocks(src, out)?;
                    }
                } else {
                    out.put(&[0x21, label])?;
                    copy_gif_sub_blocks(src, out)?;
                }
            }
            _ => return Err(invalid("Invalid GIF block.")),
        }
    }
    Err(invalid("GIF trailer was not found."))
}

// ------------------------------------------------------------ in place

fn write_zeros(f: &mut File, mut count: u64) -> io::Result<()> {
    let zeros = [0u8; 64 * 1024];
    while count > 0 {
        let n = count.min(zeros.len() as u64) as usize;
        f.write_all(&zeros[..n])?;
        count -= n as u64;
    }
    Ok(())
}

fn read8(f: &mut File, at: u64) -> io::Result<[u8; 8]> {
    let mut h = [0u8; 8];
    f.seek(SeekFrom::Start(at))?;
    f.read_exact(&mut h)?;
    Ok(h)
}

/// `OverwriteRiffChunkAsJunk`.
fn riff_junk(f: &mut File, offset: u64, total: u64) -> io::Result<()> {
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(b"JUNK")?;
    f.seek(SeekFrom::Start(offset + 8))?;
    write_zeros(f, total - 8)
}

fn strip_webp(path: &std::path::Path) -> io::Result<()> {
    let mut f = crate::sys::open_exclusive(path)?;
    let len = f.metadata()?.len();
    let mut ranges = Vec::new();
    let mut flags_offset = None;
    let mut pos = 12u64;
    while len.saturating_sub(pos) >= 8 {
        let h = read8(&mut f, pos)?;
        let ty = ascii(&h[..4]);
        let size = le32(&h, 4) as u64;
        let padded = size + (size & 1);
        let Some(end) = (pos + 8).checked_add(padded).filter(|&end| end <= len) else {
            return Err(invalid("Invalid WebP chunk length."));
        };
        if ty == "EXIF" || ty == "XMP " {
            ranges.push((pos, 8 + padded));
        } else if ty == "VP8X" && size >= 1 {
            flags_offset = Some(pos + 8);
        }
        pos = end;
    }
    for &(o, t) in &ranges {
        riff_junk(&mut f, o, t)?;
    }
    if let Some(fo) = flags_offset
        && !ranges.is_empty() {
            let mut b = [0u8; 1];
            f.seek(SeekFrom::Start(fo))?;
            f.read_exact(&mut b)?;
            f.seek(SeekFrom::Start(fo))?;
            f.write_all(&[b[0] & !0x0C])?;
        }
    f.sync_all()
}

fn strip_avi(path: &std::path::Path) -> io::Result<()> {
    let mut f = crate::sys::open_exclusive(path)?;
    let len = f.metadata()?.len();
    let mut ranges = Vec::new();
    avi_info_ranges(&mut f, 12, len, &mut ranges, 0)?;
    for (o, t) in ranges {
        riff_junk(&mut f, o, t)?;
    }
    f.sync_all()
}

fn avi_info_ranges(f: &mut File, start: u64, end: u64, ranges: &mut Vec<(u64, u64)>, depth: u32) -> io::Result<()> {
    if depth > super::MAXIMUM_DEPTH {
        return Err(invalid("The AVI's lists are nested too deeply."));
    }
    let mut pos = start;
    while pos + 8 <= end {
        let h = read8(f, pos)?;
        let ty = ascii(&h[..4]);
        let size = le32(&h, 4) as u64;
        let chunk_end = pos + 8 + size;
        let next = chunk_end + (size & 1);
        if chunk_end > end {
            return Err(invalid("Invalid AVI chunk length."));
        }
        if ty == "LIST" && size >= 4 {
            let mut list = [0u8; 4];
            f.read_exact(&mut list)?;
            if &list == b"INFO" {
                ranges.push((pos, 8 + size + (size & 1)));
            } else if &list == b"hdrl" || &list == b"odml" {
                avi_info_ranges(f, pos + 12, chunk_end, ranges, depth + 1)?;
            }
        }
        pos = next;
    }
    Ok(())
}

/// The `uuid` box Adobe's programs keep a video's XMP in, beside `moov`.
const XMP_UUID: [u8; 16] = [0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC];

fn strip_iso(path: &std::path::Path) -> io::Result<()> {
    let mut f = crate::sys::open_exclusive(path)?;
    let len = f.metadata()?.len();
    let mut ranges = Vec::new();
    let mut pos = 0u64;
    while pos + 8 <= len {
        let Some((ty, payload, size, next)) = iso::file_box(&mut f, pos, len)? else { break };
        if ty == "moov" {
            iso_ranges(&mut f, payload, next, "moov", &mut ranges, 0)?;
        } else if ty == "uuid" && size >= 16 && super::read_at(&mut f, payload, 16)? == XMP_UUID {
            ranges.push((pos, payload, size));
        }
        pos = next;
    }
    for (offset, payload, size) in ranges {
        f.seek(SeekFrom::Start(offset + 4))?;
        f.write_all(b"free")?;
        f.seek(SeekFrom::Start(payload))?;
        write_zeros(&mut f, size)?;
    }
    f.sync_all()
}

/// Where the metadata boxes are: the offset of each, of its content, and the size of that.
fn iso_ranges(f: &mut File, start: u64, end: u64, parent: &str, ranges: &mut Vec<(u64, u64, u64)>, depth: u32) -> io::Result<()> {
    if depth > super::MAXIMUM_DEPTH {
        return Err(invalid("The file's boxes are nested too deeply."));
    }
    let mut pos = start;
    while pos + 8 <= end {
        let Some((ty, payload, size, next)) = iso::file_box(f, pos, end)? else { break };
        if ty == "udta" || (ty == "meta" && (parent == "moov" || parent == "trak")) {
            ranges.push((pos, payload, size));
        } else if ty == "moov" || ty == "trak" {
            iso_ranges(f, payload, next, &ty, ranges, depth + 1)?;
        }
        pos = next;
    }
    Ok(())
}

fn strip_matroska(path: &std::path::Path) -> io::Result<()> {
    let mut f = crate::sys::open_exclusive(path)?;
    let len = f.metadata()?.len();
    let Some((_, segment)) = matroska::find_segment(&mut f, len) else { return Ok(()) };
    let seg_end = if segment.unknown { len } else { segment.end() };
    let mut ranges = Vec::new();
    let mut pos = segment.payload;
    while pos < seg_end {
        let Some(e) = matroska::header_at(&mut f, pos, seg_end) else { break };
        if e.id == 0x1254_C367 {
            ranges.push(e);
        } else if !e.unknown && e.id == 0x1549_A966 {
            leaf_ranges(&mut f, &e, &[0x7BA9, 0x4461, 0x4D80, 0x5741, 0x7384, 0x3C83AB, 0x3E83BB], &mut ranges);
        } else if !e.unknown && e.id == 0x1654_AE6B {
            let mut p = e.payload;
            while p < e.end() {
                let Some(track) = matroska::header_at(&mut f, p, e.end()) else { break };
                if track.id == 0xAE && !track.unknown {
                    leaf_ranges(&mut f, &track, &[0x536E], &mut ranges);
                }
                if track.unknown {
                    break;
                }
                p = track.end();
            }
        }
        if e.unknown {
            break;
        }
        pos = e.end();
    }
    for e in ranges {
        void(&mut f, &e)?;
    }
    f.sync_all()
}

fn leaf_ranges(f: &mut File, parent: &matroska::Element, ids: &[u64], ranges: &mut Vec<matroska::Element>) {
    let mut p = parent.payload;
    while p < parent.end() {
        let Some(child) = matroska::header_at(f, p, parent.end()) else { break };
        if ids.contains(&child.id) {
            ranges.push(child);
        }
        if child.unknown {
            break;
        }
        p = child.end();
    }
}

/// `OverwriteAsEbmlVoid`: a Void element (0xEC) of the same total size.
fn void(f: &mut File, e: &matroska::Element) -> io::Result<()> {
    let total = e.total() as i64;
    let mut width = 1u32;
    let payload = loop {
        let payload = total - 1 - width as i64;
        let max = if width == 8 { (1u64 << 56) - 2 } else { (1u64 << (width * 7)) - 2 };
        if payload >= 0 && payload as u64 <= max {
            break payload as u64;
        }
        width += 1;
        if width > 8 {
            return Err(invalid("Matroska element is too large to replace with Void."));
        }
    };
    let mut header = vec![0xECu8];
    let encoded = payload | (1u64 << (width * 7));
    for i in (0..width).rev() {
        header.push((encoded >> (i * 8)) as u8);
    }
    f.seek(SeekFrom::Start(e.offset))?;
    f.write_all(&header)?;
    write_zeros(f, payload)
}

fn strip_asf(path: &std::path::Path) -> io::Result<()> {
    let mut f = crate::sys::open_exclusive(path)?;
    let len = f.metadata()?.len();
    let mut head = [0u8; 30];
    f.read_exact(&mut head)?;
    if head[..16] != asf::HEADER {
        return Ok(());
    }
    let header_end = le64(&head, 16).min(len);
    let count = le32(&head, 24);
    let mut ranges = Vec::new();
    let mut pos = 30u64;
    let mut i = 0;
    while i < count && pos + 24 <= header_end {
        let mut h = [0u8; 24];
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut h)?;
        let size = le64(&h, 16);
        if size < 24 || size > i64::MAX as u64 || pos + size > header_end {
            break;
        }
        let id = &h[..16];
        if id == asf::CONTENT_DESCRIPTION || id == asf::EXTENDED_CONTENT_DESCRIPTION {
            ranges.push((pos, size));
        } else if id == asf::HEADER_EXTENSION && size - 24 >= 22 {
            let mut sz = [0u8; 4];
            f.seek(SeekFrom::Start(pos + 24 + 18))?;
            f.read_exact(&mut sz)?;
            let ext = u32::from_le_bytes(sz) as u64;
            let mut p = pos + 24 + 22;
            let end = (p + ext).min(pos + size);
            while p + 24 <= end {
                let mut eh = [0u8; 24];
                f.seek(SeekFrom::Start(p))?;
                f.read_exact(&mut eh)?;
                let es = le64(&eh, 16);
                if es < 24 || es > i64::MAX as u64 || p + es > end {
                    break;
                }
                if eh[..16] == asf::METADATA || eh[..16] == asf::METADATA_LIBRARY {
                    ranges.push((p, es));
                }
                p += es;
            }
        }
        pos += size;
        i += 1;
    }
    for (o, size) in ranges {
        f.seek(SeekFrom::Start(o))?;
        f.write_all(&asf::PADDING)?;
        f.seek(SeekFrom::Start(o + 24))?;
        write_zeros(&mut f, size - 24)?;
    }
    f.sync_all()
}
