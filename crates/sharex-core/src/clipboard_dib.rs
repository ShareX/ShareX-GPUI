//! A bitmap as the Windows clipboard has it (`ClipboardHelpersEx.ImageFromClipboardDib`): a BMP file without its file
//! header, so nothing says where the pixels start. [`decode`] works it out for the layouts applications write.

use image::ImageDecoder as _;
use image::codecs::bmp::BmpDecoder;

const INFO_HEADER: usize = 40;
const V4_HEADER: usize = 108;
const V5_HEADER: usize = 124;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
/// The red, green and blue masks, at the end of a `BITMAPINFOHEADER` and inside the larger headers.
const MASKS: std::ops::Range<usize> = INFO_HEADER..INFO_HEADER + 12;

/// The picture in `dib` (`CF_DIB` or `CF_DIBV5`) with straight alpha; `None` when it is none or over `limits`.
pub fn decode(dib: Vec<u8>, mut limits: image::Limits) -> Option<image::RgbaImage> {
    let dib = as_the_decoder_reads_it(dib)?;
    let mut decoder = BmpDecoder::new_without_file_header(std::io::Cursor::new(dib)).ok()?;
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    // Many applications leave the alpha byte at 0, some with a mask for it: that is no picture nobody can see.
    if image.pixels().all(|p| p[3] == 0) {
        image.pixels_mut().for_each(|p| p[3] = 255);
    }
    Some(image)
}

fn u32_at(dib: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([dib[at], dib[at + 1], dib[at + 2], dib[at + 3]])
}

fn set_u32(dib: &mut [u8], at: usize, value: u32) {
    dib[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// `dib` in the one layout the decoder takes: the colour masks after a V4 or V5 header too, no colour table before
/// the pixels of a true-colour picture, and an alpha channel only where the header is said to have one.
fn as_the_decoder_reads_it(mut dib: Vec<u8>) -> Option<Vec<u8>> {
    if dib.len() < INFO_HEADER {
        return None;
    }
    let header = u32_at(&dib, 0) as usize;
    if header < INFO_HEADER || header > dib.len() {
        return None;
    }
    let bits = u16::from_le_bytes([dib[14], dib[15]]);
    let (width, height) = (u64::from(u32_at(&dib, 4)), u64::from((u32_at(&dib, 8) as i32).unsigned_abs()));
    let pixels = usize::try_from(width.checked_mul(bits.into())?.div_ceil(32).checked_mul(4)?.checked_mul(height)?).ok()?;
    let table = if bits > 8 { (u32_at(&dib, 32) as usize).checked_mul(4)? } else { 0 };
    let masks_in_header = header == V4_HEADER || header == V5_HEADER;

    // Chrome's: no compression, "the high byte is not used", and an alpha mask that says it is.
    if masks_in_header && bits == 32 && u32_at(&dib, 16) == BI_RGB && u32_at(&dib, 52) == 0xFF00_0000 {
        set_u32(&mut dib, 16, BI_BITFIELDS);
        for (at, mask) in MASKS.step_by(4).zip([0x00FF_0000, 0x0000_FF00, 0x0000_00FF]) {
            set_u32(&mut dib, at, mask);
        }
    }
    let bitfields = u32_at(&dib, 16) == BI_BITFIELDS;
    if bitfields && masks_in_header {
        // The masks are in the header. Windows repeats them after it when it makes the bitmap out of a `CF_DIB`, and the
        // decoder always skips them there; most applications have the pixels there.
        let after = header..header + MASKS.len();
        let repeated = dib.len() >= (after.end).checked_add(table)?.checked_add(pixels)? && dib[after.clone()] == dib[MASKS];
        if !repeated {
            let masks: [u8; 12] = dib[MASKS].try_into().ok()?;
            dib.splice(header..header, masks);
        }
    }
    if table > 0 {
        // The colours a palette display should use, which the decoder takes for pixels.
        let start = header + if bitfields && (masks_in_header || header == INFO_HEADER) { MASKS.len() } else { 0 };
        if dib.len() >= start.checked_add(table)?.checked_add(pixels)? {
            dib.drain(start..start + table);
        }
        set_u32(&mut dib, 32, 0);
    }
    Some(dib)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOURS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];
    const ARGB: [u32; 4] = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000];

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// A header of `size` bytes for a 2x2 picture, bottom-up, with `masks` where a larger header has them.
    fn header(size: u32, bits: u32, compression: u32, table: u32, masks: &[u32]) -> Vec<u8> {
        let mut header = words(&[size, 2, 2, 1 | bits << 16, compression, 0, 0, 0, table, 0]);
        header.extend(words(masks));
        header.resize(size as usize, 0);
        header
    }

    /// The four colours, bottom row first.
    fn pixels(bits: u32, alpha: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for row in [[2, 3], [0, 1]] {
            for i in row {
                let [r, g, b] = COLOURS[i];
                out.extend([b, g, r]);
                if bits == 32 {
                    out.push(alpha);
                }
            }
            if bits == 24 {
                out.extend([0, 0]);
            }
        }
        out
    }

    fn colours(dib: &[Vec<u8>]) -> Option<Vec<[u8; 4]>> {
        decode(dib.concat(), image::Limits::default()).map(|i| i.pixels().map(|p| p.0).collect())
    }

    fn all_with(alpha: u8) -> Option<Vec<[u8; 4]>> {
        Some(COLOURS.map(|[r, g, b]| [r, g, b, alpha]).to_vec())
    }

    #[test]
    fn the_pixels_are_found_after_every_header() {
        let masks = words(&ARGB[..3]);
        for size in [40, 124] {
            assert_eq!(colours(&[header(size, 24, 0, 0, &[]), pixels(24, 0)]), all_with(255), "24 bits, {size}");
            assert_eq!(colours(&[header(size, 32, 0, 0, &[]), pixels(32, 0)]), all_with(255), "32 bits, {size}");
        }
        assert_eq!(colours(&[header(40, 32, 3, 0, &[]), masks.clone(), pixels(32, 0)]), all_with(255));
        for size in [108, 124] {
            // The masks only in the header, and after it too, as Windows makes one.
            assert_eq!(colours(&[header(size, 32, 3, 0, &ARGB), pixels(32, 128)]), all_with(128), "{size}");
            assert_eq!(colours(&[header(size, 32, 3, 0, &ARGB), masks.clone(), pixels(32, 128)]), all_with(128), "{size}");
            assert_eq!(colours(&[header(size, 32, 3, 0, &ARGB[..3]), pixels(32, 0)]), all_with(255), "{size}");
        }
    }

    #[test]
    fn a_colour_table_of_a_true_colour_picture_is_no_pixels() {
        let table = words(&[0x11_2233, 0x44_5566]);
        for size in [40, 124] {
            assert_eq!(colours(&[header(size, 24, 0, 2, &[]), table.clone(), pixels(24, 0)]), all_with(255));
            assert_eq!(colours(&[header(size, 32, 0, 2, &[]), table.clone(), pixels(32, 0)]), all_with(255));
        }
        assert_eq!(colours(&[header(40, 32, 3, 2, &[]), words(&ARGB[..3]), table.clone(), pixels(32, 0)]), all_with(255));
        assert_eq!(colours(&[header(124, 32, 3, 2, &ARGB), table, pixels(32, 9)]), all_with(9));
        // Colours announced that are not there.
        assert_eq!(colours(&[header(40, 24, 0, 2, &[]), pixels(24, 0)]), all_with(255));
    }

    #[test]
    fn alpha_is_read_where_there_is_some() {
        // Chrome's.
        assert_eq!(colours(&[header(124, 32, 0, 0, &[0, 0, 0, ARGB[3]]), pixels(32, 77)]), all_with(77));
        // A mask for an alpha channel that was left empty.
        assert_eq!(colours(&[header(124, 32, 3, 0, &ARGB), pixels(32, 0)]), all_with(255));
    }

    #[test]
    fn a_palette_picture_keeps_its_colours() {
        let palette = words(&[0xFF_0000, 0x00_FF00, 0x00_00FF, 0xFF_FFFF]);
        assert_eq!(colours(&[header(40, 8, 0, 4, &[]), palette, vec![2, 3, 0, 0, 0, 1, 0, 0]]), all_with(255));
    }

    #[test]
    fn broken_or_oversized_data_is_no_picture() {
        assert_eq!(colours(&[]), None);
        assert_eq!(colours(&[vec![0; 60]]), None);
        assert_eq!(colours(&[header(124, 32, 3, 0, &ARGB)]), None);
        assert_eq!(colours(&[header(124, 32, 3, 0, &ARGB)[..60].to_vec()]), None);
        let mut huge = header(124, 32, 3, u32::MAX, &ARGB);
        huge[4..12].fill(0xFF);
        assert_eq!(colours(&[huge, pixels(32, 0)]), None);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(1);
        assert!(decode([header(40, 24, 0, 0, &[]), pixels(24, 0)].concat(), limits).is_none());
    }
}
