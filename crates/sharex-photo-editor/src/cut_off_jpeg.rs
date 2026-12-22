//! JPEG files cut off part way, opened as `SkiaImageHelpers.Decode` opens them (#931). Skia's JPEG codec runs
//! libjpeg-turbo with a suspending source: it keeps the whole iMCU rows it decoded and `SkCodec` leaves the rest
//! transparent. zune-jpeg (the `image` crate's decoder) opens the same files but pads the missing entropy data, so
//! the rows past the data come out decoded from zeros. This counts the MCUs libjpeg-turbo completes and says how many
//! rows to keep.
//!
//! libjpeg-turbo's Huffman decoder (`jdhuff.c`, the slow path a cut file always takes) fills its bit buffer to 57 bits
//! whenever it is short of the bits a symbol needs, and suspends, abandoning the whole MCU, as soon as the source has
//! no more bytes, unless it has reached a marker, after which it reads zeros. So the last MCU before the cut only
//! decodes once enough bytes (or the end marker) follow it. A whole iMCU row is then output, less the rows fancy
//! upsampling holds back until the next row arrives when a component is subsampled vertically (2 for 4:2:0).
//!
//! Measured against SkiaSharp 3.119.4 on Skia's own 4:2:0, 4:2:2, 4:4:4 and greyscale files cut at every length.

/// libjpeg-turbo's `MIN_GET_BITS` on a 64-bit build (`BIT_BUF_SIZE - 7`).
const MIN_GET_BITS: u32 = 57;

#[derive(Clone, Default)]
struct Huffman {
    /// `maxcode[l]`: the largest code of length `l` (-1 when none), `valptr[l]` the index of its first symbol,
    /// `mincode[l]` its first code.
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    values: Vec<u8>,
}

impl Huffman {
    fn new(counts: &[u8; 16], values: &[u8]) -> Self {
        let mut h = Huffman { values: values.to_vec(), ..Default::default() };
        let (mut code, mut k) = (0i32, 0i32);
        for l in 1..=16 {
            let n = counts[l - 1] as i32;
            if n > 0 {
                h.valptr[l] = k;
                h.mincode[l] = code;
                code += n;
                k += n;
                h.maxcode[l] = code - 1;
            } else {
                h.maxcode[l] = -1;
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        h
    }
}

/// The entropy-coded data as libjpeg-turbo's bit reader sees it, with its suspension.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u64,
    left: u32,
    /// A marker other than a stuffed byte was reached: from here on the reader gives zeros.
    marker: Option<u8>,
}

struct Suspend;

impl Bits<'_> {
    /// `jpeg_fill_bit_buffer`: fills to [`MIN_GET_BITS`]; suspends when the data ends before a marker does.
    fn fill(&mut self, needed: u32) -> Result<(), Suspend> {
        while self.left < MIN_GET_BITS {
            if self.marker.is_none() {
                let Some(&c) = self.data.get(self.pos) else { return Err(Suspend) };
                if c == 0xFF {
                    // FF FF ... fill bytes, then 00 (a stuffed FF) or a marker.
                    let mut at = self.pos + 1;
                    while self.data.get(at) == Some(&0xFF) {
                        at += 1;
                    }
                    let Some(&next) = self.data.get(at) else { return Err(Suspend) };
                    if next != 0 {
                        self.marker = Some(next);
                        continue;
                    }
                    self.pos = at + 1;
                } else {
                    self.pos += 1;
                }
                self.buffer = (self.buffer << 8) | c as u64;
                self.left += 8;
            } else {
                // Past a marker: zeros for whatever is still needed.
                if needed > self.left {
                    self.buffer <<= MIN_GET_BITS - self.left;
                    self.left = MIN_GET_BITS;
                }
                break;
            }
        }
        Ok(())
    }

    fn bits(&mut self, n: u32) -> Result<u32, Suspend> {
        if n == 0 {
            return Ok(0);
        }
        if self.left < n {
            self.fill(n)?;
        }
        self.left -= n;
        Ok(((self.buffer >> self.left) & ((1u64 << n) - 1)) as u32)
    }

    /// `HUFF_DECODE`: fills when fewer than 8 bits are left, then reads a code bit by bit (`jpeg_huff_decode`).
    fn symbol(&mut self, h: &Huffman) -> Result<u8, Suspend> {
        if self.left < 8 {
            self.fill(0)?;
        }
        let mut code = self.bits(1)? as i32;
        let mut l = 1;
        while code > h.maxcode[l] {
            code = (code << 1) | self.bits(1)? as i32;
            l += 1;
            if l > 16 {
                // A corrupt code: libjpeg-turbo warns and goes on with zero.
                return Ok(0);
            }
        }
        Ok(h.values.get((h.valptr[l] + code - h.mincode[l]) as usize).copied().unwrap_or(0))
    }

    /// Restart: the bit buffer is dropped and the `RSTn` marker read (`process_restart`).
    fn restart(&mut self) -> Result<(), Suspend> {
        self.left = 0;
        self.buffer = 0;
        match self.marker.take() {
            Some(m) if (0xD0..=0xD7).contains(&m) => {
                // The marker's bytes, which `fill` saw but did not consume.
                while self.data.get(self.pos) == Some(&0xFF) {
                    self.pos += 1;
                }
                self.pos += 1;
                Ok(())
            }
            Some(other) => {
                // Another marker where a restart was due: libjpeg-turbo resyncs and decodes nothing more here.
                self.marker = Some(other);
                Err(Suspend)
            }
            None => {
                let mut at = self.pos;
                while self.data.get(at) == Some(&0xFF) {
                    at += 1;
                }
                match self.data.get(at) {
                    Some(m) if (0xD0..=0xD7).contains(m) && at > self.pos => {
                        self.pos = at + 1;
                        Ok(())
                    }
                    _ => Err(Suspend),
                }
            }
        }
    }
}

struct Component {
    id: u8,
    h: u32,
    v: u32,
    dc: usize,
    ac: usize,
}

/// One block's coefficients, read and dropped (`decode_mcu_slow`).
fn skip_block(bits: &mut Bits, dc: &Huffman, ac: &Huffman) -> Result<(), Suspend> {
    let s = bits.symbol(dc)? as u32;
    bits.bits(s.min(16))?;
    let mut k = 1;
    while k < 64 {
        let rs = bits.symbol(ac)?;
        let (r, s) = ((rs >> 4) as u32, (rs & 15) as u32);
        if s == 0 {
            if r != 15 {
                break;
            }
            k += 16;
        } else {
            k += r;
            bits.bits(s)?;
            k += 1;
        }
    }
    Ok(())
}

fn be16(bytes: &[u8], at: usize) -> Option<usize> {
    bytes.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
}

/// How many rows from the top Skia keeps of a JPEG whose scan is cut off, `None` when its scan is complete, or when it
/// is not a single-scan baseline or extended Huffman JPEG this reads (progressive, arithmetic, several scans), which
/// are left as the decoder gives them.
pub(crate) fn jpeg_kept_rows(bytes: &[u8]) -> Option<u32> {
    if bytes.get(..2) != Some(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    let (mut dc, mut ac): ([Option<Huffman>; 4], [Option<Huffman>; 4]) = Default::default();
    let mut frame: Option<(u32, u32, Vec<Component>)> = None;
    let mut restart_interval = 0usize;
    loop {
        while bytes.get(at) == Some(&0xFF) && bytes.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        if bytes.get(at) != Some(&0xFF) {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        let len = be16(bytes, at + 2)?;
        let segment = bytes.get(at + 4..at + 2 + len)?;
        match marker {
            0xC0 | 0xC1 => {
                let height = be16(segment, 1)? as u32;
                let width = be16(segment, 3)? as u32;
                let n = *segment.get(5)? as usize;
                let mut components = Vec::new();
                for i in 0..n {
                    let c = segment.get(6 + i * 3..9 + i * 3)?;
                    components.push(Component { id: c[0], h: (c[1] >> 4).max(1) as u32, v: (c[1] & 15).max(1) as u32, dc: 0, ac: 0 });
                }
                frame = Some((width, height, components));
            }
            // Progressive, lossless, arithmetic or hierarchical: left to the decoder.
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            0xC4 => {
                let mut p = 0;
                while p < segment.len() {
                    let tc = segment[p];
                    let counts: [u8; 16] = segment.get(p + 1..p + 17)?.try_into().ok()?;
                    let total: usize = counts.iter().map(|&c| c as usize).sum();
                    let values = segment.get(p + 17..p + 17 + total)?;
                    let table = Some(Huffman::new(&counts, values));
                    let id = (tc & 3) as usize;
                    if tc >> 4 == 0 {
                        dc[id] = table;
                    } else {
                        ac[id] = table;
                    }
                    p += 17 + total;
                }
            }
            0xDD => restart_interval = be16(segment, 0)?,
            0xDA => {
                let (width, height, mut components) = frame?;
                let n = *segment.first()? as usize;
                // A scan of some of the components (a non-interleaved file) is one of several: left to the decoder.
                if n != components.len() || width == 0 || height == 0 {
                    return None;
                }
                for i in 0..n {
                    let s = segment.get(1 + i * 2..3 + i * 2)?;
                    let c = components.iter_mut().find(|c| c.id == s[0])?;
                    c.dc = (s[1] >> 4) as usize & 3;
                    c.ac = (s[1] & 15) as usize & 3;
                }
                return kept_rows(&bytes[at + 2 + len..], width, height, &components, &dc, &ac, restart_interval);
            }
            0xD9 => return None,
            _ => {}
        }
        at += 2 + len;
    }
}

fn kept_rows(
    data: &[u8],
    width: u32,
    height: u32,
    components: &[Component],
    dc: &[Option<Huffman>; 4],
    ac: &[Option<Huffman>; 4],
    restart_interval: usize,
) -> Option<u32> {
    // From a marker on, the reader gives zeros and never runs out, so a scan with one is complete; a normal file ends
    // with one. The rest, which has to decode every coefficient, is for a file cut off or one with restart markers.
    if restart_interval == 0 && data.windows(2).rev().any(|w| w[0] == 0xFF && !matches!(w[1], 0x00 | 0xFF)) {
        return None;
    }
    let hmax = components.iter().map(|c| c.h).max()?;
    let vmax = components.iter().map(|c| c.v).max()?;
    // One component is not interleaved: an MCU is one block, and an iMCU row 8 rows.
    let (mcu_w, mcu_h) = if components.len() == 1 { (8, 8) } else { (8 * hmax, 8 * vmax) };
    let (mcus_x, mcus_y) = (width.div_ceil(mcu_w) as usize, height.div_ceil(mcu_h) as usize);
    let blocks: Vec<(&Huffman, &Huffman, u32)> = components
        .iter()
        .map(|c| Some((dc[c.dc].as_ref()?, ac[c.ac].as_ref()?, if components.len() == 1 { 1 } else { c.h * c.v })))
        .collect::<Option<_>>()?;
    let mut bits = Bits { data, pos: 0, buffer: 0, left: 0, marker: None };
    let total = mcus_x * mcus_y;
    let mut done = 0;
    'mcus: while done < total {
        if restart_interval > 0 && done > 0 && done % restart_interval == 0 && bits.restart().is_err() {
            break;
        }
        // libjpeg-turbo keeps an MCU only when the whole MCU decoded, so a partial one is not counted.
        for &(d, a, count) in &blocks {
            for _ in 0..count {
                if skip_block(&mut bits, d, a).is_err() {
                    break 'mcus;
                }
            }
        }
        done += 1;
    }
    if done == total {
        return None;
    }
    let rows = (done / mcus_x) as u32 * mcu_h;
    // Fancy upsampling of a vertically subsampled component waits for the next row group.
    let lag = if components.len() > 1 && components.iter().any(|c| c.v < vmax) { vmax } else { 0 };
    Some(rows.saturating_sub(lag).min(height))
}
