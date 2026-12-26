//! HDR screenshot colour correction (`ShareX.ScreenCaptureLib/HDRScreenCapture.cs`, the task's
//! `HDRScreenshotColorCorrection`). On an HDR display the normal (GDI) capture clips bright content to white and shows
//! SDR content at the wrong brightness. The platform reads the display's own HDR frame (scRGB half floats, or HDR10
//! PQ), and this converts it to sRGB and merges it into the capture:
//!
//! - the frame tone-mapped to SDR (the system's tone mapper where there is one, else [`convert_to_srgb`]),
//! - an SDR reference ([`convert_to_sdr_reference`]): the frame at the display's SDR white level, which marks the
//!   pixels whose colour is outside SDR,
//! - [`merge`]: those pixels take the tone-mapped colour; SDR pixels the capture got wrong take the reference; the
//!   rest keep the capture's own.
//!
//! All of it works on plain pixel rows, so it is tested without a display.

use crate::PixelRect;
use image::RgbaImage;
use rayon::prelude::*;

/// The nits of SDR white in scene-referred scRGB (1.0).
const SCENE_REFERRED_SDR_WHITE_NITS: f32 = 80.0;
/// The peak brightness assumed when the display reports none.
pub const DEFAULT_HDR_PEAK_NITS: f32 = 1000.0;
/// Where the tone curve starts bending.
const TONE_MAP_KNEE: f32 = 0.75;
/// How far above SDR white (1.0) the tone curve takes over in full. Between the two it is blended in: the curve gives
/// white itself 0.88, so starting it at once put a dark edge around highlights, and greyed a white that rounding in the
/// frame's format left just above 1.0.
const TONE_MAP_BLEND: f32 = 0.25;
/// How far, per channel, the capture may be from the SDR reference and still count as right.
const SDR_REFERENCE_TOLERANCE: i32 = 4;

/// The pixel format of a display's HDR frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrFormat {
    /// `R16G16B16A16_FLOAT`: linear scRGB half floats, 8 bytes a pixel.
    ScRgb16,
    /// `R10G10B10A2_UNORM`: HDR10, BT.2020 primaries with the PQ curve, 4 bytes a pixel.
    Hdr10,
}

impl HdrFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            HdrFormat::ScRgb16 => 8,
            HdrFormat::Hdr10 => 4,
        }
    }
}

/// A frame as the display holds it: `height` rows `pitch` bytes apart.
#[derive(Clone, Copy, Debug)]
pub struct HdrFrame<'a> {
    pub data: &'a [u8],
    pub pitch: usize,
    pub width: u32,
    pub height: u32,
    pub format: HdrFormat,
}

impl HdrFrame<'_> {
    /// Whether `data` holds every row.
    pub fn is_complete(&self) -> bool {
        let row = self.width as usize * self.format.bytes_per_pixel();
        self.width > 0 && self.height > 0 && self.pitch >= row && self.data.len() >= self.pitch * (self.height as usize - 1) + row
    }

    /// The linear light of every channel value of the format ([`HdrFrame::linear`] looks them up).
    fn levels(&self, sdr_white_scale: f32) -> Vec<f32> {
        match self.format {
            HdrFormat::ScRgb16 => (0..=u16::MAX).map(|half| half_to_f32(half) / sdr_white_scale).collect(),
            HdrFormat::Hdr10 => (0..=0x3FFu16).map(|code| pq_to_linear(code as f32 / 1023.0, sdr_white_scale)).collect(),
        }
    }

    /// The channel values of the pixel at `x, y`.
    fn channels(&self, x: usize, y: usize) -> [usize; 3] {
        let at = y * self.pitch + x * self.format.bytes_per_pixel();
        match self.format {
            HdrFormat::ScRgb16 => [0, 2, 4].map(|i| u16::from_le_bytes([self.data[at + i], self.data[at + i + 1]]) as usize),
            HdrFormat::Hdr10 => {
                let p = u32::from_le_bytes([self.data[at], self.data[at + 1], self.data[at + 2], self.data[at + 3]]);
                [0, 10, 20].map(|shift| ((p >> shift) & 0x3FF) as usize)
            }
        }
    }

    /// The pixel at `x, y` in linear sRGB primaries, 1.0 being SDR white. `levels` are [`HdrFrame::levels`].
    fn linear(&self, x: usize, y: usize, levels: &[f32]) -> [f32; 3] {
        let channels = self.channels(x, y).map(|value| levels[value]);
        match self.format {
            HdrFormat::ScRgb16 => channels,
            HdrFormat::Hdr10 => rec2020_to_srgb(channels),
        }
    }

    /// An image of the frame's size with the pixels `pixel(x, y)`, its rows made on several threads.
    fn map(&self, pixel: impl Fn(usize, usize) -> [u8; 4] + Sync) -> RgbaImage {
        let mut image = RgbaImage::new(self.width, self.height);
        image.par_chunks_mut((self.width as usize * 4).max(1)).enumerate().for_each(|(y, row)| {
            for (x, out) in row.chunks_exact_mut(4).enumerate() {
                out.copy_from_slice(&pixel(x, y));
            }
        });
        image
    }
}

/// An IEEE 754 half float.
pub fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = ((h >> 10) & 0x1F) as i32;
    let fraction = (h & 0x3FF) as f32;
    match exponent {
        0 => sign * fraction * 2f32.powi(-24),
        31 if fraction == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// `PqToLinearSrgb`: an SMPTE ST 2084 code value, as linear light with 1.0 at the SDR white level.
pub fn pq_to_linear(encoded: f32, sdr_white_scale: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 32.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 128.0;
    const C3: f32 = 2392.0 / 128.0;
    let power = encoded.clamp(0.0, 1.0).powf(1.0 / M2);
    let normalized = ((power - C1).max(0.0) / (C2 - C3 * power).max(0.00001)).powf(1.0 / M1);
    normalized * 10000.0 / (SCENE_REFERRED_SDR_WHITE_NITS * sdr_white_scale)
}

/// `ConvertRec2020ToSrgb`: linear BT.2020 to linear sRGB primaries.
pub fn rec2020_to_srgb([r, g, b]: [f32; 3]) -> [f32; 3] {
    [
        1.660491 * r - 0.587641 * g - 0.072850 * b,
        -0.124550 * r + 1.1329 * g - 0.008349 * b,
        -0.018151 * r - 0.100579 * g + 1.11873 * b,
    ]
}

/// `LinearToSrgbByte`: the sRGB curve, as a byte.
pub fn linear_to_srgb_byte(value: f32) -> u8 {
    // NaN counts as black, as `Math.Clamp` makes it nothing brighter.
    let v = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
    let encoded = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// `ToneMapShoulder`: values up to the knee stay; above it a curve brings `relative_peak` down to 1.
pub fn tone_map_shoulder(value: f32, relative_peak: f32) -> f32 {
    if value <= TONE_MAP_KNEE {
        return value.max(0.0);
    }
    let peak = relative_peak.max(TONE_MAP_KNEE + 0.001);
    let normalized = ((value - TONE_MAP_KNEE) / (peak - TONE_MAP_KNEE)).clamp(0.0, 1.0);
    let strength = (peak - TONE_MAP_KNEE) / (1.0 - TONE_MAP_KNEE);
    let shoulder = strength * normalized / (1.0 + (strength - 1.0) * normalized);
    TONE_MAP_KNEE + (1.0 - TONE_MAP_KNEE) * shoulder
}

/// `ToneMapAndCompressGamut`: colours inside SDR stay as they are; brighter ones are tone-mapped by their luminance,
/// then brought into sRGB towards grey, keeping their luminance and hue direction. Just above SDR white the clipped
/// colour is blended into that ([`TONE_MAP_BLEND`], not in ShareX), so the result has no step there.
pub fn tone_map_and_compress_gamut(rgb: [f32; 3], relative_peak: f32) -> [f32; 3] {
    let [mut r, mut g, mut b] = rgb.map(|c| c.max(0.0));
    let brightest = r.max(g).max(b);
    if brightest <= 1.0 {
        return [r, g, b];
    }
    let clipped = [r.min(1.0), g.min(1.0), b.min(1.0)];
    let luminance = r * 0.2126 + g * 0.7152 + b * 0.0722;
    let mapped = tone_map_shoulder(luminance, relative_peak);
    if luminance > 0.00001 {
        let scale = mapped / luminance;
        (r, g, b) = (r * scale, g * scale, b * scale);
    }
    let maximum = r.max(g).max(b);
    if maximum > 1.0 {
        let gray = mapped.clamp(0.0, 1.0);
        let chroma = if maximum > gray { (1.0 - gray) / (maximum - gray) } else { 0.0 };
        (r, g, b) = (gray + (r - gray) * chroma, gray + (g - gray) * chroma, gray + (b - gray) * chroma);
    }
    if brightest >= 1.0 + TONE_MAP_BLEND {
        return [r, g, b];
    }
    let t = (brightest - 1.0) / TONE_MAP_BLEND;
    let weight = t * t * (3.0 - 2.0 * t);
    let blend = |clipped: f32, mapped: f32| clipped + (mapped - clipped) * weight;
    [blend(clipped[0], r), blend(clipped[1], g), blend(clipped[2], b)]
}

/// `GetPeakNits`: the display's peak, or 1000 nits when it reports nothing usable.
pub fn peak_nits(max_luminance: f32) -> f32 {
    if !max_luminance.is_finite() || max_luminance < SCENE_REFERRED_SDR_WHITE_NITS { DEFAULT_HDR_PEAK_NITS } else { max_luminance }
}

/// `ConvertToSrgb`: the frame tone-mapped to sRGB by ShareX's own curve, opaque.
pub fn convert_to_srgb(frame: &HdrFrame, sdr_white_scale: f32, peak_nits: f32) -> RgbaImage {
    let relative_peak = (peak_nits / (SCENE_REFERRED_SDR_WHITE_NITS * sdr_white_scale)).clamp(1.25, 125.0);
    let levels = frame.levels(sdr_white_scale);
    frame.map(|x, y| {
        let [r, g, b] = tone_map_and_compress_gamut(frame.linear(x, y, &levels), relative_peak);
        [linear_to_srgb_byte(r), linear_to_srgb_byte(g), linear_to_srgb_byte(b), 255]
    })
}

/// `ConvertToSdrReference`: the frame at the SDR white level, clipped. Alpha marks the pixels outside SDR (255) for
/// [`merge`]; it is not transparency.
pub fn convert_to_sdr_reference(frame: &HdrFrame, sdr_white_scale: f32) -> RgbaImage {
    let sdr = |c: f32| c.is_finite() && (0.0..=1.0).contains(&c);
    let levels = frame.levels(sdr_white_scale);
    if frame.format == HdrFormat::ScRgb16 {
        // Each channel depends on its own half only, so its byte is looked up as well.
        let bytes: Vec<(u8, bool)> = levels.iter().map(|&c| (linear_to_srgb_byte(c), sdr(c))).collect();
        return frame.map(|x, y| {
            let [r, g, b] = frame.channels(x, y).map(|half| bytes[half]);
            [r.0, g.0, b.0, if r.1 && g.1 && b.1 { 0 } else { 255 }]
        });
    }
    frame.map(|x, y| {
        let [r, g, b] = frame.linear(x, y, &levels);
        let extended = !(sdr(r) && sdr(g) && sdr(b));
        [linear_to_srgb_byte(r), linear_to_srgb_byte(g), linear_to_srgb_byte(b), if extended { 255 } else { 0 }]
    })
}

/// The display's rotation, which the frame is not turned by (`DXGI_MODE_ROTATION`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    None,
    Rotate90,
    Rotate180,
    Rotate270,
}

/// `RotateOutput`: the frame turned clockwise as the display shows it.
pub fn rotate(image: RgbaImage, rotation: Rotation) -> RgbaImage {
    match rotation {
        Rotation::None => image,
        Rotation::Rotate90 => image::imageops::rotate90(&image),
        Rotation::Rotate180 => image::imageops::rotate180(&image),
        Rotation::Rotate270 => image::imageops::rotate270(&image),
    }
}

/// One HDR display's frame, converted: `tone_mapped`, and the SDR reference when it could be made (the system's tone
/// mapper ran; with ShareX's own curve there is none and every pixel takes the tone-mapped colour).
pub struct CorrectedOutput {
    /// Where the display is on the desktop.
    pub bounds: PixelRect,
    pub tone_mapped: RgbaImage,
    pub reference: Option<RgbaImage>,
}

/// `CopyOutputIntersection` and `CopyToneMappedPixels`: puts the part of `output` inside `capture` (the desktop
/// rectangle `capture_rect` holds) into it.
pub fn merge(capture: &mut RgbaImage, capture_rect: PixelRect, output: &CorrectedOutput) {
    let Some(i) = capture_rect.intersect(&output.bounds) else { return };
    let (sx, sy) = ((i.x - output.bounds.x) as u32, (i.y - output.bounds.y) as u32);
    let (dx, dy) = ((i.x - capture_rect.x) as u32, (i.y - capture_rect.y) as u32);
    for y in 0..i.height {
        for x in 0..i.width {
            let (cx, cy, ox, oy) = (dx + x, dy + y, sx + x, sy + y);
            if cx >= capture.width() || cy >= capture.height() || ox >= output.tone_mapped.width() || oy >= output.tone_mapped.height() {
                continue;
            }
            let tone = *output.tone_mapped.get_pixel(ox, oy);
            let Some(reference) = &output.reference else {
                capture.put_pixel(cx, cy, tone);
                continue;
            };
            let r = *reference.get_pixel(ox, oy);
            let px = capture.get_pixel_mut(cx, cy);
            if r[3] != 0 {
                // Outside SDR: the tone-mapped colour, whatever the capture clipped it to.
                *px = image::Rgba([tone[0], tone[1], tone[2], 255]);
            } else if (0..3).any(|c| (px[c] as i32 - r[c] as i32).abs() > SDR_REFERENCE_TOLERANCE) {
                // SDR content from HDR-aware apps, which the capture shows at the wrong brightness.
                *px = image::Rgba([r[0], r[1], r[2], 255]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half(v: f32) -> u16 {
        // Enough for the test values: normal halves.
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
        let frac = ((bits >> 13) & 0x3FF) as u16;
        if v == 0.0 { sign } else { sign | ((exp as u16) << 10) | frac }
    }

    fn scrgb_frame(pixels: &[[f32; 3]]) -> Vec<u8> {
        pixels.iter().flat_map(|p| [half(p[0]), half(p[1]), half(p[2]), half(1.0)].into_iter().flat_map(u16::to_le_bytes)).collect()
    }

    #[test]
    fn halves_decode() {
        assert_eq!(half_to_f32(0x3C00), 1.0);
        assert_eq!(half_to_f32(0x4000), 2.0);
        assert_eq!(half_to_f32(0xC000), -2.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
        assert!(half_to_f32(0x7C00).is_infinite() && half_to_f32(0x7E00).is_nan());
    }

    #[test]
    fn pq_gives_nits_over_sdr_white() {
        // PQ 0.5 is about 92 nits; with Windows' default SDR white (80 nits, scale 1) that is about 1.15.
        let v = pq_to_linear(0.5, 1.0);
        assert!((v - 92.25 / 80.0).abs() < 0.01, "{v}");
        assert!((pq_to_linear(1.0, 1.0) - 125.0).abs() < 0.01);
        assert_eq!(pq_to_linear(0.0, 1.0), 0.0);
        // A brighter SDR white level makes the same light relatively darker.
        assert!((pq_to_linear(0.5, 2.5) * 2.5 - v).abs() < 0.001);
    }

    #[test]
    fn srgb_bytes_follow_the_curve() {
        assert_eq!(linear_to_srgb_byte(0.0), 0);
        assert_eq!(linear_to_srgb_byte(1.0), 255);
        assert_eq!(linear_to_srgb_byte(0.5), 188);
        assert_eq!(linear_to_srgb_byte(0.002), 7);
        assert_eq!(linear_to_srgb_byte(4.0), 255);
        assert_eq!(linear_to_srgb_byte(f32::NAN), 0);
    }

    #[test]
    fn sdr_colours_are_left_alone_and_bright_ones_compressed() {
        assert_eq!(tone_map_and_compress_gamut([0.2, 0.5, 1.0], 12.5), [0.2, 0.5, 1.0]);
        assert_eq!(tone_map_and_compress_gamut([-0.1, 0.5, 0.7], 12.5), [0.0, 0.5, 0.7]);
        let [r, g, b] = tone_map_and_compress_gamut([6.0, 6.0, 6.0], 12.5);
        assert!(r < 1.0 && r > TONE_MAP_KNEE && (r - g).abs() < 1e-6 && (g - b).abs() < 1e-6, "{r}");
        // A saturated bright red stays red and in range.
        let [r, g, b] = tone_map_and_compress_gamut([8.0, 0.5, 0.2], 12.5);
        assert!(r <= 1.0 + 1e-6 && r > g && g > b && b >= 0.0, "{r} {g} {b}");
        assert_eq!(tone_map_shoulder(0.5, 12.5), 0.5);
        assert!((tone_map_shoulder(12.5, 12.5) - 1.0).abs() < 1e-6);
    }

    /// Just above SDR white there is no step down (ShareX's curve goes from 255 to 241 there): a white that rounding
    /// left above 1.0 stays white, neighbouring brightnesses stay neighbours, and highlights still have detail.
    #[test]
    fn the_curve_starts_without_a_step_at_sdr_white() {
        for relative_peak in [1.25, 2.0, 5.0, 12.5] {
            let grey = |v: f32| linear_to_srgb_byte(tone_map_and_compress_gamut([v; 3], relative_peak)[0]);
            // Half of a 10-bit PQ step around SDR white is about 0.5 %, a half float's less than 0.1 %.
            for v in [1.0, 1.0005, 1.001, 1.005, 1.01] {
                assert_eq!(grey(v), 255, "{v} of {relative_peak}");
            }
            for (name, colour) in [("grey", [1.0, 1.0, 1.0]), ("yellow", [1.0, 0.8, 0.1]), ("blue", [0.05, 0.1, 1.0])] {
                let at = |step: i32| tone_map_and_compress_gamut(colour.map(|c| c * (0.9 + step as f32 * 0.001)), relative_peak).map(linear_to_srgb_byte);
                for step in 0..1000 {
                    let (a, b) = (at(step), at(step + 1));
                    assert!(a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 2), "{name}, step {step} of {relative_peak}: {a:?} {b:?}");
                }
            }
        }
        let grey = |v: f32| linear_to_srgb_byte(tone_map_and_compress_gamut([v; 3], 5.0)[0]);
        assert!((240..255).contains(&grey(1.25)) && grey(1.25) < grey(2.5), "{} {}", grey(1.25), grey(2.5));
    }

    #[test]
    fn rec2020_white_stays_white() {
        let [r, g, b] = rec2020_to_srgb([1.0, 1.0, 1.0]);
        assert!((r - 1.0).abs() < 1e-4 && (g - 1.0).abs() < 1e-4 && (b - 1.0).abs() < 1e-4);
    }

    #[test]
    fn frames_convert_with_the_white_level() {
        let data = scrgb_frame(&[[1.0, 1.0, 1.0], [2.5, 2.5, 2.5], [5.0, 0.0, 0.0]]);
        let frame = HdrFrame { data: &data, pitch: 24, width: 3, height: 1, format: HdrFormat::ScRgb16 };
        assert!(frame.is_complete());
        // At a 2.5 SDR white scale (200 nits) scRGB 2.5 is SDR white.
        let reference = convert_to_sdr_reference(&frame, 2.5);
        assert_eq!(reference.get_pixel(1, 0).0, [255, 255, 255, 0]);
        assert_eq!(reference.get_pixel(0, 0)[3], 0);
        assert_eq!(reference.get_pixel(2, 0)[3], 255);
        let tone = convert_to_srgb(&frame, 1.0, 1000.0);
        assert_eq!(tone.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert!(tone.get_pixel(2, 0)[0] > 200 && tone.get_pixel(2, 0)[3] == 255);
        // HDR10: PQ 0.508 is about 100 nits, SDR white at 100 nits (scale 1.25).
        let p: u32 = 520 | (520 << 10) | (520 << 20);
        let data = p.to_le_bytes().to_vec();
        let frame = HdrFrame { data: &data, pitch: 4, width: 1, height: 1, format: HdrFormat::Hdr10 };
        let v = convert_to_sdr_reference(&frame, 1.25).get_pixel(0, 0).0;
        assert!(v[0] >= 250 && v[0] == v[1] && v[1] == v[2], "{v:?}");
        let short = HdrFrame { data: &data[..3], pitch: 4, width: 1, height: 1, format: HdrFormat::Hdr10 };
        assert!(!short.is_complete());
    }

    /// The looked-up conversion gives the bytes of the plain formulas, for every channel value of both formats.
    #[test]
    fn frames_convert_as_the_formulas_do() {
        const SCALE: f32 = 2.5;
        let sdr = |c: f32| c.is_finite() && (0.0..=1.0).contains(&c);
        let check = |frame: HdrFrame, linear: &dyn Fn(usize, usize) -> [f32; 3]| {
            let reference = convert_to_sdr_reference(&frame, SCALE);
            let tone = convert_to_srgb(&frame, SCALE, 1000.0);
            for (x, y, pixel) in reference.enumerate_pixels() {
                let c = linear(x as usize, y as usize);
                let [r, g, b] = c.map(linear_to_srgb_byte);
                assert_eq!(pixel.0, [r, g, b, if c.iter().all(|&c| sdr(c)) { 0 } else { 255 }], "{x}, {y}");
                let [r, g, b] = tone_map_and_compress_gamut(c, 5.0).map(linear_to_srgb_byte);
                assert_eq!(tone.get_pixel(x, y).0, [r, g, b, 255], "{x}, {y}");
            }
        };
        // Rows with padding after them, as a mapped texture has.
        let halves = |x: usize, y: usize| [(y * 256 + x) as u16, (y * 256 + x) as u16 ^ 0x0155, 0x3C00];
        let mut data = vec![0u8; (256 * 8 + 16) * 256];
        for (y, row) in data.chunks_exact_mut(256 * 8 + 16).enumerate() {
            for (x, pixel) in row[..256 * 8].chunks_exact_mut(8).enumerate() {
                for (channel, half) in pixel.chunks_exact_mut(2).zip(halves(x, y)) {
                    channel.copy_from_slice(&half.to_le_bytes());
                }
            }
        }
        let frame = HdrFrame { data: &data, pitch: 256 * 8 + 16, width: 256, height: 256, format: HdrFormat::ScRgb16 };
        check(frame, &|x, y| halves(x, y).map(|half| half_to_f32(half) / SCALE));

        let codes = |x: usize, y: usize| [(y * 32 + x) as u32, 1023 - (y * 32 + x) as u32, (x * 33) as u32];
        let data: Vec<u8> = (0..1024).flat_map(|i| { let [r, g, b] = codes(i % 32, i / 32); (r | g << 10 | b << 20).to_le_bytes() }).collect();
        let frame = HdrFrame { data: &data, pitch: 128, width: 32, height: 32, format: HdrFormat::Hdr10 };
        check(frame, &|x, y| rec2020_to_srgb(codes(x, y).map(|code| pq_to_linear(code as f32 / 1023.0, SCALE))));
    }

    #[test]
    fn merge_takes_the_tone_mapped_and_reference_pixels_it_should() {
        let output = CorrectedOutput {
            bounds: PixelRect { x: 100, y: 0, width: 3, height: 1 },
            tone_mapped: RgbaImage::from_raw(3, 1, vec![10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255]).unwrap(),
            // Extended, SDR, SDR.
            reference: Some(RgbaImage::from_raw(3, 1, vec![99, 99, 99, 255, 50, 50, 50, 0, 70, 70, 70, 0]).unwrap()),
        };
        // The capture covers x 99..103: one pixel left of the display, which stays as captured.
        let mut capture = RgbaImage::from_raw(4, 1, vec![1, 1, 1, 255, 255, 255, 255, 255, 52, 52, 52, 255, 200, 200, 200, 255]).unwrap();
        merge(&mut capture, PixelRect { x: 99, y: 0, width: 4, height: 1 }, &output);
        assert_eq!(capture.get_pixel(0, 0).0, [1, 1, 1, 255]);
        assert_eq!(capture.get_pixel(1, 0).0, [10, 10, 10, 255], "extended: tone-mapped");
        assert_eq!(capture.get_pixel(2, 0).0, [52, 52, 52, 255], "within the tolerance: the capture's own");
        assert_eq!(capture.get_pixel(3, 0).0, [70, 70, 70, 255], "SDR the capture got wrong: the reference");
        // Without a reference every pixel of the display takes the tone-mapped colour.
        let mut capture = RgbaImage::new(2, 1);
        let plain = CorrectedOutput { reference: None, ..output };
        merge(&mut capture, PixelRect { x: 101, y: 0, width: 2, height: 1 }, &plain);
        assert_eq!(capture.into_raw(), vec![20, 20, 20, 255, 30, 30, 30, 255]);
    }

    #[test]
    fn peaks_fall_back_to_a_thousand_nits() {
        assert_eq!(peak_nits(600.0), 600.0);
        assert_eq!(peak_nits(0.0), 1000.0);
        assert_eq!(peak_nits(f32::NAN), 1000.0);
    }
}
