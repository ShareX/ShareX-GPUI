//! Colour spaces and pixel packing (`Imaging/ColorMath.cs`). The packing helpers the core already needed live in
//! [`crate::color`] and are re-exported here, so callers find all of `ColorMath` in one place.
//!
//! Channels are `f32` in 0..1 and hue is in degrees, as in C#. The maths is written in the same order as the C#
//! code, in single precision, so results match it to the last bit wherever the platform's `powf` and `cbrt` do.

pub use crate::color::{distance, from_color, lerp_premul, luminance, pack, pack_unpremul, scale_pixel, unpack};

use crate::color::{Color, round_byte};

/// `ColorMath.Unpack3`: the straight colour of a premultiplied pixel, without alpha.
pub fn unpack3(p: u32) -> (f32, f32, f32) {
    let (r, g, b, _) = unpack(p);
    (r, g, b)
}

/// `ColorMath.ToColor`: a premultiplied pixel as a straight colour, each channel rounded.
pub fn to_color(p: u32) -> Color {
    let (r, g, b, a) = unpack(p);
    Color::rgba(round_byte(r * 255.0), round_byte(g * 255.0), round_byte(b * 255.0), round_byte(a * 255.0))
}

/// `ColorMath.Luminance(SKColor)`.
pub fn luminance_of(c: Color) -> f32 {
    luminance(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0)
}

/// `ColorMath.RgbToHsl`: hue in degrees, saturation and lightness in 0..1.
pub fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = max_nan(r, max_nan(g, b));
    let min = min_nan(r, min_nan(g, b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    (hue(r, g, b, max, d) * 60.0, s, l)
}

/// The hue sector of `RgbToHsl` and `RgbToHsv`, before it is scaled to degrees.
#[inline]
fn hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    }
}

/// `ColorMath.HslToRgb`.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s <= 0.0 {
        return (l, l, l);
    }
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    (hue_to_rgb(p, q, h + 1.0 / 3.0), hue_to_rgb(p, q, h), hue_to_rgb(p, q, h - 1.0 / 3.0))
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

/// `ColorMath.RgbToHsv`: hue in degrees, saturation and value in 0..1.
pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = max_nan(r, max_nan(g, b));
    let min = min_nan(r, min_nan(g, b));
    let v = max;
    let d = max - min;
    let s = if max <= 0.0 { 0.0 } else { d / max };
    if d < 1e-6 {
        return (0.0, s, v);
    }
    (hue(r, g, b, max, d) * 60.0, s, v)
}

/// `ColorMath.HsvToRgb`.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = ((h % 360.0) + 360.0) % 360.0 / 60.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

/// `ColorMath.FromHsv`.
pub fn from_hsv(h: f32, s: f32, v: f32, alpha: u8) -> Color {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    Color::rgba(round_byte(r * 255.0), round_byte(g * 255.0), round_byte(b * 255.0), alpha)
}

/// `ColorMath.RgbToLab`: sRGB in 0..1 to CIE Lab (D50), L in 0..100.
pub fn rgb_to_lab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (lr, lg, lb) = (to_linear(r), to_linear(g), to_linear(b));
    let fx = lab_forward((0.4360747 * lr + 0.3850649 * lg + 0.1430804 * lb) / 0.96422);
    let fy = lab_forward(0.2225045 * lr + 0.7168786 * lg + 0.0606169 * lb);
    let fz = lab_forward((0.0139322 * lr + 0.0971045 * lg + 0.7141733 * lb) / 0.82521);
    (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
}

/// `ColorMath.LabToRgb`: CIE Lab (D50) to sRGB in 0..1, clamping colours outside the gamut.
// The C# literals, which round to the same floats.
#[allow(clippy::excessive_precision)]
pub fn lab_to_rgb(lab_l: f32, lab_a: f32, lab_b: f32) -> (f32, f32, f32) {
    let fy = (lab_l + 16.0) / 116.0;
    let x = lab_inverse(fy + lab_a / 500.0) * 0.96422;
    let y = lab_inverse(fy);
    let z = lab_inverse(fy - lab_b / 200.0) * 0.82521;
    (
        from_linear(3.1338561 * x - 1.6168667 * y - 0.4906146 * z),
        from_linear(-0.9787684 * x + 1.9161415 * y + 0.0334540 * z),
        from_linear(0.0719453 * x - 0.2289914 * y + 1.4052427 * z),
    )
}

/// `ColorMath.ToLinear`: sRGB to linear light.
pub fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// `ColorMath.FromLinear`: linear light to sRGB, clamped to 0..1 first.
pub fn from_linear(c: f32) -> f32 {
    let c = clamp(c, 0.0, 1.0);
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn lab_forward(t: f32) -> f32 {
    if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 }
}

fn lab_inverse(t: f32) -> f32 {
    if t * t * t > 0.008856 { t * t * t } else { (t - 16.0 / 116.0) / 7.787 }
}

/// `Math.Clamp(value, min, max)` on floats: NaN passes through, as in .NET.
#[inline]
pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// `Math.Max` and `MathF.Max` on floats: NaN wins, as in .NET (Rust's `f32::max` ignores it).
#[inline]
pub(crate) fn max_nan(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() { f32::NAN } else { a.max(b) }
}

/// `Math.Min` and `MathF.Min` on floats: NaN wins, as in .NET.
#[inline]
pub(crate) fn min_nan(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() { f32::NAN } else { a.min(b) }
}

/// `ColorMath.ToHex`.
pub fn to_hex(c: Color, include_alpha: bool) -> String {
    c.to_hex(include_alpha)
}

/// `ColorMath.TryParseHex`.
pub fn try_parse_hex(text: &str) -> Option<Color> {
    Color::parse_hex(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_and_hsv_round_trip() {
        for &(r, g, b) in &[(1.0, 0.0, 0.0), (0.2, 0.4, 0.6), (0.9, 0.9, 0.1), (0.5, 0.5, 0.5)] {
            let (h, s, l) = rgb_to_hsl(r, g, b);
            let (r2, g2, b2) = hsl_to_rgb(h, s, l);
            assert!((r - r2).abs() < 1e-5 && (g - g2).abs() < 1e-5 && (b - b2).abs() < 1e-5, "hsl {r} {g} {b}");
            let (h, s, v) = rgb_to_hsv(r, g, b);
            let (r2, g2, b2) = hsv_to_rgb(h, s, v);
            assert!((r - r2).abs() < 1e-5 && (g - g2).abs() < 1e-5 && (b - b2).abs() < 1e-5, "hsv {r} {g} {b}");
        }
    }

    #[test]
    fn nan_spreads_through_hsl_and_hsv_as_in_dotnet() {
        let (h, s, l) = rgb_to_hsl(f32::NAN, 0.4, 0.4);
        assert!(h.is_nan() && s.is_nan() && l.is_nan());
        let (h, _, v) = rgb_to_hsv(0.4, f32::NAN, 0.4);
        assert!(h.is_nan() && v.is_nan());
    }

    #[test]
    fn to_color_of_transparent_is_zero() {
        assert_eq!(to_color(0), Color::rgba(0, 0, 0, 0));
        assert_eq!(to_color(0x80402010), Color::rgba(128, 64, 32, 128));
    }
}
