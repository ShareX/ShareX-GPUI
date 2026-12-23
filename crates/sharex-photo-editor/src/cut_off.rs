//! BMP and GIF files cut off part way, opened as `SkiaImageHelpers.Decode` opens them (#923): Skia's codecs return
//! `IncompleteInput` and keep what they decoded, and `SkCodec` fills the rest with transparent pixels.
//!
//! - **BMP** (`SkBmpCodec`): the codec exists once the headers (and the bit masks a 40-byte header keeps after it) are
//!   read; decoding then needs the whole colour table and the data offset. Uncompressed and bit-field files keep the
//!   complete rows read (the bottom ones for a bottom-up file); RLE files keep every pixel set before the data ran out.
//! - **GIF** (Skia's Wuffs codec): the codec exists once the first frame's position and size are read; its pixels go
//!   in as each LZW code arrives, and the first rows of an interlaced first frame are copied down over the rows later
//!   passes fill (unless the frame has a transparent colour), as Wuffs does.
//!
//! A complete file is left to the `image` crate, except RLE BMPs, which always decode here.

use tiny_skia::Pixmap;

use crate::codec::{MAX_DECODE_BYTES, TOO_LARGE};

const CUT: &str = "the file is cut off before its image data";

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32)
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A transparent pixmap of `w` x `h`, or an error past the decode limit.
fn canvas(w: u32, h: u32) -> Result<Pixmap, String> {
    if w as u64 * h as u64 * 4 > MAX_DECODE_BYTES {
        return Err(TOO_LARGE.into());
    }
    Pixmap::new(w, h).ok_or_else(|| "the image has no pixels".into())
}

// --- BMP -------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BmpFormat {
    Standard,
    Masks,
    Rle,
}

/// What `SkBmpCodec::ReadHeader` reads.
#[derive(Debug)]
struct BmpHeader {
    width: u32,
    height: u32,
    top_down: bool,
    bpp: u32,
    format: BmpFormat,
    /// Colour table entries to read (0 for all), and their size.
    num_colors: u32,
    bytes_per_color: usize,
    /// Where the pixel data starts, and where the headers and masks end.
    offset: usize,
    headers_end: usize,
}

enum Header {
    /// The file ends inside the headers.
    Cut,
    /// Skia refuses the headers.
    Invalid,
    Read(BmpHeader),
}

/// `SkBmpCodec::ReadHeader` for a BMP file (not one inside an icon).
fn bmp_header(bytes: &[u8]) -> Header {
    let (Some(total), Some(offset), Some(info)) = (le32(bytes, 2), le32(bytes, 10), le32(bytes, 14)) else { return Header::Cut };
    if offset < 14 + 12 || info < 12 {
        return Header::Invalid;
    }
    // The header kinds by size: 12 is OS/2 1.x; 40, 52, 56, 108 and 124 are the Windows ones; the other sizes Skia
    // knows are OS/2 2.x.
    let known = matches!(info, 12..=15 | 16 | 20 | 24 | 28 | 32 | 36 | 40 | 42 | 46 | 48 | 52 | 56 | 60 | 64 | 108 | 124);
    if !known {
        return Header::Invalid;
    }
    let info_end = 14 + info as usize;
    if bytes.len() < info_end {
        return Header::Cut;
    }
    let os2_v1 = info < 16;
    let (width, height, bpp, compression, num_colors, bytes_per_color) = if os2_v1 {
        (le16(bytes, 18).unwrap() as i32, le16(bytes, 20).unwrap() as i32, le16(bytes, 24).unwrap(), 0, 0, 3)
    } else {
        let remaining = info - 4;
        let compression = if remaining >= 16 { le32(bytes, 30).unwrap() } else { 0 };
        let colors = if remaining >= 32 { le32(bytes, 46).unwrap() } else { 0 };
        (le32(bytes, 18).unwrap() as i32, le32(bytes, 22).unwrap() as i32, le16(bytes, 28).unwrap(), compression, colors, 4)
    };
    if height == i32::MIN {
        return Header::Invalid;
    }
    let top_down = height < 0;
    let (width, height) = (width, height.abs());
    if width <= 0 || height <= 0 || width >= 1 << 16 || height >= 1 << 16 {
        return Header::Invalid;
    }
    let mut bpp = bpp;
    let mut mask_bytes = 0;
    let format = match compression {
        0 if bpp == 16 => BmpFormat::Masks,
        0 => BmpFormat::Standard,
        1 => {
            bpp = 8;
            BmpFormat::Rle
        }
        2 => {
            bpp = 4;
            BmpFormat::Rle
        }
        3 | 6 => match info {
            40 => {
                mask_bytes = 12;
                if bytes.len() < info_end + 12 {
                    return Header::Cut;
                }
                BmpFormat::Masks
            }
            52 | 56 | 108 | 124 => BmpFormat::Masks,
            _ => return Header::Invalid,
        },
        4 if bpp == 24 => BmpFormat::Rle,
        _ => return Header::Invalid,
    };
    let headers_end = info_end + mask_bytes;
    if (offset as usize) < headers_end {
        return Header::Invalid;
    }
    match format {
        BmpFormat::Standard if !matches!(bpp, 1 | 2 | 4 | 8 | 24 | 32) => return Header::Invalid,
        BmpFormat::Masks if !matches!(bpp, 16 | 24 | 32) => return Header::Invalid,
        // A bit-field codec skips to the pixel data as it is made.
        BmpFormat::Masks if bytes.len() < offset as usize => return Header::Cut,
        BmpFormat::Rle if total <= offset => return Header::Invalid,
        _ => {}
    }
    Header::Read(BmpHeader {
        width: width as u32,
        height: height as u32,
        top_down,
        bpp,
        format,
        num_colors,
        bytes_per_color,
        offset: offset as usize,
        headers_end,
    })
}

/// Whether a BMP's header asks for more than the decode limit (at four bytes a pixel).
pub(crate) fn bmp_over_limit(bytes: &[u8]) -> bool {
    let (w, h) = match le32(bytes, 14) {
        Some(12..=15) => (le16(bytes, 18).map(|v| v as u64), le16(bytes, 20).map(|v| v as u64)),
        Some(_) => (le32(bytes, 18).map(|v| (v as i32).unsigned_abs() as u64), le32(bytes, 22).map(|v| (v as i32).unsigned_abs() as u64)),
        None => (None, None),
    };
    matches!((w, h), (Some(w), Some(h)) if w * h * 4 > MAX_DECODE_BYTES)
}

/// A BMP as Skia opens it when it is cut off or RLE-compressed; `None` for a complete uncompressed or bit-field file
/// (or one Skia refuses), which `decode_whole` reads as it is. A cut uncompressed file is padded to its full length,
/// read by `decode_whole`, and the rows past the data cleared.
pub(crate) fn decode_bmp(bytes: &[u8], decode_whole: impl Fn(&[u8]) -> Result<Pixmap, String>) -> Option<Result<Pixmap, String>> {
    let header = match bmp_header(bytes) {
        Header::Cut => return Some(Err(CUT.into())),
        Header::Invalid => return None,
        Header::Read(header) => header,
    };
    if bmp_over_limit(bytes) {
        return Some(Err(TOO_LARGE.into()));
    }
    let colors = if header.format != BmpFormat::Masks && header.bpp <= 8 {
        let max = 1u32 << header.bpp;
        if header.num_colors == 0 { max } else { header.num_colors.min(max) }
    } else {
        0
    } as usize;
    let table_end = header.headers_end + colors * header.bytes_per_color;
    // The colour table, then the skip to the pixel data (an offset inside the table is an error).
    if header.format != BmpFormat::Masks {
        if header.offset < table_end {
            return None;
        }
        if bytes.len() < header.offset {
            return Some(Err(CUT.into()));
        }
    }
    let (w, h) = (header.width as usize, header.height as usize);
    if header.format == BmpFormat::Rle {
        // At least one byte of RLE data.
        if bytes.len() <= header.offset {
            return Some(Err(CUT.into()));
        }
        let mut table = [[0u8, 0, 0, 255]; 256];
        for (i, entry) in table.iter_mut().enumerate().take(colors) {
            let at = header.headers_end + i * header.bytes_per_color;
            *entry = [bytes[at + 2], bytes[at + 1], bytes[at], 255];
        }
        return Some(canvas(header.width, header.height).map(|mut pixmap| {
            decode_rle(&bytes[header.offset..], &header, &table, &mut pixmap);
            pixmap
        }));
    }
    let row_bytes = (w * header.bpp as usize).div_ceil(32) * 4;
    let rows = ((bytes.len() - header.offset) / row_bytes).min(h);
    if rows == h {
        return None;
    }
    let mut padded = bytes.to_vec();
    padded.resize(header.offset + row_bytes * h, 0);
    let mut pixmap = match decode_whole(&padded) {
        Ok(pixmap) if (pixmap.width() as usize, pixmap.height() as usize) == (w, h) => pixmap,
        Ok(_) => return Some(Err("the image decoded to another size".into())),
        Err(e) => return Some(Err(e)),
    };
    // The rows read are the first ones stored: the top of a top-down file, the bottom of a bottom-up one.
    let clear = if header.top_down { rows..h } else { 0..h - rows };
    pixmap.data_mut()[clear.start * w * 4..clear.end * w * 4].fill(0);
    Some(Ok(pixmap))
}

/// `SkBmpRLECodec::decodeRLE`: the pixels set before the data ends (or an end-of-bitmap code), the rest left
/// transparent. An absolute run is drawn only once all its bytes are there.
fn decode_rle(data: &[u8], header: &BmpHeader, table: &[[u8; 4]; 256], pixmap: &mut Pixmap) {
    let (width, height) = (header.width as usize, header.height as usize);
    let stride = width * 4;
    let pixels = pixmap.data_mut();
    let mut set = |x: usize, y: usize, rgba: [u8; 4]| {
        let row = if header.top_down { y } else { height - 1 - y };
        pixels[row * stride + x * 4..][..4].copy_from_slice(&rgba);
    };
    let (mut x, mut y, mut at) = (0usize, 0usize, 0usize);
    let left = |at: usize| data.len().saturating_sub(at);
    loop {
        if y >= height || left(at) < 2 {
            return;
        }
        let (flag, task) = (data[at], data[at + 1]);
        at += 2;
        if flag == 0 {
            match task {
                0 => {
                    x = 0;
                    y += 1;
                }
                1 => return,
                2 => {
                    if left(at) < 2 {
                        return;
                    }
                    x += data[at] as usize;
                    y += data[at + 1] as usize;
                    at += 2;
                    if x > width {
                        return;
                    }
                }
                n => {
                    let mut n = n as usize;
                    let bytes = (n * header.bpp as usize).div_ceil(8);
                    if left(at) < bytes.next_multiple_of(2) {
                        return;
                    }
                    while n > 0 && x < width {
                        match header.bpp {
                            4 => {
                                let v = data[at];
                                at += 1;
                                set(x, y, table[(v >> 4) as usize]);
                                x += 1;
                                n -= 1;
                                if n != 0 {
                                    // Skia sets the second pixel even past the row's end.
                                    if x < width {
                                        set(x, y, table[(v & 15) as usize]);
                                    }
                                    x += 1;
                                    n -= 1;
                                }
                            }
                            8 => {
                                set(x, y, table[data[at] as usize]);
                                at += 1;
                                x += 1;
                                n -= 1;
                            }
                            _ => {
                                set(x, y, [data[at + 2], data[at + 1], data[at], 255]);
                                at += 3;
                                x += 1;
                                n -= 1;
                            }
                        }
                    }
                    if !bytes.is_multiple_of(2) {
                        at += 1;
                    }
                }
            }
        } else {
            let end = (x + flag as usize).min(width);
            if header.bpp == 24 {
                if left(at) < 2 {
                    return;
                }
                let rgba = [data[at + 1], data[at], task, 255];
                at += 2;
                while x < end {
                    set(x, y, rgba);
                    x += 1;
                }
            } else {
                let indices = if header.bpp == 4 { [task >> 4, task & 15] } else { [task, task] };
                let mut which = 0;
                while x < end {
                    set(x, y, table[indices[which] as usize]);
                    which ^= 1;
                    x += 1;
                }
            }
        }
    }
}

// --- GIF -------------------------------------------------------------------------------------------------------------

/// Whether a GIF's logical screen asks for more than the decode limit (at four bytes a pixel).
pub(crate) fn gif_over_limit(bytes: &[u8]) -> bool {
    matches!((le16(bytes, 6), le16(bytes, 8)), (Some(w), Some(h)) if w as u64 * h as u64 * 4 > MAX_DECODE_BYTES)
}

/// Rows Wuffs moves down by in each interlace pass (indexed by the pass counting down from 4), where each pass starts,
/// and how many rows a row of the pass is copied over while the image is incomplete.
const INTERLACE_START: [usize; 5] = [usize::MAX, 1, 2, 4, 0];
const INTERLACE_DELTA: [usize; 5] = [1, 2, 4, 8, 8];
const INTERLACE_COUNT: [usize; 5] = [0, 1, 2, 4, 8];

/// A GIF as Skia's Wuffs codec opens its first frame when the file ends before that frame's data does; `None` when
/// the frame's data is complete (or the file isn't one this reads), which the `image` crate decodes.
pub(crate) fn decode_gif(bytes: &[u8]) -> Option<Result<Pixmap, String>> {
    let (Some(screen_w), Some(screen_h), Some(&flags)) = (le16(bytes, 6), le16(bytes, 8), bytes.get(10)) else { return Some(Err(CUT.into())) };
    let mut at = 13;
    let mut global = None;
    if flags & 0x80 != 0 {
        let n = 3 << ((flags & 7) + 1);
        let Some(table) = bytes.get(at..at + n) else { return Some(Err(CUT.into())) };
        global = Some(table);
        at += n;
    }
    // Blocks up to the first frame: extensions are skipped, a graphic control extension gives the transparent index.
    let mut transparent = None;
    loop {
        match bytes.get(at) {
            None => return Some(Err(CUT.into())),
            Some(0x21) => {
                let Some(&label) = bytes.get(at + 1) else { return Some(Err(CUT.into())) };
                at += 2;
                if label == 0xF9 {
                    // Wuffs takes exactly one 4-byte block and its terminator, and refuses anything else.
                    let Some(block) = bytes.get(at..(at + 6).min(bytes.len())) else { return Some(Err(CUT.into())) };
                    if block.first().is_some_and(|&n| n != 4) || block.get(5).is_some_and(|&t| t != 0) {
                        return None;
                    }
                    if block.len() < 6 {
                        return Some(Err(CUT.into()));
                    }
                    transparent = (block[1] & 1 != 0).then_some(block[4]);
                    at += 6;
                    continue;
                }
                loop {
                    let Some(&n) = bytes.get(at) else { return Some(Err(CUT.into())) };
                    at += 1;
                    if n == 0 {
                        break;
                    }
                    if bytes.len() < at + n as usize {
                        return Some(Err(CUT.into()));
                    }
                    at += n as usize;
                }
            }
            Some(0x2C) => break,
            Some(_) => return None,
        }
    }
    // The frame's position and size make the codec; the image takes in a first frame past the logical screen.
    let (Some(fx), Some(fy), Some(fw), Some(fh)) = (le16(bytes, at + 1), le16(bytes, at + 3), le16(bytes, at + 5), le16(bytes, at + 7)) else {
        return Some(Err(CUT.into()));
    };
    let (fx, fy, fw, fh) = (fx as usize, fy as usize, fw as usize, fh as usize);
    let (w, h) = ((screen_w as usize).max(fx + fw), (screen_h as usize).max(fy + fh));
    let transparent_image = || Some(canvas(w as u32, h as u32));
    at += 9;
    // The frame's flags, its colour table and the LZW code size; the image stays transparent until they are all there.
    let Some(&frame_flags) = bytes.get(at) else { return transparent_image() };
    at += 1;
    let mut table = global;
    if frame_flags & 0x80 != 0 {
        let n = 3 << ((frame_flags & 7) + 1);
        let Some(local) = bytes.get(at..at + n) else { return transparent_image() };
        table = Some(local);
        at += n;
    }
    let Some(&literal_width) = bytes.get(at) else { return transparent_image() };
    at += 1;
    // The data sub-blocks as far as they go.
    let mut data = Vec::new();
    while let Some(&n) = bytes.get(at) {
        if n == 0 {
            // The frame's data is all there.
            return None;
        }
        let end = (at + 1 + n as usize).min(bytes.len());
        data.extend_from_slice(&bytes[at + 1..end]);
        at = end;
    }
    let mut pixmap = match canvas(w as u32, h as u32) {
        Ok(pixmap) => pixmap,
        Err(e) => return Some(Err(e)),
    };
    // Without a colour table Wuffs' palette is opaque black.
    let mut palette = [[0u8, 0, 0, 255]; 256];
    for (entry, rgb) in palette.iter_mut().zip(table.unwrap_or_default().as_chunks::<3>().0) {
        *entry = [rgb[0], rgb[1], rgb[2], 255];
    }
    if let Some(t) = transparent {
        palette[t as usize] = [0; 4];
    }
    let interlaced = frame_flags & 0x40 != 0;
    let mut out = FrameWriter {
        pixels: pixmap.data_mut(),
        stride: w * 4,
        x0: fx,
        x1: fx + fw,
        y0: fy,
        y1: fy + fh,
        x: fx,
        y: fy,
        interlace: if interlaced { 4 } else { 0 },
        replicate: interlaced && transparent.is_none(),
        palette: &palette,
    };
    if literal_width > 8 {
        return Some(Err("bad LZW literal width".into()));
    }
    if fw == 0 || fh == 0 {
        return Some(Ok(pixmap));
    }
    match lzw(literal_width, &data, |index| out.put(index)) {
        Ok(()) => Some(Ok(pixmap)),
        Err(e) => Some(Err(e)),
    }
}

/// Wuffs' `copy_to_image_buffer`, a pixel at a time.
struct FrameWriter<'a> {
    pixels: &'a mut [u8],
    stride: usize,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    x: usize,
    y: usize,
    interlace: usize,
    replicate: bool,
    palette: &'a [[u8; 4]; 256],
}

impl FrameWriter<'_> {
    /// Sets the next pixel; `false` once the frame is full (the rest of the data is ignored).
    fn put(&mut self, index: u8) -> bool {
        if self.y >= self.y1 {
            return false;
        }
        self.pixels[self.y * self.stride + self.x * 4..][..4].copy_from_slice(&self.palette[index as usize]);
        self.x += 1;
        if self.x < self.x1 {
            return true;
        }
        self.x = self.x0;
        if self.interlace == 0 {
            self.y += 1;
            return true;
        }
        if self.replicate && self.interlace > 1 {
            let end = (self.y + INTERLACE_COUNT[self.interlace]).min(self.y1);
            let row = self.y * self.stride;
            for to in self.y + 1..end {
                self.pixels.copy_within(row..row + self.stride, to * self.stride);
            }
        }
        self.y += INTERLACE_DELTA[self.interlace];
        while self.interlace > 0 && self.y >= self.y1 {
            self.interlace -= 1;
            // Past the last pass Wuffs' saturating add leaves the row past the frame, so later data is ignored.
            self.y = self.y0.saturating_add(INTERLACE_START[self.interlace]);
        }
        true
    }
}

/// Decodes GIF LZW data as far as it goes, handing each pixel's index to `put` as soon as its code has arrived, until
/// the end code or `put` returns `false`. A code that isn't in the table is an error, as in Wuffs.
fn lzw(literal_width: u8, data: &[u8], mut put: impl FnMut(u8) -> bool) -> Result<(), String> {
    if literal_width > 8 {
        return Err("bad LZW literal width".into());
    }
    let clear = 1usize << literal_width;
    let end = clear + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    for (i, s) in suffix.iter_mut().enumerate().take(clear) {
        *s = i as u8;
    }
    let mut next = end + 1;
    let mut width = literal_width as usize + 1;
    let mut previous: Option<usize> = None;
    let (mut bits, mut count, mut at) = (0u32, 0usize, 0usize);
    let mut stack = Vec::with_capacity(4096);
    loop {
        while count < width {
            let Some(&byte) = data.get(at) else { return Ok(()) };
            bits |= (byte as u32) << count;
            count += 8;
            at += 1;
        }
        let code = (bits & ((1 << width) - 1)) as usize;
        bits >>= width;
        count -= width;
        if code == clear {
            next = end + 1;
            width = literal_width as usize + 1;
            previous = None;
            continue;
        }
        if code == end {
            return Ok(());
        }
        let string_of = if code < next {
            code
        } else if code == next && let Some(p) = previous {
            p
        } else {
            return Err("bad LZW code".into());
        };
        stack.clear();
        let mut c = string_of;
        while c >= clear {
            stack.push(suffix[c]);
            c = prefix[c] as usize;
        }
        stack.push(c as u8);
        let head = c as u8;
        if code == next {
            // The previous string and its own first byte.
            stack.insert(0, head);
        }
        // Wuffs counts a dummy entry for the first code after a clear, so the width can grow there too (at literal
        // widths below 2).
        if let Some(p) = previous
            && next < 4096
        {
            prefix[next] = p as u16;
            suffix[next] = head;
            next += 1;
        }
        if next >= 1 << width && width < 12 {
            width += 1;
        }
        previous = Some(code);
        for &index in stack.iter().rev() {
            if !put(index) {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::decode_premultiplied;

    /// A BMP whose 40-byte header says `width` x `height`, followed by `data` bytes of pixel data (no colour table, so
    /// a palette format reads black).
    fn bmp(width: i32, height: i32, bpp: u16, compression: u32, data: usize) -> Vec<u8> {
        let mut b = b"BM".to_vec();
        b.extend_from_slice(&(54 + 1000u32).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&width.to_le_bytes());
        b.extend_from_slice(&height.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&bpp.to_le_bytes());
        b.extend_from_slice(&compression.to_le_bytes());
        b.extend_from_slice(&[0; 20]);
        b.extend(std::iter::repeat_n(0u8, data));
        b
    }

    /// A GIF with a `screen` logical screen and the start of one `frame` sized frame, cut after its LZW code size.
    fn gif(screen: (u16, u16), frame: (u16, u16)) -> Vec<u8> {
        let mut g = b"GIF89a".to_vec();
        g.extend_from_slice(&screen.0.to_le_bytes());
        g.extend_from_slice(&screen.1.to_le_bytes());
        g.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 255, 255, 255, 0x2C, 0, 0, 0, 0]);
        g.extend_from_slice(&frame.0.to_le_bytes());
        g.extend_from_slice(&frame.1.to_le_bytes());
        g.extend_from_slice(&[0, 2]);
        g
    }

    #[test]
    fn a_bmp_or_gif_over_the_decode_limit_does_not_open() {
        // 40000 x 40000 at four bytes a pixel is 6.4 GB (Skia takes sides up to 65535): the header is refused before
        // any decoder runs or anything is allocated, cut short or not, uncompressed, RLE or bit fields.
        let whole = |_: &[u8]| -> Result<Pixmap, String> { panic!("a decoder ran") };
        for (bpp, compression) in [(24, 0), (8, 1), (4, 2), (16, 0)] {
            for (w, h) in [(40_000, 40_000), (40_000, -40_000)] {
                let file = bmp(w, h, bpp, compression, 8);
                assert!(bmp_over_limit(&file), "{bpp} bits, compression {compression}");
                assert!(decode_premultiplied(&file).is_err());
                assert!(matches!(decode_bmp(&file, whole), Some(Err(_))), "{bpp} bits, compression {compression}");
            }
        }
        // The same files under the limit open, transparent past the data.
        let small = decode_premultiplied(&bmp(300, 300, 24, 0, 8)).unwrap();
        assert_eq!((small.width(), small.height()), (300, 300));
        assert!(decode_premultiplied(&bmp(300, 300, 24, 4, 2)).is_ok());

        // GIF: a 65535 x 65535 screen is 17 GB, and a first frame that large widens a small screen to it.
        for (screen, frame) in [((65535, 65535), (1, 1)), ((1, 1), (65535, 65535))] {
            let file = gif(screen, frame);
            assert!(decode_premultiplied(&file).is_err(), "{screen:?} {frame:?}");
            assert!(matches!(decode_gif(&file), Some(Err(_))), "{screen:?} {frame:?}");
        }
        assert!(gif_over_limit(&gif((65535, 65535), (1, 1))));
        let small = decode_premultiplied(&gif((300, 200), (300, 200))).unwrap();
        assert_eq!((small.width(), small.height()), (300, 200));
    }

    #[test]
    fn lzw_codes_widen_and_repeat_as_in_gif() {
        // Clear, 0, 1, then 6 (the new "0 1" entry), 8 (the code being made: "0 1" and its own first byte) and the end
        // code, at 3 bits widening to 4 once code 7 is taken.
        let codes: [(u32, u32); 6] = [(4, 3), (0, 3), (1, 3), (6, 3), (8, 4), (5, 4)];
        let (mut bits, mut n, mut data) = (0u32, 0u32, Vec::new());
        for (code, width) in codes {
            bits |= code << n;
            n += width;
            while n >= 8 {
                data.push(bits as u8);
                bits >>= 8;
                n -= 8;
            }
        }
        data.push(bits as u8);
        let mut out = Vec::new();
        lzw(2, &data, |i| {
            out.push(i);
            true
        })
        .unwrap();
        assert_eq!(out, [0, 1, 0, 1, 0, 1, 0]);
        // A code past the table is an error; data that ends early stops where it ends.
        assert!(lzw(2, &[0x3C], |_| true).is_err());
        assert!(lzw(2, &[], |_| true).is_ok());
    }
}
