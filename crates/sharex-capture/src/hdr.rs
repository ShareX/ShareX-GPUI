//! HDR screenshot colour correction (`ShareX.ScreenCaptureLib/HDRScreenCapture.cs`, the task's
//! `HDRScreenshotColorCorrection`). On an HDR display the normal (GDI) capture clips bright content to white and shows
//! SDR content at the wrong brightness. The platform reads the display's own HDR frame (scRGB half floats, or HDR10
//! PQ), and this converts it to sRGB and merges it into the capture:
//!
//! - SDR pixels keep the capture's own colour, or take the frame's where the capture got it wrong,
//! - pixels outside SDR take the frame's colour through ShareX's tone curve ([`tone_map_and_clip`]).
//!
//! On Windows [`correct`] decides and converts each pixel in one pass, straight into the capture. On macOS the whole
//! display is converted ([`convert_to_srgb`]) and scaled first, then copied in by [`merge`].
//!
//! All of it works on plain pixel rows, so it is tested without a display.

use crate::PixelRect;
use image::RgbaImage;
use rayon::prelude::*;
use std::sync::LazyLock;

/// The nits of SDR white in scene-referred scRGB (1.0).
const SCENE_REFERRED_SDR_WHITE_NITS: f32 = 80.0;
/// The peak brightness assumed when the display reports none.
pub const DEFAULT_HDR_PEAK_NITS: f32 = 1000.0;
/// The brightest finite half float.
const HALF_MAX: f32 = 65504.0;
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
    /// Half floats as macOS gives them, 8 bytes a pixel: with the sRGB curve when `encoded`, and in Display P3's
    /// primaries when `display_p3`.
    Extended16 { encoded: bool, display_p3: bool },
    /// `R10G10B10A2_UNORM`: HDR10, BT.2020 primaries with the PQ curve, 4 bytes a pixel.
    Hdr10,
}

impl HdrFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            HdrFormat::ScRgb16 | HdrFormat::Extended16 { .. } => 8,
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
            HdrFormat::Extended16 { encoded: true, .. } => (0..=u16::MAX).map(|half| extended_srgb_to_linear(half_to_f32(half)) / sdr_white_scale).collect(),
            HdrFormat::ScRgb16 | HdrFormat::Extended16 { .. } => (0..=u16::MAX).map(|half| half_to_f32(half) / sdr_white_scale).collect(),
            HdrFormat::Hdr10 => (0..=0x3FFu16).map(|code| pq_to_linear(code as f32 / 1023.0, sdr_white_scale)).collect(),
        }
    }

    /// The channel values of the pixel at `x, y`.
    fn channels(&self, x: usize, y: usize) -> [usize; 3] {
        let at = y * self.pitch + x * self.format.bytes_per_pixel();
        match self.format {
            HdrFormat::ScRgb16 | HdrFormat::Extended16 { .. } => [0, 2, 4].map(|i| u16::from_le_bytes([self.data[at + i], self.data[at + i + 1]]) as usize),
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
            HdrFormat::Extended16 { display_p3: true, .. } => display_p3_to_srgb(channels),
            HdrFormat::ScRgb16 | HdrFormat::Extended16 { .. } => channels,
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

/// Linear Display P3 to linear sRGB primaries.
fn display_p3_to_srgb([r, g, b]: [f32; 3]) -> [f32; 3] {
    [
        1.2249402 * r - 0.2249402 * g,
        -0.042057 * r + 1.042057 * g,
        -0.0196376 * r - 0.078636 * g + 1.0982736 * b,
    ]
}

/// The sRGB curve undone, also above white and, mirrored, below black, where extended colours are.
fn extended_srgb_to_linear(value: f32) -> f32 {
    let v = value.abs();
    let linear = if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    linear.copysign(value)
}

/// `LinearToSrgbByte`: the sRGB curve, as a byte.
pub fn linear_to_srgb_byte(value: f32) -> u8 {
    // NaN counts as black, as `Math.Clamp` makes it nothing brighter.
    let v = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
    let encoded = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// [`linear_to_srgb_byte`] without its power function, for the pixels of a whole frame: the same byte for every value.
struct SrgbEncoder {
    /// The byte at the start of each of [`Self::STEPS`] equal parts of 0..=1.
    starts: Vec<u8>,
    /// The smallest value that gives each byte.
    from: [f32; 256],
}

static SRGB_ENCODER: LazyLock<SrgbEncoder> = LazyLock::new(SrgbEncoder::new);

impl SrgbEncoder {
    /// Fine enough that a part holds at most two steps of the curve where it is steepest.
    const STEPS: usize = 4096;

    fn new() -> SrgbEncoder {
        let mut from = [0.0; 256];
        for (byte, from) in from.iter_mut().enumerate().skip(1) {
            // Positive floats are ordered as their bits are.
            let (mut below, mut at) = (0f32.to_bits(), 1f32.to_bits());
            while at - below > 1 {
                let middle = below + (at - below) / 2;
                if linear_to_srgb_byte(f32::from_bits(middle)) as usize >= byte { at = middle } else { below = middle }
            }
            *from = f32::from_bits(at);
        }
        let starts = (0..=Self::STEPS).map(|i| linear_to_srgb_byte(i as f32 / Self::STEPS as f32)).collect();
        SrgbEncoder { starts, from }
    }

    fn encode(&self, value: f32) -> u8 {
        // NaN stays NaN here, which the cast below makes 0, as `linear_to_srgb_byte` does.
        let value = value.clamp(0.0, 1.0);
        let mut byte = self.starts[(value * Self::STEPS as f32) as usize];
        while byte < 255 && value >= self.from[byte as usize + 1] {
            byte += 1;
        }
        byte
    }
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

/// Colours inside SDR stay as they are; brighter ones are tone-mapped by their luminance, then clipped to sRGB. ShareX's
/// `ToneMapAndCompressGamut` moves them towards grey instead of clipping, which turns bright colours white: Windows'
/// tone mapper keeps them, as this does. Just above SDR white the clipped colour is blended into the tone-mapped one
/// ([`TONE_MAP_BLEND`], not in ShareX), so the result has no step there.
pub fn tone_map_and_clip(rgb: [f32; 3], relative_peak: f32) -> [f32; 3] {
    // A half float can hold infinity, which the curve would turn into NaN, and so into black: the brightest finite one
    // instead. `clamp` would keep a NaN.
    let [r, g, b] = rgb.map(|c| c.max(0.0).min(HALF_MAX));
    let brightest = r.max(g).max(b);
    if brightest <= 1.0 {
        return [r, g, b];
    }
    // Above 0: the brightest channel is above 1.
    let luminance = r * 0.2126 + g * 0.7152 + b * 0.0722;
    let scale = tone_map_shoulder(luminance, relative_peak) / luminance;
    let t = ((brightest - 1.0) / TONE_MAP_BLEND).min(1.0);
    let weight = t * t * (3.0 - 2.0 * t);
    [r, g, b].map(|c| {
        let (clipped, mapped) = (c.min(1.0), (c * scale).min(1.0));
        clipped + (mapped - clipped) * weight
    })
}

/// `GetPeakNits`: the display's peak, or 1000 nits when it reports nothing usable.
pub fn peak_nits(max_luminance: f32) -> f32 {
    if !max_luminance.is_finite() || max_luminance < SCENE_REFERRED_SDR_WHITE_NITS { DEFAULT_HDR_PEAK_NITS } else { max_luminance }
}

/// The display's peak as a multiple of its SDR white.
fn relative_peak(peak_nits: f32, sdr_white_scale: f32) -> f32 {
    (peak_nits / (SCENE_REFERRED_SDR_WHITE_NITS * sdr_white_scale)).clamp(1.25, 125.0)
}

/// `ConvertToSrgb`: the frame tone-mapped to sRGB by ShareX's own curve, opaque.
pub fn convert_to_srgb(frame: &HdrFrame, sdr_white_scale: f32, peak_nits: f32) -> RgbaImage {
    let relative_peak = relative_peak(peak_nits, sdr_white_scale);
    let levels = frame.levels(sdr_white_scale);
    let srgb = &*SRGB_ENCODER;
    frame.map(|x, y| {
        let [r, g, b] = tone_map_and_clip(frame.linear(x, y, &levels), relative_peak);
        [srgb.encode(r), srgb.encode(g), srgb.encode(b), 255]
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

impl Rotation {
    /// `RotateOutput`: the frame's size as the display shows it.
    fn shown_size(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Rotation::None | Rotation::Rotate180 => (width, height),
            Rotation::Rotate90 | Rotation::Rotate270 => (height, width),
        }
    }

    /// Where the pixel the display shows at `x, y` is in a frame of `width` x `height`, which it turns clockwise.
    fn frame_position(self, x: usize, y: usize, width: usize, height: usize) -> (usize, usize) {
        match self {
            Rotation::None => (x, y),
            Rotation::Rotate90 => (y, height - 1 - x),
            Rotation::Rotate180 => (width - 1 - x, height - 1 - y),
            Rotation::Rotate270 => (width - 1 - y, x),
        }
    }
}

/// The display a frame was read from.
#[derive(Clone, Copy, Debug)]
pub struct HdrDisplay {
    /// Where it is on the desktop.
    pub bounds: PixelRect,
    pub rotation: Rotation,
    /// Its SDR content brightness over 80 nits.
    pub sdr_white_scale: f32,
    pub peak_nits: f32,
}

/// `CopyToneMappedPixels`: corrects the part of `capture` (whose top left pixel is at `origin` on the desktop) that is
/// on `display` from its `frame`, each pixel decided and converted once. Pixels outside SDR take the tone-mapped
/// colour, whatever the capture clipped them to; SDR pixels the capture shows at the wrong brightness (HDR-aware apps)
/// take the frame's; the rest keep the capture's own. `false` when the frame does not fit the display.
pub fn correct(capture: &mut RgbaImage, origin: (i32, i32), frame: &HdrFrame, display: &HdrDisplay) -> bool {
    let HdrDisplay { bounds, rotation, sdr_white_scale, peak_nits } = *display;
    if !frame.is_complete() || rotation.shown_size(frame.width, frame.height) != (bounds.width, bounds.height) {
        return false;
    }
    let capture_rect = PixelRect { x: origin.0, y: origin.1, width: capture.width(), height: capture.height() };
    let Some(part) = capture_rect.intersect(&bounds) else { return true };
    let (from_x, from_y) = ((part.x - bounds.x) as usize, (part.y - bounds.y) as usize);
    let (to_x, to_y) = ((part.x - capture_rect.x) as usize, (part.y - capture_rect.y) as usize);
    let (frame_width, frame_height) = (frame.width as usize, frame.height as usize);

    let relative_peak = relative_peak(peak_nits, sdr_white_scale);
    let is_sdr = |c: f32| (0.0..=1.0).contains(&c);
    let levels = frame.levels(sdr_white_scale);
    let srgb = &*SRGB_ENCODER;
    // An scRGB channel depends on its own half only, so its byte is looked up as well.
    let bytes: Vec<(u8, bool)> = match frame.format {
        HdrFormat::ScRgb16 => levels.iter().map(|&c| (srgb.encode(c), is_sdr(c))).collect(),
        HdrFormat::Extended16 { .. } | HdrFormat::Hdr10 => Vec::new(),
    };
    // The frame's colour when it is inside SDR.
    let sdr_colour = |x: usize, y: usize| -> Option<[u8; 3]> {
        match frame.format {
            HdrFormat::ScRgb16 => {
                let [r, g, b] = frame.channels(x, y).map(|half| bytes[half]);
                (r.1 && g.1 && b.1).then_some([r.0, g.0, b.0])
            }
            HdrFormat::Extended16 { .. } | HdrFormat::Hdr10 => {
                let linear = frame.linear(x, y, &levels);
                linear.into_iter().all(is_sdr).then(|| linear.map(|c| srgb.encode(c)))
            }
        }
    };

    let stride = capture.width() as usize * 4;
    capture.par_chunks_mut(stride).skip(to_y).take(part.height as usize).enumerate().for_each(|(row, pixels)| {
        let pixels = &mut pixels[to_x * 4..][..part.width as usize * 4];
        for (column, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = rotation.frame_position(from_x + column, from_y + row, frame_width, frame_height);
            let [r, g, b] = match sdr_colour(x, y) {
                Some(sdr) if pixel.iter().zip(sdr).all(|(&own, sdr)| (own as i32 - sdr as i32).abs() <= SDR_REFERENCE_TOLERANCE) => continue,
                Some(sdr) => sdr,
                None => tone_map_and_clip(frame.linear(x, y, &levels), relative_peak).map(|c| srgb.encode(c)),
            };
            *pixel = [r, g, b, 255];
        }
    });
    true
}

/// One HDR display's frame, converted whole (macOS, where it may have to be scaled to the display first).
pub struct CorrectedOutput {
    /// Where the display is on the desktop.
    pub bounds: PixelRect,
    pub tone_mapped: RgbaImage,
}

/// `CopyOutputIntersection`: puts the part of `output` inside `capture` (the desktop rectangle `capture_rect` holds)
/// into it.
pub fn merge(capture: &mut RgbaImage, capture_rect: PixelRect, output: &CorrectedOutput) {
    let to = |v: i32, from: i32| v as i64 - from as i64;
    let (x, y) = (to(output.bounds.x, capture_rect.x), to(output.bounds.y, capture_rect.y));
    image::imageops::replace(capture, &output.tone_mapped, x, y);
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
    fn the_fast_srgb_encoder_gives_the_same_bytes() {
        let srgb = &*SRGB_ENCODER;
        let around_steps = srgb.from.iter().flat_map(|v| (-3i32..=3).map(|d| f32::from_bits(v.to_bits().saturating_add_signed(d))));
        let spread = (0..=1_000_000).map(|i| i as f32 / 1_000_000.0);
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0, -1.0, 1.0001, 4.0, f32::MIN_POSITIVE];
        for value in around_steps.chain(spread).chain(odd) {
            assert_eq!(srgb.encode(value), linear_to_srgb_byte(value), "{value}");
        }
    }

    #[test]
    fn sdr_colours_are_left_alone_and_bright_ones_compressed() {
        assert_eq!(tone_map_and_clip([0.2, 0.5, 1.0], 12.5), [0.2, 0.5, 1.0]);
        assert_eq!(tone_map_and_clip([-0.1, 0.5, 0.7], 12.5), [0.0, 0.5, 0.7]);
        let [r, g, b] = tone_map_and_clip([6.0, 6.0, 6.0], 12.5);
        assert!(r < 1.0 && r > TONE_MAP_KNEE && (r - g).abs() < 1e-6 && (g - b).abs() < 1e-6, "{r}");
        // A saturated bright red stays red and in range.
        let [r, g, b] = tone_map_and_clip([8.0, 0.5, 0.2], 12.5);
        assert!(r <= 1.0 + 1e-6 && r > g && g > b && b >= 0.0, "{r} {g} {b}");
        assert_eq!(tone_map_shoulder(0.5, 12.5), 0.5);
        assert!((tone_map_shoulder(12.5, 12.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rec2020_white_stays_white() {
        let [r, g, b] = rec2020_to_srgb([1.0, 1.0, 1.0]);
        assert!((r - 1.0).abs() < 1e-4 && (g - 1.0).abs() < 1e-4 && (b - 1.0).abs() < 1e-4);
    }

    /// Just above SDR white there is no step down (ShareX's curve goes from 255 to 241 there): a white that rounding
    /// left above 1.0 stays white, neighbouring brightnesses stay neighbours, and highlights still have detail.
    #[test]
    fn the_curve_starts_without_a_step_at_sdr_white() {
        for relative_peak in [1.25, 2.0, 5.0, 12.5] {
            let grey = |v: f32| linear_to_srgb_byte(tone_map_and_clip([v; 3], relative_peak)[0]);
            // Half of a 10-bit PQ step around SDR white is about 0.5 %, a half float's less than 0.1 %.
            for v in [1.0, 1.0005, 1.001, 1.005, 1.01] {
                assert_eq!(grey(v), 255, "{v} of {relative_peak}");
            }
            for (name, colour) in [("grey", [1.0, 1.0, 1.0]), ("yellow", [1.0, 0.8, 0.1]), ("blue", [0.05, 0.1, 1.0])] {
                let at = |step: i32| tone_map_and_clip(colour.map(|c| c * (0.9 + step as f32 * 0.001)), relative_peak).map(linear_to_srgb_byte);
                for step in 0..1000 {
                    let (a, b) = (at(step), at(step + 1));
                    assert!(a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 2), "{name}, step {step} of {relative_peak}: {a:?} {b:?}");
                }
            }
        }
        let grey = |v: f32| linear_to_srgb_byte(tone_map_and_clip([v; 3], 5.0)[0]);
        assert!((240..255).contains(&grey(1.25)) && grey(1.25) < grey(2.5), "{} {}", grey(1.25), grey(2.5));
    }

    /// Bright colours keep their colour (ShareX's curve makes red at twice SDR white 255, 142, 142), and the brighter of
    /// two highlights of one colour never comes out darker.
    #[test]
    fn bright_colours_do_not_turn_white() {
        let byte = |colour: [f32; 3], brightness: f32| tone_map_and_clip(colour.map(|c| c * brightness), 12.5).map(linear_to_srgb_byte);
        for brightness in [1.0, 1.1, 1.25, 1.5, 2.0, 5.0, 12.5] {
            for (channel, colour) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].into_iter().enumerate() {
                let mapped = byte(colour, brightness);
                assert!(mapped[channel] >= 254 && (0..3).all(|c| c == channel || mapped[c] == 0), "{colour:?} x {brightness}: {mapped:?}");
            }
            // Skin and a low sun: their weakest channel stays well below white.
            assert!(byte([1.0, 0.6, 0.42], brightness)[2] < 215 && byte([1.0, 0.72, 0.4], brightness)[2] < 215, "x {brightness}");
        }
        let luminance = |brightness: f32| {
            let [r, g, b] = tone_map_and_clip([1.0, 0.72, 0.4].map(|c| c * brightness), 12.5);
            r * 0.2126 + g * 0.7152 + b * 0.0722
        };
        assert!(luminance(6.0) > luminance(2.2) && luminance(2.2) > luminance(1.5));
    }

    /// An infinite channel is as bright as it gets, not black.
    #[test]
    fn infinite_highlights_are_not_black() {
        let byte = |rgb: [f32; 3]| tone_map_and_clip(rgb, 5.0).map(linear_to_srgb_byte);
        assert_eq!(byte([f32::INFINITY; 3]), [255; 3]);
        assert_eq!(byte([f32::INFINITY, 0.0, 0.0])[0], 255);
        assert_eq!(byte([f32::NAN, f32::NEG_INFINITY, 0.5])[..2], [0, 0]);
    }

    fn display(bounds: PixelRect, rotation: Rotation, sdr_white_scale: f32) -> HdrDisplay {
        HdrDisplay { bounds, rotation, sdr_white_scale, peak_nits: 1000.0 }
    }

    /// `correct` on a capture of exactly the display.
    fn corrected(frame: &HdrFrame, sdr_white_scale: f32, captured: [u8; 4]) -> RgbaImage {
        let bounds = PixelRect { x: 0, y: 0, width: frame.width, height: frame.height };
        let mut capture = RgbaImage::from_pixel(frame.width, frame.height, image::Rgba(captured));
        assert!(correct(&mut capture, (0, 0), frame, &display(bounds, Rotation::None, sdr_white_scale)));
        capture
    }

    #[test]
    fn frames_convert_with_the_white_level() {
        let data = scrgb_frame(&[[1.0, 1.0, 1.0], [2.5, 2.5, 2.5], [5.0, 0.0, 0.0]]);
        let frame = HdrFrame { data: &data, pitch: 24, width: 3, height: 1, format: HdrFormat::ScRgb16 };
        assert!(frame.is_complete());
        // At a 2.5 SDR white scale (200 nits) scRGB 2.5 is SDR white, and 1.0 is 0.4 of it.
        let image = corrected(&frame, 2.5, [0, 0, 0, 255]);
        let byte = linear_to_srgb_byte(0.4);
        assert_eq!(image.get_pixel(0, 0).0, [byte, byte, byte, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 255, 255, 255]);
        let [r, g, b, a] = image.get_pixel(2, 0).0;
        assert!(r > 200 && r > g && g == b && a == 255, "{r} {g} {b} {a}");
        let tone = convert_to_srgb(&frame, 1.0, 1000.0);
        assert_eq!(tone.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert!(tone.get_pixel(2, 0)[0] > 200 && tone.get_pixel(2, 0)[3] == 255);
        // HDR10: PQ 0.508 is about 100 nits, SDR white at 100 nits (scale 1.25).
        let p: u32 = 520 | (520 << 10) | (520 << 20);
        let data = p.to_le_bytes().to_vec();
        let frame = HdrFrame { data: &data, pitch: 4, width: 1, height: 1, format: HdrFormat::Hdr10 };
        let v = corrected(&frame, 1.25, [0, 0, 0, 255]).get_pixel(0, 0).0;
        assert!(v[0] >= 250 && v[0] == v[1] && v[1] == v[2], "{v:?}");
        let short = HdrFrame { data: &data[..3], pitch: 4, width: 1, height: 1, format: HdrFormat::Hdr10 };
        assert!(!short.is_complete());
    }

    /// SDR white is white at every level of Windows' SDR brightness slider (80 to 480 nits), rounded up or down to what
    /// each format can hold.
    #[test]
    fn sdr_white_is_white_at_every_brightness() {
        for step in 0..=100 {
            let scale = 1.0 + step as f32 * 0.05;
            let below = half(scale);
            for value in [below, below + 1] {
                let data: Vec<u8> = [value; 4].into_iter().flat_map(u16::to_le_bytes).collect();
                let frame = HdrFrame { data: &data, pitch: 8, width: 1, height: 1, format: HdrFormat::ScRgb16 };
                assert_eq!(corrected(&frame, scale, [255; 4]).into_raw(), [255; 4], "half {value:#x} at {scale}");
            }
            let code = (0..1024u32).min_by_key(|&c| ((pq_to_linear(c as f32 / 1023.0, scale) - 1.0).abs() * 1e6) as u32).unwrap();
            let data = (code | code << 10 | code << 20).to_le_bytes();
            let frame = HdrFrame { data: &data, pitch: 4, width: 1, height: 1, format: HdrFormat::Hdr10 };
            let image = corrected(&frame, scale, [255; 4]);
            assert_eq!(image.into_raw(), [255; 4], "PQ {code} at {scale}");
        }
    }

    /// The looked-up conversion gives the bytes of the plain formulas, for every channel value of both formats.
    #[test]
    fn frames_convert_as_the_formulas_do() {
        const SCALE: f32 = 2.5;
        let sdr = |c: f32| c.is_finite() && (0.0..=1.0).contains(&c);
        let check = |frame: HdrFrame, linear: &dyn Fn(usize, usize) -> [f32; 3]| {
            let own = [90, 120, 200];
            let merged = corrected(&frame, SCALE, [own[0], own[1], own[2], 255]);
            let tone = convert_to_srgb(&frame, SCALE, 1000.0);
            for (x, y, pixel) in tone.enumerate_pixels() {
                let c = linear(x as usize, y as usize);
                let [r, g, b] = tone_map_and_clip(c, 5.0).map(linear_to_srgb_byte);
                assert_eq!(pixel.0, [r, g, b, 255], "{x}, {y}");
                let keeps = c.iter().all(|&c| sdr(c)) && [r, g, b].iter().zip(own).all(|(&c, own)| c.abs_diff(own) <= 4);
                let [r, g, b] = if keeps { own } else { [r, g, b] };
                assert_eq!(merged.get_pixel(x, y).0, [r, g, b, 255], "{x}, {y}");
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
    fn a_capture_takes_the_pixels_it_should() {
        // The display is at 100..103: outside SDR, then SDR 50 and 70 as sRGB bytes.
        let linear = |byte: u8| (0..=u16::MAX).map(half_to_f32).find(|&v| v > 0.0 && linear_to_srgb_byte(v) == byte).unwrap();
        let (fifty, seventy) = (linear(50) * 1.001, linear(70) * 1.001);
        let data = scrgb_frame(&[[6.0; 3], [fifty; 3], [seventy; 3]]);
        let frame = HdrFrame { data: &data, pitch: 24, width: 3, height: 1, format: HdrFormat::ScRgb16 };
        let shown = display(PixelRect { x: 100, y: 0, width: 3, height: 1 }, Rotation::None, 1.0);
        // The capture covers x 99..103: one pixel left of the display, which stays as captured.
        let mut capture = RgbaImage::from_raw(4, 1, vec![1, 1, 1, 255, 0, 0, 0, 255, 52, 52, 52, 255, 200, 200, 200, 255]).unwrap();
        assert!(correct(&mut capture, (99, 0), &frame, &shown));
        assert_eq!(capture.get_pixel(0, 0).0, [1, 1, 1, 255]);
        let highlight = linear_to_srgb_byte(tone_map_and_clip([6.0; 3], 12.5)[0]);
        assert_eq!(capture.get_pixel(1, 0).0, [highlight, highlight, highlight, 255], "outside SDR: tone-mapped");
        assert_eq!(capture.get_pixel(2, 0).0, [52, 52, 52, 255], "within the tolerance: the capture's own");
        assert_eq!(capture.get_pixel(3, 0).0, [70, 70, 70, 255], "SDR the capture got wrong: the frame's");
        // A frame of another size than the display is not used, and a capture beside it is left alone.
        let wrong = display(PixelRect { x: 100, y: 0, width: 1, height: 3 }, Rotation::None, 1.0);
        let before = capture.clone();
        assert!(!correct(&mut capture, (99, 0), &frame, &wrong));
        assert!(correct(&mut capture, (500, 0), &frame, &shown));
        assert_eq!(capture, before);
    }

    /// A turned display's frame, corrected in place, is the frame turned as an image, for a capture of any part of it.
    #[test]
    fn turned_displays_are_corrected_the_right_way_round() {
        let pixels: Vec<[f32; 3]> = (0..15).map(|i| [i as f32 / 16.0, 1.0 - i as f32 / 16.0, 0.5 + i as f32 / 5.0]).collect();
        let data = scrgb_frame(&pixels);
        let frame = HdrFrame { data: &data, pitch: 40, width: 5, height: 3, format: HdrFormat::ScRgb16 };
        let upright = convert_to_srgb(&frame, 1.0, 1000.0);
        for (rotation, turned) in [
            (Rotation::None, upright.clone()),
            (Rotation::Rotate90, image::imageops::rotate90(&upright)),
            (Rotation::Rotate180, image::imageops::rotate180(&upright)),
            (Rotation::Rotate270, image::imageops::rotate270(&upright)),
        ] {
            let bounds = PixelRect { x: -10, y: 20, width: turned.width(), height: turned.height() };
            // Transparent black is no colour of the frame's, so every pixel is replaced.
            let mut whole = RgbaImage::new(bounds.width, bounds.height);
            assert!(correct(&mut whole, (bounds.x, bounds.y), &frame, &display(bounds, rotation, 1.0)));
            assert_eq!(whole, turned, "{rotation:?}");
            let mut part = RgbaImage::new(2, 2);
            assert!(correct(&mut part, (bounds.x + 1, bounds.y + 1), &frame, &display(bounds, rotation, 1.0)));
            assert_eq!(part, image::imageops::crop_imm(&turned, 1, 1, 2, 2).to_image(), "{rotation:?}");
        }
    }

    #[test]
    fn merge_puts_a_display_where_it_is() {
        let output = CorrectedOutput {
            bounds: PixelRect { x: 100, y: 0, width: 3, height: 1 },
            tone_mapped: RgbaImage::from_raw(3, 1, vec![10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255]).unwrap(),
        };
        let mut capture = RgbaImage::new(2, 1);
        merge(&mut capture, PixelRect { x: 101, y: 0, width: 2, height: 1 }, &output);
        assert_eq!(capture.into_raw(), vec![20, 20, 20, 255, 30, 30, 30, 255]);
        let mut capture = RgbaImage::new(2, 1);
        merge(&mut capture, PixelRect { x: 99, y: 0, width: 2, height: 1 }, &output);
        assert_eq!(capture.into_raw(), vec![0, 0, 0, 0, 10, 10, 10, 255]);
    }

    #[test]
    fn peaks_fall_back_to_a_thousand_nits() {
        assert_eq!(peak_nits(600.0), 600.0);
        assert_eq!(peak_nits(0.0), 1000.0);
        assert_eq!(peak_nits(f32::NAN), 1000.0);
    }
}
