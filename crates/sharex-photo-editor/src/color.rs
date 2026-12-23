//! Colors and pixel packing (`SKColor` and the parts of `Imaging/ColorMath.cs` the core uses).
//!
//! Pixels the C# core works on are premultiplied and packed as `0xAARRGGBB` (`uint`). Surfaces here store
//! premultiplied RGBA bytes (tiny-skia's layout), and [`load`] and [`store`] convert between the two, so the pixel
//! maths is ported on the same packed values.

/// A straight-alpha color (`SKColor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// `SKColors.Transparent`, which is transparent white: it matters where colors are interpolated unpremultiplied.
    pub const TRANSPARENT: Color = Color::rgba(255, 255, 255, 0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// The channels in 0..1: red, green, blue and alpha.
    pub(crate) fn to_f32(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a].map(|c| c as f32 / 255.0)
    }

    /// The premultiplied pixel Skia's `Erase` and `Clear` write for this color: each channel rounded to nearest.
    pub fn premultiplied(self) -> u32 {
        let a = self.a as u32;
        let p = |c: u8| (c as u32 * a + 127) / 255;
        (a << 24) | (p(self.r) << 16) | (p(self.g) << 8) | p(self.b)
    }

    /// `ColorMath.ToHex`: `RRGGBB`, or `RRGGBBAA` with alpha.
    pub fn to_hex(self, include_alpha: bool) -> String {
        if include_alpha {
            format!("{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        } else {
            format!("{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        }
    }

    /// `ColorMath.TryParseHex`: `#RGB`, `#RRGGBB` or `#RRGGBBAA`, with or without the `#`.
    pub fn parse_hex(text: &str) -> Option<Color> {
        let hex = text.trim().trim_start_matches('#');
        let hex: String = if hex.chars().count() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_string() };
        let len = hex.chars().count();
        if len != 6 && len != 8 {
            return None;
        }
        // `NumberStyles.HexNumber` allows white space around the digits (left after the `#` is stripped).
        let digits = hex.trim_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c));
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        Some(if len == 6 {
            Color::rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
        } else {
            Color::rgba((value >> 24) as u8, (value >> 16) as u8, (value >> 8) as u8, value as u8)
        })
    }

    /// `ColorMath.Lerp` on straight colors, each channel rounded half to even.
    pub fn lerp(a: Color, b: Color, t: f32) -> Color {
        let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round_ties_even() as u8;
        Color::rgba(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), ch(a.a, b.a))
    }
}

/// Reads a premultiplied RGBA pixel as `0xAARRGGBB`.
#[inline]
pub fn load(px: &[u8]) -> u32 {
    ((px[3] as u32) << 24) | ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32
}

/// Writes a `0xAARRGGBB` pixel as premultiplied RGBA.
#[inline]
pub fn store(px: &mut [u8], p: u32) {
    px[0] = (p >> 16) as u8;
    px[1] = (p >> 8) as u8;
    px[2] = p as u8;
    px[3] = (p >> 24) as u8;
}

/// `ColorMath.Unpack`: straight 0..1 channels from a premultiplied pixel.
#[inline]
pub fn unpack(p: u32) -> (f32, f32, f32, f32) {
    let a = (p >> 24) as f32 / 255.0;
    if a <= 0.0 {
        return (0.0, 0.0, 0.0, a);
    }
    let r = (((p >> 16) & 0xFF) as f32 / 255.0 / a).min(1.0);
    let g = (((p >> 8) & 0xFF) as f32 / 255.0 / a).min(1.0);
    let b = ((p & 0xFF) as f32 / 255.0 / a).min(1.0);
    (r, g, b, a)
}

/// `BlendModes.Pack`: premultiplied 0..1 channels to a pixel, rounded and clamped to the alpha.
#[inline]
pub fn pack(pr: f32, pg: f32, pb: f32, a: f32) -> u32 {
    let a8 = ((a * 255.0 + 0.5) as i32).clamp(0, 255);
    let r = ((pr * 255.0 + 0.5) as i32).clamp(0, a8);
    let g = ((pg * 255.0 + 0.5) as i32).clamp(0, a8);
    let b = ((pb * 255.0 + 0.5) as i32).clamp(0, a8);
    ((a8 as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// `ColorMath.PackUnpremul`.
#[inline]
pub fn pack_unpremul(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    pack(r.clamp(0.0, 1.0) * a, g.clamp(0.0, 1.0) * a, b.clamp(0.0, 1.0) * a, a)
}

/// `ColorMath.FromColor`.
pub fn from_color(c: Color) -> u32 {
    let [r, g, b, a] = c.to_f32();
    pack_unpremul(r, g, b, a)
}

/// `ColorMath.LerpPremul`: integer interpolation between premultiplied pixels.
#[inline]
pub fn lerp_premul(a: u32, b: u32, t: f32) -> u32 {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let it = (t * 256.0) as i32 as u32;
    let ia = 256 - it;
    let ch = |s: u32| ((((a >> s) & 0xFF) * ia + ((b >> s) & 0xFF) * it) >> 8) & 0xFF;
    (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// `ImageOps.ScalePixel`: every channel times `coverage / 255`, rounded.
#[inline]
pub fn scale_pixel(p: u32, coverage: i32) -> u32 {
    if coverage >= 255 {
        return p;
    }
    // C# does this in `long`, so a negative coverage wraps instead of failing.
    let c = coverage as i64;
    let ch = |s: u32| ((((p >> s) & 0xFF) as i64 * c + 127) / 255) as u32;
    (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// `ColorMath.Distance`: the largest channel difference.
pub fn distance(a: u32, b: u32) -> i32 {
    [24, 16, 8, 0].iter().map(|&s| (((a >> s) & 0xFF) as i32 - ((b >> s) & 0xFF) as i32).abs()).max().unwrap_or(0)
}

/// `ColorMath.Luminance` (Rec. 601).
pub fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

/// `(byte)Math.Round(x)`: a value in 0..255 rounded half to even, as C# rounds a paint alpha.
pub(crate) fn round_byte(x: f32) -> u8 {
    (x as f64).round_ties_even() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_matches_skia_erase() {
        // Checked against SKBitmap.Erase in SkiaSharp 3.119.4.
        assert_eq!(Color::rgba(10, 200, 30, 128).premultiplied(), 0x8005640F);
        assert_eq!(Color::rgba(255, 255, 255, 1).premultiplied(), 0x01010101);
        assert_eq!(Color::rgba(77, 133, 201, 77).premultiplied(), 0x4D17283D);
        assert_eq!(Color::rgba(250, 10, 100, 254).premultiplied(), 0xFEF90A64);
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(Color::parse_hex("#FFD740FF"), Some(Color::rgb(0xFF, 0xD7, 0x40)));
        assert_eq!(Color::parse_hex("abc"), Some(Color::rgb(0xAA, 0xBB, 0xCC)));
        assert_eq!(Color::parse_hex("#12345"), None);
        assert_eq!(Color::parse_hex("# FFFFF"), Some(Color::rgb(0x0F, 0xFF, 0xFF)));
        assert_eq!(Color::parse_hex("#      "), None);
        assert_eq!(Color::rgba(1, 2, 3, 4).to_hex(true), "01020304");
    }
}
