//! Which macOS displays get HDR screenshot colour correction, and the tone map of a local-display
//! frame (`HDRScreenshotColorCorrection`, #1795).
//!
//! ScreenCaptureKit's local-display HDR screenshot is 16-bit half-float RGBA (`RGhA`,
//! `kCVPixelFormatType_64RGBAHalf`): 1.0 is SDR white and brighter values are the display's
//! extended range, in the colour space the image names ([`half_format`]). ShareX has no system tone mapper on macOS, so the frame goes through
//! [`crate::hdr::convert_to_srgb`] and every pixel of that display is replaced, as on Windows
//! when WIC is absent. The ScreenCaptureKit calls are in `hdr_capture.rs` (macOS only). This
//! file is decisions on plain bytes, tested without a display.

use crate::PixelRect;
use crate::hdr::{self, CorrectedOutput, HdrFormat, HdrFrame};
use image::RgbaImage;

/// `kCGBitmapFloatComponents`.
const FLOAT_COMPONENTS: u32 = 1 << 8;
/// `kCGBitmapByteOrderInfoMask`.
const BYTE_ORDER_MASK: u32 = 0x7000;
/// `kCGImageByteOrder16Little`.
const BYTE_ORDER_16_LITTLE: u32 = 1 << 12;
/// `kCGImageByteOrder32Little`.
const BYTE_ORDER_32_LITTLE: u32 = 2 << 12;
/// `kCGImageByteOrder16Big`.
const BYTE_ORDER_16_BIG: u32 = 3 << 12;
/// `kCGImageByteOrder32Big`.
const BYTE_ORDER_32_BIG: u32 = 4 << 12;

/// Headroom from `NSScreen`, as a multiple of SDR white. 1.0 is an SDR display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdrHeadroom {
    /// `maximumPotentialExtendedDynamicRangeColorComponentValue`.
    pub potential: f32,
    /// `maximumExtendedDynamicRangeColorComponentValue`, the headroom available right now.
    pub current: f32,
}

/// One display in capture pixels, with the headroom `NSScreen` reported for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayCandidate {
    /// Its `CGDirectDisplayID`.
    pub id: u32,
    pub bounds: PixelRect,
    pub headroom: EdrHeadroom,
}

/// A display can be colour-corrected when its panel can show more than SDR.
pub fn is_edr_display(headroom: EdrHeadroom) -> bool {
    headroom.potential.is_finite() && headroom.potential > 1.0
}

/// Local-display HDR is already relative to SDR white, so ShareX's scale is 1.
const LOCAL_SDR_WHITE_SCALE: f32 = 1.0;

/// Peak nits for ShareX's curve. Headroom is a multiple of the 80-nit SDR white the curve uses.
/// The current headroom wins when the panel is limiting brightness; otherwise the potential.
pub fn peak_nits_from_headroom(headroom: EdrHeadroom) -> f32 {
    let head = if headroom.current.is_finite() && headroom.current > 1.0 {
        headroom.current
    } else if headroom.potential.is_finite() && headroom.potential > 1.0 {
        headroom.potential
    } else {
        return hdr::DEFAULT_HDR_PEAK_NITS;
    };
    hdr::peak_nits(head * 80.0)
}

/// Whether a `CGImage` with this depth and `CGBitmapInfo` is little-endian RGBA half (`RGhA`).
/// Big-endian and integer formats are rejected so a half is not read out of a 16-bit integer.
pub fn is_rgba_half(bits_per_component: usize, bits_per_pixel: usize, bitmap_info: u32) -> bool {
    if bits_per_component != 16 || bits_per_pixel != 64 {
        return false;
    }
    let order = bitmap_info & BYTE_ORDER_MASK;
    if order == BYTE_ORDER_16_BIG || order == BYTE_ORDER_32_BIG {
        return false;
    }
    let float = bitmap_info & FLOAT_COMPONENTS != 0;
    let little = order == 0 || order == BYTE_ORDER_16_LITTLE || order == BYTE_ORDER_32_LITTLE;
    float && little
}

/// How to read half floats in the colour space called `name` (`CGColorSpaceCopyName`); as linear sRGB when it has no
/// name. `None` for the curves of HDR video (PQ and HLG), which the half floats of a screenshot don't have.
pub fn half_format(name: Option<&str>) -> Option<HdrFormat> {
    let Some(name) = name else { return Some(HdrFormat::ScRgb16) };
    if ["PQ", "HLG", "2100"].iter().any(|curve| name.contains(curve)) {
        return None;
    }
    let display_p3 = name.contains("DisplayP3");
    let encoded = !name.contains("Linear") && (display_p3 || name.contains("SRGB"));
    Some(if encoded || display_p3 { HdrFormat::Extended16 { encoded, display_p3 } } else { HdrFormat::ScRgb16 })
}

/// The EDR displays `capture` actually crosses, in the order given.
pub fn displays_to_correct(
    capture: PixelRect,
    displays: &[DisplayCandidate],
) -> Vec<&DisplayCandidate> {
    displays
        .iter()
        .filter(|display| {
            is_edr_display(display.headroom) && capture.intersect(&display.bounds).is_some()
        })
        .collect()
}

/// Tone-maps one local-display RGBA-half frame. `None` when the buffer is not a complete frame.
pub fn tone_map_rgba_half(
    data: &[u8],
    width: u32,
    height: u32,
    bytes_per_row: usize,
    format: HdrFormat,
    headroom: EdrHeadroom,
) -> Option<RgbaImage> {
    let frame = HdrFrame {
        data,
        pitch: bytes_per_row,
        width,
        height,
        format,
    };
    if !frame.is_complete() {
        return None;
    }
    Some(hdr::convert_to_srgb(
        &frame,
        LOCAL_SDR_WHITE_SCALE,
        peak_nits_from_headroom(headroom),
    ))
}

/// The tone-mapped frame placed on `bounds` (capture pixels). A frame at another size is scaled
/// the same way a monitor capture is (`Triangle`), so mixed-scale desktops still line up.
pub fn corrected_output(tone_mapped: RgbaImage, bounds: PixelRect) -> Option<CorrectedOutput> {
    if bounds.width == 0
        || bounds.height == 0
        || tone_mapped.width() == 0
        || tone_mapped.height() == 0
    {
        return None;
    }
    let tone_mapped = if tone_mapped.dimensions() == (bounds.width, bounds.height) {
        tone_mapped
    } else {
        image::imageops::resize(
            &tone_mapped,
            bounds.width,
            bounds.height,
            image::imageops::FilterType::Triangle,
        )
    };
    // No system tone mapper, so no SDR reference: the whole display takes the tone-mapped colour.
    Some(CorrectedOutput {
        bounds,
        tone_mapped,
        reference: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdr::{self, linear_to_srgb_byte};

    fn half(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
        let frac = ((bits >> 13) & 0x3FF) as u16;
        if v == 0.0 {
            sign
        } else {
            sign | ((exp as u16) << 10) | frac
        }
    }

    fn pixel(rgb: [f32; 3]) -> Vec<u8> {
        [half(rgb[0]), half(rgb[1]), half(rgb[2]), half(1.0)]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn head(potential: f32, current: f32) -> EdrHeadroom {
        EdrHeadroom { potential, current }
    }

    #[test]
    fn only_a_panel_above_sdr_is_corrected() {
        assert!(!is_edr_display(head(1.0, 1.0)));
        assert!(!is_edr_display(head(0.5, 0.5)));
        assert!(!is_edr_display(head(f32::NAN, 4.0)));
        assert!(is_edr_display(head(4.0, 1.0)));
        assert!(is_edr_display(head(16.0, 2.0)));
    }

    #[test]
    fn peak_follows_the_headroom_above_sdr_white() {
        assert_eq!(peak_nits_from_headroom(head(16.0, 4.0)), 320.0);
        assert_eq!(peak_nits_from_headroom(head(2.0, 1.0)), 160.0);
        assert_eq!(
            peak_nits_from_headroom(head(1.0, 1.0)),
            hdr::DEFAULT_HDR_PEAK_NITS
        );
        assert_eq!(peak_nits_from_headroom(head(4.0, f32::NAN)), 320.0);
    }

    #[test]
    fn rgba_half_rejects_integer_and_big_endian() {
        let float_little = FLOAT_COMPONENTS | BYTE_ORDER_16_LITTLE;
        assert!(is_rgba_half(16, 64, float_little));
        assert!(is_rgba_half(16, 64, FLOAT_COMPONENTS));
        assert!(!is_rgba_half(16, 64, FLOAT_COMPONENTS | BYTE_ORDER_16_BIG));
        assert!(!is_rgba_half(16, 64, FLOAT_COMPONENTS | BYTE_ORDER_32_BIG));
        assert!(!is_rgba_half(16, 64, BYTE_ORDER_16_LITTLE));
        assert!(!is_rgba_half(8, 32, float_little));
        assert!(!is_rgba_half(16, 48, float_little));
    }

    #[test]
    fn sdr_and_missed_displays_are_left_out() {
        let edr = DisplayCandidate {
            id: 1,
            bounds: PixelRect {
                x: 0,
                y: 0,
                width: 100,
                height: 50,
            },
            headroom: head(4.0, 2.0),
        };
        let sdr = DisplayCandidate {
            id: 2,
            bounds: PixelRect {
                x: 100,
                y: 0,
                width: 80,
                height: 50,
            },
            headroom: head(1.0, 1.0),
        };
        let other = DisplayCandidate {
            id: 3,
            bounds: PixelRect {
                x: 500,
                y: 500,
                width: 10,
                height: 10,
            },
            headroom: head(8.0, 8.0),
        };
        let capture = PixelRect {
            x: 90,
            y: 0,
            width: 20,
            height: 10,
        };
        let displays = [edr, sdr, other];
        let got = displays_to_correct(capture, &displays);
        assert_eq!(got, vec![&displays[0]]);
        let none = [edr];
        assert!(
            displays_to_correct(
                PixelRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 10
                },
                &none
            )
            .is_empty()
        );
    }

    #[test]
    fn sdr_white_is_unchanged_and_a_highlight_is_brought_down() {
        let white = tone_map_rgba_half(&pixel([1.0, 1.0, 1.0]), 1, 1, 8, HdrFormat::ScRgb16, head(16.0, 16.0)).unwrap();
        assert_eq!(white.get_pixel(0, 0).0, [255, 255, 255, 255]);
        let gray = tone_map_rgba_half(&pixel([0.5, 0.5, 0.5]), 1, 1, 8, HdrFormat::ScRgb16, head(16.0, 16.0)).unwrap();
        let byte = linear_to_srgb_byte(0.5);
        assert_eq!(gray.get_pixel(0, 0).0, [byte, byte, byte, 255]);
        // 1.5 is above SDR but far below a 16x panel, so the shoulder leaves it short of white.
        let hot = tone_map_rgba_half(&pixel([1.5, 1.5, 1.5]), 1, 1, 8, HdrFormat::ScRgb16, head(16.0, 16.0)).unwrap();
        let r = hot.get_pixel(0, 0)[0];
        assert!(r < 255 && r > byte, "{r}");
        assert!(
            tone_map_rgba_half(&pixel([1.0, 1.0, 1.0])[..4], 1, 1, 8, HdrFormat::ScRgb16, head(4.0, 4.0)).is_none()
        );
    }

    #[test]
    fn the_colour_space_of_the_image_is_read() {
        let format = |encoded, display_p3| Some(HdrFormat::Extended16 { encoded, display_p3 });
        assert_eq!(half_format(None), Some(HdrFormat::ScRgb16));
        assert_eq!(half_format(Some("kCGColorSpaceExtendedLinearSRGB")), Some(HdrFormat::ScRgb16));
        assert_eq!(half_format(Some("kCGColorSpaceExtendedSRGB")), format(true, false));
        assert_eq!(half_format(Some("kCGColorSpaceExtendedDisplayP3")), format(true, true));
        assert_eq!(half_format(Some("kCGColorSpaceExtendedLinearDisplayP3")), format(false, true));
        assert_eq!(half_format(Some("kCGColorSpaceDisplayP3_PQ")), None);
        assert_eq!(half_format(Some("kCGColorSpaceITUR_2100_HLG")), None);

        // Half grey with the sRGB curve on it stays the same byte, and white stays white in every space.
        let read = |rgb, name| {
            let format = half_format(Some(name)).unwrap();
            tone_map_rgba_half(&pixel(rgb), 1, 1, 8, format, head(4.0, 4.0)).unwrap().get_pixel(0, 0).0
        };
        for name in ["kCGColorSpaceExtendedSRGB", "kCGColorSpaceExtendedDisplayP3"] {
            assert_eq!(read([0.5; 3], name), [128, 128, 128, 255], "{name}");
        }
        for name in ["kCGColorSpaceExtendedLinearSRGB", "kCGColorSpaceExtendedLinearDisplayP3", "kCGColorSpaceExtendedDisplayP3"] {
            let white = read([1.0; 3], name);
            assert!(white.iter().all(|&c| c >= 254), "{name}: {white:?}");
        }
        // sRGB's red is a paler red in Display P3.
        let red = read([0.9175, 0.2003, 0.1386], "kCGColorSpaceExtendedDisplayP3");
        assert!(red[0] >= 253 && red[1] <= 4 && red[2] <= 4, "{red:?}");
    }

    #[test]
    fn the_tone_mapped_frame_replaces_the_display_and_scales_to_its_bounds() {
        let tone = tone_map_rgba_half(&pixel([1.0, 0.0, 0.0]), 1, 1, 8, HdrFormat::ScRgb16, head(4.0, 4.0)).unwrap();
        let bounds = PixelRect {
            x: 10,
            y: 20,
            width: 2,
            height: 2,
        };
        let output = corrected_output(tone, bounds).unwrap();
        assert_eq!(output.bounds, bounds);
        assert!(output.reference.is_none());
        assert_eq!(output.tone_mapped.dimensions(), (2, 2));
        let mut capture = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]));
        let capture_rect = PixelRect {
            x: 8,
            y: 18,
            width: 4,
            height: 4,
        };
        hdr::merge(&mut capture, capture_rect, &output);
        assert_eq!(capture.get_pixel(2, 2).0, [255, 0, 0, 255]);
        assert_eq!(capture.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert!(
            corrected_output(
                RgbaImage::new(1, 1),
                PixelRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 1
                }
            )
            .is_none()
        );
    }
}
