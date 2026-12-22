//! Baseline JPEG written as Skia's `SkJpegEncoder` writes it through libjpeg-turbo, so a file decodes to the same
//! pixels as C#'s, and has the same bytes.
//!
//! Every step follows libjpeg: `rgb_ycc_convert` for the colour conversion, the downsamplers of `jcsample.c` with their
//! alternating rounding bias, the edge padding of `jcsample.c` and `jcprepct.c` (repeat the last column of the full
//! image on the right, the last *downsampled* row at the bottom), the dummy blocks of `jccoefct.c`, the accurate
//! integer DCT (`jfdctint.c`), quantisation rounded to the nearest step (which is what libjpeg-turbo's reciprocal
//! multiply works out to for every divisor), the quality scaling of `jcparam.c`, and Huffman tables made for the
//! image (`optimize_coding`, which Skia turns on) by `jpeg_gen_optimal_table`. The markers are libjpeg's defaults:
//! JFIF 1.01 with a 1:1 aspect ratio, one DQT per table, SOF0, one DHT per table and a single interleaved scan.
//!
//! The DCT (`jfdctint.c`), the Huffman table builder (`jchuff.c`), the downsampling and edge padding (`jcsample.c`,
//! `jcprepct.c`) and the dummy blocks (`jccoefct.c`) are adapted from libjpeg-turbo's C. This software is based in
//! part on the work of the Independent JPEG Group: those files are Copyright (C) 1991-1997, Thomas G. Lane, and carry
//! libjpeg-turbo modifications Copyright (C) D. R. Commander (see each file's header). They are used under the IJG
//! licence, whose `README.ijg` (libjpeg-turbo 3.1.0's, unaltered) sits beside this file. The changes to the original
//! files: they are translated to Rust with the same arithmetic, cut down to the 8-bit baseline encoder Skia uses
//! (4:2:0, 4:2:2 or 4:4:4, one interleaved scan, optimised Huffman tables), and read the image row by row.

use anyhow::{Context, Result, ensure};
use image::RgbaImage;

/// How much the colour is halved, as `SKJpegEncoderDownsample` sets libjpeg's sampling factors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sampling {
    /// 4:2:0: Y is 2x2, the colour 1x1.
    Halved,
    /// 4:2:2: Y is 2x1.
    HalvedAcross,
    /// 4:4:4: every component 1x1.
    Whole,
}

/// `jpeg_natural_order`: the natural position of each coefficient in zigzag order.
const NATURAL_ORDER: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

/// `std_luminance_quant_tbl` (JPEG Annex K.1), in natural order.
const LUMINANCE_QUANT: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51,
    87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// `std_chrominance_quant_tbl` (JPEG Annex K.2), in natural order.
const CHROMINANCE_QUANT: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99,
];

/// `jpeg_set_quality` with `force_baseline`: libjpeg's scaling of a standard table, each step kept within 1 to 255.
fn quant_table(basic: &[u16; 64], quality: u8) -> [u16; 64] {
    // jpeg_quality_scaling: 0 counts as 1, and above 100 as 100.
    let quality = u32::from(quality.clamp(1, 100));
    let scale = if quality < 50 { 5000 / quality } else { 200 - quality * 2 };
    basic.map(|step| ((u32::from(step) * scale + 50) / 100).clamp(1, 255) as u16)
}

/// One component's place in the frame: its sampling factors and the image's samples for it, downsampled and padded as
/// libjpeg pads them, `stride` wide (whole blocks across). The samples are dropped once the blocks are made, so only
/// one component's samples exist at a time.
struct Component {
    h: usize,
    v: usize,
    width_in_blocks: usize,
    height_in_blocks: usize,
    stride: usize,
    /// The rows `samples` holds; the rows below repeat the last of them (`expand_bottom_edge`).
    rows: usize,
    samples: Vec<u8>,
    /// The quantised blocks, every MCU's worth including the dummy blocks, row by row in natural order.
    blocks: Vec<[i16; 64]>,
    /// Blocks across and down in the MCU grid (dummy blocks included).
    blocks_across: usize,
    blocks_down: usize,
}

/// Encodes `image` flattened onto the opaque `background` at `quality` 0 to 100.
pub(crate) fn encode(image: &RgbaImage, background: [u8; 3], sampling: Sampling, quality: u8) -> Result<Vec<u8>> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    ensure!(width > 0 && height > 0, "an empty image can't be a JPEG");
    // libjpeg's JPEG_MAX_DIMENSION: Skia's encoder refuses anything larger, so C# can't write it either.
    ensure!(width <= 65500 && height <= 65500, "{width}x{height} is larger than libjpeg's 65500x65500");

    let (y_h, y_v) = match sampling {
        Sampling::Halved => (2, 2),
        Sampling::HalvedAcross => (2, 1),
        Sampling::Whole => (1, 1),
    };
    let (max_h, max_v) = (y_h, y_v);
    let mcus_across = width.div_ceil(8 * max_h);
    let mcus_down = height.div_ceil(8 * max_v);

    let tables = [quant_table(&LUMINANCE_QUANT, quality), quant_table(&CHROMINANCE_QUANT, quality)];
    let mut components = Vec::with_capacity(3);
    for index in 0..3 {
        let (h, v) = if index == 0 { (y_h, y_v) } else { (1, 1) };
        let source = Source { image, width, height, background, channel: index };
        let mut component = downsample(&source, h, v, max_h, max_v, mcus_across, mcus_down)?;
        quantise_blocks(&mut component, &tables[usize::from(index > 0)])?;
        components.push(component);
    }

    // Two passes, as `optimize_coding` makes libjpeg do: count the symbols, then write with tables made for them.
    let mut counts = [[0u64; 257]; 4];
    scan(&components, mcus_across, mcus_down, &mut Counter { counts: &mut counts })?;
    let huffman: Vec<HuffmanTable> = counts.iter_mut().map(HuffmanTable::optimal).collect::<Result<_>>()?;

    let mut out = Vec::new();
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0: JFIF 1.01, no units, 1:1, no thumbnail.
    out.extend_from_slice(&[0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    for (index, table) in tables.iter().enumerate() {
        out.extend_from_slice(&[0xFF, 0xDB, 0, 67, index as u8]);
        out.extend(NATURAL_ORDER.iter().map(|&n| table[n] as u8));
    }
    out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
    out.extend_from_slice(&(height as u16).to_be_bytes());
    out.extend_from_slice(&(width as u16).to_be_bytes());
    out.push(3);
    for (index, component) in components.iter().enumerate() {
        out.extend_from_slice(&[index as u8 + 1, (component.h << 4 | component.v) as u8, u8::from(index > 0)]);
    }
    // DC 0, AC 0, DC 1, AC 1: the order `write_scan_header` sends them in, component by component.
    for (class, index) in [(0u8, 0u8), (1, 0), (0, 1), (1, 1)] {
        let table = &huffman[usize::from(index) * 2 + usize::from(class)];
        let length = 2 + 1 + 16 + table.values.len();
        out.extend_from_slice(&[0xFF, 0xC4]);
        out.extend_from_slice(&(length as u16).to_be_bytes());
        out.push(class << 4 | index);
        out.extend_from_slice(&table.bits[1..=16]);
        out.extend_from_slice(&table.values);
    }
    out.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let mut writer = BitWriter { out, buffer: 0, bits: 0, codes: &huffman };
    scan(&components, mcus_across, mcus_down, &mut writer)?;
    let mut out = writer.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// `rgb_ycc_convert` for one channel (0 Y, 1 Cb, 2 Cr): the JFIF conversion in 16-bit fixed point, Y rounded with a
/// whole half, Cb and Cr with a half less one (so they stay within 255).
fn ycc(r: u8, g: u8, b: u8, channel: usize) -> u8 {
    const ONE_HALF: i32 = 1 << 15;
    const CBCR_OFFSET: i32 = 128 << 16;
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    (match channel {
        0 => (19595 * r + 38470 * g + 7471 * b + ONE_HALF) >> 16,
        1 => (-11059 * r - 21709 * g + 32768 * b + CBCR_OFFSET + ONE_HALF - 1) >> 16,
        _ => (32768 * r - 27439 * g - 5329 * b + CBCR_OFFSET + ONE_HALF - 1) >> 16,
    }) as u8
}

/// One channel of the image flattened onto the background, a row at a time.
struct Source<'a> {
    image: &'a RgbaImage,
    width: usize,
    height: usize,
    background: [u8; 3],
    channel: usize,
}

impl Source<'_> {
    /// Row `y` (clamped to the last) of the channel into `row`.
    fn row(&self, y: usize, row: &mut Vec<u8>) {
        let start = y.min(self.height - 1) * self.width * 4;
        row.clear();
        for pixel in self.image.as_raw()[start..start + self.width * 4].as_chunks::<4>().0 {
            let [r, g, b] = over(*pixel, self.background);
            row.push(ycc(r, g, b, self.channel));
        }
    }
}

/// The pixel over an opaque background colour, as the converter's `flatten_background` blends it.
pub(crate) fn over([r, g, b, a]: [u8; 4], background: [u8; 3]) -> [u8; 3] {
    match a {
        255 => [r, g, b],
        0 => background,
        _ => {
            let (alpha, inverse) = (u32::from(a), 255 - u32::from(a));
            let mix = |s: u8, c: u8| ((u32::from(s) * alpha * 255 + u32::from(c) * 255 * inverse + 65025 / 2) / 65025) as u8;
            [mix(r, background[0]), mix(g, background[1]), mix(b, background[2])]
        }
    }
}

/// One component's samples as libjpeg hands them to the DCT: averaged over `max_h / h` by `max_v / v` pixels with
/// `jcsample.c`'s alternating bias, the full image repeated on the right up to whole blocks first (`expand_right_edge`),
/// a part row group completed with the image's last row. The rows below repeat the last downsampled row
/// (`expand_bottom_edge` in `jcprepct.c`), which the blocks read through `rows` instead of storing them.
fn downsample(
    source: &Source,
    h: usize,
    v: usize,
    max_h: usize,
    max_v: usize,
    mcus_across: usize,
    mcus_down: usize,
) -> Result<Component> {
    let (width, height) = (source.width, source.height);
    let (h_expand, v_expand) = (max_h / h, max_v / v);
    let width_in_blocks = (width * h).div_ceil(max_h * 8);
    let height_in_blocks = (height * v).div_ceil(max_v * 8);
    let stride = width_in_blocks * 8;
    // Rows the downsampler makes from the image (a part group counts); the rest repeat the last of them.
    let real_rows = height.div_ceil(v_expand);
    let mut samples = Vec::new();
    samples.try_reserve_exact(stride * real_rows).ok().context("not enough memory to encode the image as JPEG")?;
    // The full image's rows, each repeated on the right to `stride * h_expand` columns (`expand_right_edge`).
    let mut rows_in = [Vec::with_capacity(stride * h_expand), Vec::with_capacity(stride * h_expand)];
    for row in 0..real_rows {
        for (k, buffer) in rows_in.iter_mut().enumerate().take(v_expand) {
            source.row(row * v_expand + k, buffer);
            let last = buffer[width - 1];
            buffer.resize(stride * h_expand, last);
        }
        match (h_expand, v_expand) {
            (1, 1) => samples.extend_from_slice(&rows_in[0]),
            // h2v1_downsample: bias 0, 1, 0, 1, ... across the row.
            (2, 1) => samples.extend(rows_in[0].as_chunks::<2>().0.iter().enumerate().map(|(column, pair)| {
                ((u32::from(pair[0]) + u32::from(pair[1]) + (column as u32 & 1)) >> 1) as u8
            })),
            // h2v2_downsample: bias 1, 2, 1, 2, ...
            (2, 2) => samples.extend(
                rows_in[0].as_chunks::<2>().0.iter().zip(rows_in[1].as_chunks::<2>().0).enumerate().map(|(column, (a, b))| {
                    let sum = u32::from(a[0]) + u32::from(a[1]) + u32::from(b[0]) + u32::from(b[1]);
                    ((sum + 1 + (column as u32 & 1)) >> 2) as u8
                }),
            ),
            _ => unreachable!("only 4:2:0, 4:2:2 and 4:4:4 are written"),
        }
    }
    Ok(Component {
        h,
        v,
        width_in_blocks,
        height_in_blocks,
        stride,
        rows: real_rows,
        samples,
        blocks: Vec::new(),
        blocks_across: mcus_across * h,
        blocks_down: mcus_down * v,
    })
}

/// Transforms and quantises every real block, and makes the dummy blocks that fill the last MCUs as
/// `compress_first_pass` does: no AC, and the DC of the last real block to the left, or below the image, of the block
/// above the MCU's last column.
fn quantise_blocks(component: &mut Component, table: &[u16; 64]) -> Result<()> {
    // The DCT's output is 8 times too large, so libjpeg divides by the step times 8, rounding to nearest: through
    // `compute_reciprocal`'s multiply and shift, which is exact for every divisor and the DCT's whole range.
    let divisors = table.map(|step| reciprocal(u32::from(step) * 8));
    let count = component.blocks_across * component.blocks_down;
    component.blocks.try_reserve_exact(count).ok().context("not enough memory to encode the image as JPEG")?;
    for block_row in 0..component.blocks_down {
        for block_column in 0..component.blocks_across {
            let mut block = [0i16; 64];
            if block_row < component.height_in_blocks && block_column < component.width_in_blocks {
                let mut data = [0i32; 64];
                for y in 0..8 {
                    let start = (block_row * 8 + y).min(component.rows - 1) * component.stride + block_column * 8;
                    for x in 0..8 {
                        data[y * 8 + x] = i32::from(component.samples[start + x]) - 128;
                    }
                }
                fdct_islow(&mut data);
                for ((coefficient, out), &(reciprocal, correction, shift)) in data.iter().zip(&mut block).zip(&divisors) {
                    let magnitude = (((u64::from(coefficient.unsigned_abs()) + correction) * reciprocal) >> shift) as i16;
                    *out = if *coefficient < 0 { -magnitude } else { magnitude };
                }
            } else if block_row < component.height_in_blocks {
                block[0] = component.blocks[block_row * component.blocks_across + block_column - 1][0];
            } else {
                let mcu_last = (block_column / component.h) * component.h + component.h - 1;
                block[0] = component.blocks[(block_row - 1) * component.blocks_across + mcu_last][0];
            }
            component.blocks.push(block);
        }
    }
    component.samples = Vec::new();
    Ok(())
}

/// `compute_reciprocal` (`jcdctmgr.c`, 16-bit `DCTELEM`): the multiplier, rounding term and shift that divide by
/// `divisor` (at least 8) rounding to nearest.
fn reciprocal(divisor: u32) -> (u64, u64, u32) {
    let b = 31 - divisor.leading_zeros();
    let mut shift = 16 + b;
    let mut multiplier = (1u64 << shift) / u64::from(divisor);
    let remainder = (1u64 << shift) % u64::from(divisor);
    let mut correction = u64::from(divisor / 2);
    if remainder == 0 {
        multiplier >>= 1;
        shift -= 1;
    } else if remainder <= u64::from(divisor / 2) {
        correction += 1;
    } else {
        multiplier += 1;
    }
    (multiplier, correction, shift)
}

/// `jpeg_fdct_islow`: the accurate integer DCT (Loeffler, Ligtenberg and Moschytz), output scaled up by 8.
fn fdct_islow(data: &mut [i32; 64]) {
    const CONST_BITS: i32 = 13;
    const PASS1_BITS: i32 = 2;
    const FIX_0_298631336: i32 = 2446;
    const FIX_0_390180644: i32 = 3196;
    const FIX_0_541196100: i32 = 4433;
    const FIX_0_765366865: i32 = 6270;
    const FIX_0_899976223: i32 = 7373;
    const FIX_1_175875602: i32 = 9633;
    const FIX_1_501321110: i32 = 12299;
    const FIX_1_847759065: i32 = 15137;
    const FIX_1_961570560: i32 = 16069;
    const FIX_2_053119869: i32 = 16819;
    const FIX_2_562915447: i32 = 20995;
    const FIX_3_072711026: i32 = 25172;
    let descale = |x: i32, n: i32| (x + (1 << (n - 1))) >> n;

    // Pass 1: rows, results scaled up by 2^PASS1_BITS.
    for row in data.as_chunks_mut::<8>().0 {
        let tmp0 = row[0] + row[7];
        let tmp7 = row[0] - row[7];
        let tmp1 = row[1] + row[6];
        let tmp6 = row[1] - row[6];
        let tmp2 = row[2] + row[5];
        let tmp5 = row[2] - row[5];
        let tmp3 = row[3] + row[4];
        let tmp4 = row[3] - row[4];

        let tmp10 = tmp0 + tmp3;
        let tmp13 = tmp0 - tmp3;
        let tmp11 = tmp1 + tmp2;
        let tmp12 = tmp1 - tmp2;
        row[0] = (tmp10 + tmp11) << PASS1_BITS;
        row[4] = (tmp10 - tmp11) << PASS1_BITS;
        let z1 = (tmp12 + tmp13) * FIX_0_541196100;
        row[2] = descale(z1 + tmp13 * FIX_0_765366865, CONST_BITS - PASS1_BITS);
        row[6] = descale(z1 - tmp12 * FIX_1_847759065, CONST_BITS - PASS1_BITS);

        let z1 = tmp4 + tmp7;
        let z2 = tmp5 + tmp6;
        let z3 = tmp4 + tmp6;
        let z4 = tmp5 + tmp7;
        let z5 = (z3 + z4) * FIX_1_175875602;
        let tmp4 = tmp4 * FIX_0_298631336;
        let tmp5 = tmp5 * FIX_2_053119869;
        let tmp6 = tmp6 * FIX_3_072711026;
        let tmp7 = tmp7 * FIX_1_501321110;
        let z1 = -z1 * FIX_0_899976223;
        let z2 = -z2 * FIX_2_562915447;
        let z3 = -z3 * FIX_1_961570560 + z5;
        let z4 = -z4 * FIX_0_390180644 + z5;
        row[7] = descale(tmp4 + z1 + z3, CONST_BITS - PASS1_BITS);
        row[5] = descale(tmp5 + z2 + z4, CONST_BITS - PASS1_BITS);
        row[3] = descale(tmp6 + z2 + z3, CONST_BITS - PASS1_BITS);
        row[1] = descale(tmp7 + z1 + z4, CONST_BITS - PASS1_BITS);
    }

    // Pass 2: columns, removing the PASS1_BITS scaling and leaving the factor of 8.
    for column in 0..8 {
        let d = |row: usize| data[row * 8 + column];
        let tmp0 = d(0) + d(7);
        let tmp7 = d(0) - d(7);
        let tmp1 = d(1) + d(6);
        let tmp6 = d(1) - d(6);
        let tmp2 = d(2) + d(5);
        let tmp5 = d(2) - d(5);
        let tmp3 = d(3) + d(4);
        let tmp4 = d(3) - d(4);

        let tmp10 = tmp0 + tmp3;
        let tmp13 = tmp0 - tmp3;
        let tmp11 = tmp1 + tmp2;
        let tmp12 = tmp1 - tmp2;
        let z1 = (tmp12 + tmp13) * FIX_0_541196100;
        let out0 = descale(tmp10 + tmp11, PASS1_BITS);
        let out4 = descale(tmp10 - tmp11, PASS1_BITS);
        let out2 = descale(z1 + tmp13 * FIX_0_765366865, CONST_BITS + PASS1_BITS);
        let out6 = descale(z1 - tmp12 * FIX_1_847759065, CONST_BITS + PASS1_BITS);

        let z1 = tmp4 + tmp7;
        let z2 = tmp5 + tmp6;
        let z3 = tmp4 + tmp6;
        let z4 = tmp5 + tmp7;
        let z5 = (z3 + z4) * FIX_1_175875602;
        let tmp4 = tmp4 * FIX_0_298631336;
        let tmp5 = tmp5 * FIX_2_053119869;
        let tmp6 = tmp6 * FIX_3_072711026;
        let tmp7 = tmp7 * FIX_1_501321110;
        let z1 = -z1 * FIX_0_899976223;
        let z2 = -z2 * FIX_2_562915447;
        let z3 = -z3 * FIX_1_961570560 + z5;
        let z4 = -z4 * FIX_0_390180644 + z5;
        let out7 = descale(tmp4 + z1 + z3, CONST_BITS + PASS1_BITS);
        let out5 = descale(tmp5 + z2 + z4, CONST_BITS + PASS1_BITS);
        let out3 = descale(tmp6 + z2 + z3, CONST_BITS + PASS1_BITS);
        let out1 = descale(tmp7 + z1 + z4, CONST_BITS + PASS1_BITS);
        for (row, value) in [out0, out1, out2, out3, out4, out5, out6, out7].into_iter().enumerate() {
            data[row * 8 + column] = value;
        }
    }
}

/// What a pass does with each symbol: count it, or write it.
trait Sink {
    /// A symbol of table `table` (0 DC luma, 1 AC luma, 2 DC chroma, 3 AC chroma), followed by `size` extra bits.
    fn symbol(&mut self, table: usize, symbol: u8, extra: u32, size: u32) -> Result<()>;
}

/// Walks the MCUs in order, coding each block as `encode_one_block` does (and `htest_one_block` counts it).
fn scan(components: &[Component], mcus_across: usize, mcus_down: usize, sink: &mut impl Sink) -> Result<()> {
    let mut last_dc = [0i32; 3];
    for mcu_row in 0..mcus_down {
        for mcu_column in 0..mcus_across {
            for (index, component) in components.iter().enumerate() {
                let tables = if index == 0 { (0, 1) } else { (2, 3) };
                for v in 0..component.v {
                    for h in 0..component.h {
                        let row = mcu_row * component.v + v;
                        let column = mcu_column * component.h + h;
                        let block = &component.blocks[row * component.blocks_across + column];
                        let dc = i32::from(block[0]);
                        let (size, extra) = magnitude(dc - last_dc[index]);
                        ensure!(size <= 11, "a DC coefficient is out of JPEG's range");
                        sink.symbol(tables.0, size as u8, extra, size)?;
                        last_dc[index] = dc;

                        let mut run = 0;
                        for &natural in &NATURAL_ORDER[1..] {
                            let value = i32::from(block[natural]);
                            if value == 0 {
                                run += 1;
                                continue;
                            }
                            while run > 15 {
                                sink.symbol(tables.1, 0xF0, 0, 0)?;
                                run -= 16;
                            }
                            let (size, extra) = magnitude(value);
                            ensure!(size <= 10, "an AC coefficient is out of JPEG's range");
                            sink.symbol(tables.1, (run << 4 | size) as u8, extra, size)?;
                            run = 0;
                        }
                        if run > 0 {
                            sink.symbol(tables.1, 0x00, 0, 0)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// A value's size category and its extra bits: the low bits of the value, or of the value less one when negative.
fn magnitude(value: i32) -> (u32, u32) {
    let size = 32 - value.unsigned_abs().leading_zeros();
    let bits = if value < 0 { value - 1 } else { value };
    (size, (bits as u32) & ((1u32 << size) - 1))
}

struct Counter<'a> {
    counts: &'a mut [[u64; 257]; 4],
}

impl Sink for Counter<'_> {
    fn symbol(&mut self, table: usize, symbol: u8, _extra: u32, _size: u32) -> Result<()> {
        self.counts[table][usize::from(symbol)] += 1;
        Ok(())
    }
}

/// A Huffman table as the DHT marker holds it (`bits[1..=16]`, the symbols by code length) and its codes.
struct HuffmanTable {
    bits: [u8; 17],
    values: Vec<u8>,
    /// Each symbol's code and length (`ehufco`, `ehufsi`).
    codes: [(u16, u8); 256],
}

impl HuffmanTable {
    /// `jpeg_gen_optimal_table`: a code for the symbols' frequencies, no longer than 16 bits, never all ones.
    fn optimal(freq: &mut [u64; 257]) -> Result<Self> {
        const MAX_CLEN: usize = 32;
        let mut bits = [0u32; MAX_CLEN + 1];
        let mut codesize = [0usize; 257];
        let mut others = [-1i32; 257];
        // The reserved pseudo-symbol 256 keeps every real code from being all ones.
        freq[256] = 1;
        loop {
            // The smallest nonzero frequency, and then the next smallest; on ties, the larger symbol.
            let mut c1 = None;
            let mut v = u64::MAX;
            for (i, &f) in freq.iter().enumerate() {
                if f != 0 && f <= v {
                    v = f;
                    c1 = Some(i);
                }
            }
            let Some(mut c1) = c1 else { break };
            let mut c2 = None;
            v = u64::MAX;
            for (i, &f) in freq.iter().enumerate() {
                if f != 0 && f <= v && i != c1 {
                    v = f;
                    c2 = Some(i);
                }
            }
            let Some(mut c2) = c2 else { break };
            freq[c1] += freq[c2];
            freq[c2] = 0;
            codesize[c1] += 1;
            while others[c1] >= 0 {
                c1 = others[c1] as usize;
                codesize[c1] += 1;
            }
            others[c1] = c2 as i32;
            codesize[c2] += 1;
            while others[c2] >= 0 {
                c2 = others[c2] as usize;
                codesize[c2] += 1;
            }
        }
        for &size in &codesize {
            if size != 0 {
                ensure!(size <= MAX_CLEN, "a Huffman code is too long");
                bits[size] += 1;
            }
        }
        // Shorten codes over 16 bits as JPEG's Annex K.3 does.
        for i in (17..=MAX_CLEN).rev() {
            while bits[i] > 0 {
                let mut j = i - 2;
                while bits[j] == 0 {
                    j -= 1;
                }
                bits[i] -= 2;
                bits[i - 1] += 1;
                bits[j + 1] += 2;
                bits[j] -= 1;
            }
        }
        // Take the pseudo-symbol's count back from the longest length.
        let mut i = 16;
        while bits[i] == 0 {
            i -= 1;
        }
        bits[i] -= 1;
        let mut values = Vec::new();
        for length in 1..=MAX_CLEN {
            for (symbol, &size) in codesize.iter().enumerate().take(256) {
                if size == length {
                    values.push(symbol as u8);
                }
            }
        }
        let mut table = Self { bits: [0; 17], values, codes: [(0, 0); 256] };
        for (length, &count) in bits.iter().enumerate().take(17) {
            table.bits[length] = count as u8;
        }
        // `jpeg_make_c_derived_tbl`: canonical codes in order of length.
        let mut code = 0u32;
        let mut p = 0;
        for length in 1..=16u8 {
            for _ in 0..table.bits[usize::from(length)] {
                table.codes[usize::from(table.values[p])] = (code as u16, length);
                p += 1;
                code += 1;
            }
            code <<= 1;
        }
        Ok(table)
    }
}

/// The entropy-coded data: codes and extra bits packed from the top, a 0 stuffed after every 0xFF.
struct BitWriter<'a> {
    out: Vec<u8>,
    /// Bits not yet written, the oldest highest; fewer than 32 between calls.
    buffer: u64,
    bits: u32,
    codes: &'a [HuffmanTable],
}

impl BitWriter<'_> {
    /// Appends the low `size` bits of `value` (at most 32), four bytes going out at a time.
    fn put(&mut self, value: u32, size: u32) {
        self.buffer = (self.buffer << size) | (u64::from(value) & ((1u64 << size) - 1));
        self.bits += size;
        if self.bits >= 32 {
            self.bits -= 32;
            let bytes = ((self.buffer >> self.bits) as u32).to_be_bytes();
            self.push(&bytes);
            self.buffer &= (1u64 << self.bits) - 1;
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if bytes.contains(&0xFF) {
            for &byte in bytes {
                self.out.push(byte);
                if byte == 0xFF {
                    self.out.push(0);
                }
            }
        } else {
            self.out.extend_from_slice(bytes);
        }
    }

    /// `flush_bits`: writes what is left, the last byte filled with ones.
    fn finish(mut self) -> Vec<u8> {
        let pad = (8 - self.bits % 8) % 8;
        self.put(0x7F, pad);
        let bytes = (self.buffer << (32 - self.bits)) as u32;
        let count = (self.bits / 8) as usize;
        self.push(&bytes.to_be_bytes()[..count]);
        self.out
    }
}

impl Sink for BitWriter<'_> {
    fn symbol(&mut self, table: usize, symbol: u8, extra: u32, size: u32) -> Result<()> {
        let (code, length) = self.codes[table].codes[usize::from(symbol)];
        ensure!(length > 0, "a symbol has no Huffman code");
        // A code is at most 16 bits and the extra bits at most 11, so both go in at once.
        self.put((u32::from(code) << size) | extra, u32::from(length) + size);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pattern of the fixtures, which SkiaSharp encoded: flat palette cells and noise in a checkerboard of
    /// 3x2 cells, so the files have hard edges, flat runs and busy blocks.
    fn pattern(width: u32, height: u32) -> RgbaImage {
        const PALETTE: [[u8; 3]; 4] = [[255, 255, 255], [0, 0, 0], [220, 40, 30], [30, 90, 200]];
        let mut state = 0x9E37_79B9u32 ^ (width * 65536 + height);
        let mut image = RgbaImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let mut colour = [0, 0, 0, 255];
                if (x / 3 + y / 2) & 1 == 1 {
                    for channel in &mut colour[..3] {
                        state ^= state << 13;
                        state ^= state >> 17;
                        state ^= state << 5;
                        *channel = (state >> 24) as u8;
                    }
                } else {
                    colour[..3].copy_from_slice(&PALETTE[((x * 7 + y * 3) % 4) as usize]);
                }
                image.put_pixel(x, y, image::Rgba(colour));
            }
        }
        image
    }

    #[test]
    fn files_match_skias_byte_for_byte() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jpeg");
        for (width, height, sampling, tag, quality) in [
            (37, 22, Sampling::Halved, "420", 95),
            (20, 13, Sampling::HalvedAcross, "422", 75),
            (11, 9, Sampling::Whole, "444", 100),
            (17, 18, Sampling::Halved, "420", 0),
            (64, 2, Sampling::Halved, "420", 50),
        ] {
            let name = format!("{width}x{height}-{tag}-q{quality}.jpg");
            let expected = std::fs::read(fixtures.join(&name)).unwrap();
            let ours = encode(&pattern(width, height), [255, 255, 255], sampling, quality).unwrap();
            assert!(ours == expected, "{name} differs from Skia's");
        }
    }

    #[test]
    fn colour_conversion_rounds_as_libjpeg() {
        let all = |r, g, b| (ycc(r, g, b, 0), ycc(r, g, b, 1), ycc(r, g, b, 2));
        assert_eq!(all(0, 0, 0), (0, 128, 128));
        assert_eq!(all(255, 255, 255), (255, 128, 128));
        // Cb and Cr round with a half less one, so pure blue and red stay at 255.
        assert_eq!(ycc(0, 0, 255, 1), 255);
        assert_eq!(ycc(255, 0, 0, 2), 255);
        // A Y exactly halfway between two levels rounds up (a half less one would round it down).
        let (r, g, b) = (0..=255u8)
            .flat_map(|r| (0..=255u8).map(move |g| (r, g)))
            .flat_map(|(r, g)| (0..=255u8).map(move |b| (r, g, b)))
            .find(|&(r, g, b)| (19595 * i32::from(r) + 38470 * i32::from(g) + 7471 * i32::from(b)) & 0xFFFF == 0x8000)
            .unwrap();
        let exact = (19595 * i32::from(r) + 38470 * i32::from(g) + 7471 * i32::from(b)) >> 16;
        assert_eq!(i32::from(ycc(r, g, b, 0)), exact + 1);
    }

    #[test]
    fn quality_scales_the_tables_as_libjpeg() {
        // Quality 95 halves the steps' scale to 10%: the luminance table starts 2, 1, 1 (16, 11, 10).
        assert_eq!(quant_table(&LUMINANCE_QUANT, 95)[..3], [2, 1, 1]);
        // 0 counts as 1 (scale 5000%), and every step stays within a byte.
        assert_eq!(quant_table(&LUMINANCE_QUANT, 0), [255; 64]);
        assert_eq!(quant_table(&CHROMINANCE_QUANT, 100), [1; 64]);
        assert_eq!(quant_table(&LUMINANCE_QUANT, 50), LUMINANCE_QUANT);
    }

    #[test]
    fn the_reciprocal_divides_rounding_to_nearest() {
        // Every step libjpeg can use, over more than the DCT's range (at most 8 x 1024 = 8192).
        for step in 1..=255u32 {
            let divisor = step * 8;
            let (multiplier, correction, shift) = reciprocal(divisor);
            for value in 0..=16384u64 {
                assert_eq!(((value + correction) * multiplier) >> shift, (value + u64::from(divisor / 2)) / u64::from(divisor), "{value} / {divisor}");
            }
        }
    }

    #[test]
    fn huffman_codes_are_a_prefix_code_with_no_all_ones_code() {
        let mut freq = [0u64; 257];
        for (symbol, count) in [(0usize, 1000u64), (1, 500), (2, 200), (0x11, 3), (0xF0, 1), (0x0A, 1)] {
            freq[symbol] = count;
        }
        let table = HuffmanTable::optimal(&mut freq).unwrap();
        let codes: Vec<(u16, u8)> = table.values.iter().map(|&v| table.codes[usize::from(v)]).collect();
        assert_eq!(codes.len(), 6);
        for (i, &(a, la)) in codes.iter().enumerate() {
            assert!(a != (1 << la) - 1, "an all-ones code");
            for &(b, lb) in &codes[i + 1..] {
                let shorter = la.min(lb);
                assert_ne!(a >> (la - shorter), b >> (lb - shorter), "one code is a prefix of another");
            }
        }
        // The most frequent symbol gets the shortest code.
        assert_eq!(table.codes[0].1, codes.iter().map(|c| c.1).min().unwrap());
    }

    #[test]
    fn skewed_frequencies_stay_within_16_bits() {
        // A Fibonacci spread forces lengths past 16 before Annex K.3's shortening.
        let mut freq = [0u64; 257];
        let (mut a, mut b) = (1u64, 1u64);
        for slot in freq.iter_mut().take(30) {
            *slot = a;
            (a, b) = (b, a + b);
        }
        let table = HuffmanTable::optimal(&mut freq).unwrap();
        assert_eq!(table.bits[1..].iter().map(|&n| usize::from(n)).sum::<usize>(), 30);
        assert!(table.values.iter().all(|&v| (1..=16).contains(&table.codes[usize::from(v)].1)));
    }

    #[test]
    fn sizes_past_libjpegs_limit_are_refused() {
        // 65501 x 1 is small in memory, but libjpeg (and so Skia) refuses it.
        let error = encode(&RgbaImage::new(65501, 1), [255, 255, 255], Sampling::Halved, 95).unwrap_err();
        assert!(error.to_string().contains("65500"), "{error}");
        assert!(encode(&RgbaImage::new(65500, 1), [255, 255, 255], Sampling::Halved, 95).is_ok());
    }

    #[test]
    fn a_one_pixel_image_decodes_to_its_colour() {
        let mut image = RgbaImage::new(1, 1);
        image.put_pixel(0, 0, image::Rgba([200, 100, 50, 255]));
        for sampling in [Sampling::Halved, Sampling::HalvedAcross, Sampling::Whole] {
            let decoded = image::load_from_memory(&encode(&image, [255, 255, 255], sampling, 100).unwrap()).unwrap().to_rgb8();
            let pixel = decoded.get_pixel(0, 0).0;
            for (got, want) in pixel.iter().zip([200u8, 100, 50]) {
                assert!(got.abs_diff(want) <= 2, "{sampling:?}: {pixel:?}");
            }
        }
    }
}
