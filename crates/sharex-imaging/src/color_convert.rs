//! Color conversions of the Color picker window (`ColorHelpers`, `HSB`, `CMYK`, `MyColor`): HSB, HSL and CMYK both ways,
//! hexadecimal and decimal in the three channel orders, text parsing and the standard palette. Colors are RGBA.

use crate::color::to_cmyk;

/// `ColorFormat`: the channel order of a hexadecimal or decimal color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorFormat {
    Rgb,
    Rgba,
    Argb,
}

/// `HSB`: hue, saturation and brightness, each 0..1 (the setters clamp), and the alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsb {
    pub hue: f64,
    pub saturation: f64,
    pub brightness: f64,
    pub alpha: u8,
}

impl Hsb {
    /// `new HSB(double, double, double, int)`.
    pub fn new(hue: f64, saturation: f64, brightness: f64, alpha: u8) -> Self {
        Self { hue: hue.clamp(0.0, 1.0), saturation: saturation.clamp(0.0, 1.0), brightness: brightness.clamp(0.0, 1.0), alpha }
    }

    /// `new HSB(int hue360, int saturation100, int brightness100, int alpha)`.
    pub fn from_degrees(hue360: i32, saturation100: i32, brightness100: i32, alpha: u8) -> Self {
        Self::new(f64::from(hue360) / 360.0, f64::from(saturation100) / 100.0, f64::from(brightness100) / 100.0, alpha)
    }

    pub fn hue360(&self) -> f64 {
        self.hue * 360.0
    }

    pub fn saturation100(&self) -> f64 {
        self.saturation * 100.0
    }

    pub fn brightness100(&self) -> f64 {
        self.brightness * 100.0
    }

    /// `ColorHelpers.ColorToHSB`.
    pub fn from_rgba(c: [u8; 4]) -> Self {
        let (r, g, b) = (i32::from(c[0]), i32::from(c[1]), i32::from(c[2]));
        let (mut max, mut min) = if r > g { (r, g) } else { (g, r) };
        if b > max {
            max = b;
        } else if b < min {
            min = b;
        }
        let diff = max - min;
        let brightness = f64::from(max) / 255.0;
        let saturation = if max == 0 { 0.0 } else { f64::from(diff) / f64::from(max) };
        let q = if diff == 0 { 0.0 } else { 60.0 / f64::from(diff) };
        let hue = if max == r {
            if g < b { (360.0 + q * f64::from(g - b)) / 360.0 } else { q * f64::from(g - b) / 360.0 }
        } else if max == g {
            (120.0 + q * f64::from(b - r)) / 360.0
        } else if max == b {
            (240.0 + q * f64::from(r - g)) / 360.0
        } else {
            0.0
        };
        Self::new(hue, saturation, brightness, c[3])
    }

    /// `ColorHelpers.HSBToColor`.
    pub fn to_rgba(&self) -> [u8; 4] {
        let (h, a) = (self.hue, self.alpha);
        let max = round(self.brightness * 255.0);
        let min = round((1.0 - self.saturation) * self.brightness * 255.0);
        let q = f64::from(max - min) / 255.0;
        let px = |r: i32, g: i32, b: i32| [byte(r), byte(g), byte(b), a];
        let rising = |start: f64| round((h - start) * q * 1530.0 + f64::from(min));
        let falling = |start: f64| round(-((h - start) * q) * 1530.0 + f64::from(max));
        if (0.0..=1.0 / 6.0).contains(&h) {
            px(max, rising(0.0), min)
        } else if h <= 1.0 / 3.0 {
            px(falling(1.0 / 6.0), max, min)
        } else if h <= 0.5 {
            px(min, max, rising(1.0 / 3.0))
        } else if h <= 2.0 / 3.0 {
            px(min, falling(0.5), max)
        } else if h <= 5.0 / 6.0 {
            px(rising(2.0 / 3.0), min, max)
        } else if h <= 1.0 {
            px(max, min, falling(5.0 / 6.0))
        } else {
            px(0, 0, 0)
        }
    }
}

/// Hue, saturation and lightness as in CSS, each 0..1, and the alpha. Only the Rust app has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsl {
    pub hue: f64,
    pub saturation: f64,
    pub lightness: f64,
    pub alpha: u8,
}

impl Hsl {
    pub fn from_degrees(hue360: i32, saturation100: i32, lightness100: i32, alpha: u8) -> Self {
        let share = |v: i32, whole: f64| (f64::from(v) / whole).clamp(0.0, 1.0);
        Self { hue: share(hue360, 360.0), saturation: share(saturation100, 100.0), lightness: share(lightness100, 100.0), alpha }
    }

    pub fn hue360(&self) -> f64 {
        self.hue * 360.0
    }

    pub fn saturation100(&self) -> f64 {
        self.saturation * 100.0
    }

    pub fn lightness100(&self) -> f64 {
        self.lightness * 100.0
    }

    /// The hue is the same as in HSB.
    pub fn from_rgba(c: [u8; 4]) -> Self {
        let hsb = Hsb::from_rgba(c);
        let lightness = hsb.brightness * (1.0 - hsb.saturation / 2.0);
        let room = lightness.min(1.0 - lightness);
        let saturation = if room <= 0.0 { 0.0 } else { ((hsb.brightness - lightness) / room).clamp(0.0, 1.0) };
        Self { hue: hsb.hue, saturation, lightness, alpha: c[3] }
    }

    pub fn to_rgba(&self) -> [u8; 4] {
        let brightness = self.lightness + self.saturation * self.lightness.min(1.0 - self.lightness);
        let saturation = if brightness <= 0.0 { 0.0 } else { 2.0 * (1.0 - self.lightness / brightness) };
        Hsb::new(self.hue, saturation, brightness, self.alpha).to_rgba()
    }
}

/// `CMYK`: cyan, magenta, yellow and key, each 0..1 (the setters clamp), and the alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cmyk {
    pub cyan: f64,
    pub magenta: f64,
    pub yellow: f64,
    pub key: f64,
    pub alpha: u8,
}

impl Cmyk {
    pub fn new(cyan: f64, magenta: f64, yellow: f64, key: f64, alpha: u8) -> Self {
        let v = |x: f64| x.clamp(0.0, 1.0);
        Self { cyan: v(cyan), magenta: v(magenta), yellow: v(yellow), key: v(key), alpha }
    }

    /// `new CMYK(int cyan100, int magenta100, int yellow100, int key100, int alpha)`.
    pub fn from_percent(c: i32, m: i32, y: i32, k: i32, alpha: u8) -> Self {
        let p = |x: i32| f64::from(x) / 100.0;
        Self::new(p(c), p(m), p(y), p(k), alpha)
    }

    /// `ColorHelpers.ColorToCMYK`.
    pub fn from_rgba(c: [u8; 4]) -> Self {
        let [cy, m, y, k] = to_cmyk([c[0], c[1], c[2]]);
        Self::new(cy, m, y, k, c[3])
    }

    /// `ColorHelpers.CMYKToColor`.
    pub fn to_rgba(&self) -> [u8; 4] {
        if self.cyan == 0.0 && self.magenta == 0.0 && self.yellow == 0.0 && self.key == 1.0 {
            return [0, 0, 0, self.alpha];
        }
        let ch = |x: f64| byte(round((1.0 - (x * (1.0 - self.key) + self.key)) * 255.0));
        [ch(self.cyan), ch(self.magenta), ch(self.yellow), self.alpha]
    }

    pub fn percent(&self) -> [f64; 4] {
        [self.cyan * 100.0, self.magenta * 100.0, self.yellow * 100.0, self.key * 100.0]
    }
}

/// .NET's `Math.Round` (to even), as `(int)Math.Round(...)` in the C# conversions.
fn round(v: f64) -> i32 {
    v.round_ties_even() as i32
}

/// `Color.FromArgb` takes 0..255; the conversions stay in range, this keeps a stray value from wrapping.
fn byte(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// `ColorHelpers.ColorToHex`: upper case, no `#`.
pub fn to_hex(c: [u8; 4], format: ColorFormat) -> String {
    let [r, g, b, a] = c;
    match format {
        ColorFormat::Rgb => format!("{r:02X}{g:02X}{b:02X}"),
        ColorFormat::Rgba => format!("{r:02X}{g:02X}{b:02X}{a:02X}"),
        ColorFormat::Argb => format!("{a:02X}{r:02X}{g:02X}{b:02X}"),
    }
}

/// `ColorHelpers.ColorToDecimal`: a C# `int`, so the four channel orders can be negative.
pub fn to_decimal(c: [u8; 4], format: ColorFormat) -> i32 {
    let [r, g, b, a] = c.map(u32::from);
    let v = match format {
        ColorFormat::Rgb => r << 16 | g << 8 | b,
        ColorFormat::Rgba => r << 24 | g << 16 | b << 8 | a,
        ColorFormat::Argb => a << 24 | r << 16 | g << 8 | b,
    };
    v as i32
}

/// `ColorHelpers.DecimalToColor` (RGB): opaque.
pub fn from_decimal(dec: i32) -> [u8; 4] {
    [(dec >> 16 & 0xFF) as u8, (dec >> 8 & 0xFF) as u8, (dec & 0xFF) as u8, 255]
}

/// `text` without its leading `#` or `0x`, when it has one.
fn without_hex_prefix(text: &str) -> &str {
    ["#", "0x", "0X"].iter().find_map(|p| text.strip_prefix(p)).unwrap_or(text)
}

/// `ColorHelpers.HexToColor`: an optional `#` or `0x`, then 6 digits for RGB or 8 for RGBA and ARGB. `None` for the
/// wrong length (`Color.Empty`) or a character that is not hexadecimal (where C# throws).
pub fn from_hex(text: &str, format: ColorFormat) -> Option<[u8; 4]> {
    let hex = without_hex_prefix(text);
    let len = if format == ColorFormat::Rgb { 6 } else { 8 };
    if hex.len() != len || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let part = |i: usize| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok();
    match format {
        ColorFormat::Rgb => Some([part(0)?, part(1)?, part(2)?, 255]),
        ColorFormat::Rgba => Some([part(0)?, part(1)?, part(2)?, part(3)?]),
        ColorFormat::Argb => Some([part(1)?, part(2)?, part(3)?, part(0)?]),
    }
}

/// `ColorHelpers.ParseColor`: `#RRGGBB`, `0xRRGGBB` or `RRGGBB`, or three 0..255 numbers split by spaces or commas,
/// optionally in `rgb(...)`; at most 20 characters after trimming. Opaque.
pub fn parse_color(text: &str) -> Option<[u8; 4]> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 20 {
        return None;
    }
    let hex = without_hex_prefix(text);
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return from_hex(hex, ColorFormat::Rgb);
    }
    // `^(?:rgb\()?(n)(?:\s|,)+(n)(?:\s|,)+(n)\)?$`, case sensitive, where n is 0..255 without a sign.
    let body = text.strip_prefix("rgb(").unwrap_or(text);
    let body = body.strip_suffix(')').unwrap_or(body);
    let parts: Vec<&str> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
    let separator = |c: char| c == ',' || c.is_whitespace();
    if parts.len() != 3 || body.starts_with(separator) || body.ends_with(separator) {
        return None;
    }
    let channel = |s: &str| -> Option<u8> {
        // `[1]?[0-9]?[0-9]|2[0-4][0-9]|25[0-5]`: one or two digits, or three starting with 1 or 2 up to 255, so
        // "07" is fine and "007" is not.
        let digits = !s.is_empty() && s.len() <= 3 && s.chars().all(|c| c.is_ascii_digit());
        let three_ok = s.len() < 3 || s.starts_with(['1', '2']);
        (digits && three_ok).then(|| s.parse::<u16>().ok()).flatten().filter(|v| *v <= 255).map(|v| v as u8)
    };
    Some([channel(parts[0])?, channel(parts[1])?, channel(parts[2])?, 255])
}

/// The Color picker's standard colors: two rows of 16, white, grey and the hues, with a dark shade of each under it. C#'s
/// (`ColorHelpers.StandardColors`) are the pure hues at full and half brightness.
pub const STANDARD_COLORS: [[u8; 3]; 32] = [
    [255, 255, 255], [156, 163, 175], [239, 68, 68], [249, 115, 22], [245, 158, 11], [250, 204, 21], [132, 204, 22], [34, 197, 94],
    [20, 184, 166], [6, 182, 212], [14, 165, 233], [59, 130, 246], [99, 102, 241], [139, 92, 246], [217, 70, 239], [236, 72, 153],
    [0, 0, 0], [75, 85, 99], [153, 27, 27], [154, 52, 18], [146, 64, 14], [133, 77, 14], [63, 98, 18], [22, 101, 52],
    [17, 94, 89], [21, 94, 117], [7, 89, 133], [30, 64, 175], [55, 48, 163], [91, 33, 182], [134, 25, 143], [157, 23, 77],
];

/// .NET's `{0:0.0}`: one decimal, rounded half away from zero.
pub fn one_decimal(v: f64) -> String {
    format!("{:.1}", crate::effects::round_half_up(v, 1))
}

/// `MyColor.ToString`: every form of the color, as Copy all details copies it (CRLF line ends, as in the C# source), with
/// HSL, which C# doesn't have.
pub fn all_details(c: [u8; 4]) -> String {
    let hsb = Hsb::from_rgba(c);
    let hsl = Hsl::from_rgba(c);
    let cmyk = Cmyk::from_rgba(c).percent();
    let d = one_decimal;
    format!(
        "RGBA (Red, Green, Blue, Alpha) = {}, {}, {}, {}\r\nHSB (Hue, Saturation, Brightness) = {}°, {}%, {}%\r\nHSL (Hue, Saturation, Lightness) = {}°, {}%, {}%\r\nCMYK (Cyan, Magenta, Yellow, Key) = {}%, {}%, {}%, {}%\r\nHex (RGB, RGBA, ARGB) = #{}, #{}, #{}\r\nDecimal (RGB, RGBA, ARGB) = {}, {}, {}",
        c[0], c[1], c[2], c[3],
        d(hsb.hue360()), d(hsb.saturation100()), d(hsb.brightness100()),
        d(hsl.hue360()), d(hsl.saturation100()), d(hsl.lightness100()),
        d(cmyk[0]), d(cmyk[1]), d(cmyk[2]), d(cmyk[3]),
        to_hex(c, ColorFormat::Rgb), to_hex(c, ColorFormat::Rgba), to_hex(c, ColorFormat::Argb),
        to_decimal(c, ColorFormat::Rgb), to_decimal(c, ColorFormat::Rgba), to_decimal(c, ColorFormat::Argb),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_is_as_in_css() {
        let percent = |c: [u8; 4]| {
            let hsl = Hsl::from_rgba(c);
            [hsl.hue360(), hsl.saturation100(), hsl.lightness100()].map(|v| v.round() as i32)
        };
        assert_eq!(percent([59, 130, 246, 255]), [217, 91, 60]);
        assert_eq!(percent([255, 0, 0, 255]), [0, 100, 50]);
        assert_eq!((percent([255; 4]), percent([0, 0, 0, 255]), percent([128, 128, 128, 255])), ([0, 0, 100], [0, 0, 0], [0, 0, 50]));
        assert_eq!(Hsl::from_degrees(120, 100, 25, 9).to_rgba(), [0, 128, 0, 9]);
        assert_eq!((Hsl::from_degrees(0, 50, 0, 255).to_rgba(), Hsl::from_degrees(0, 50, 100, 255).to_rgba()), ([0, 0, 0, 255], [255; 4]));
        for c in [[59, 130, 246, 200], [20, 43, 82, 255], [250, 204, 21, 255], [157, 23, 77, 0]] {
            let back = Hsl::from_rgba(c).to_rgba();
            assert!(c.iter().zip(back).all(|(a, b)| a.abs_diff(b) <= 1), "{c:?} {back:?}");
        }
    }

    #[test]
    fn a_half_rounds_up_however_it_is_in_binary() {
        // (160 - 142) / 160 is 11.25%, a little less in binary.
        assert!(all_details([160, 41, 142, 255]).contains("CMYK (Cyan, Magenta, Yellow, Key) = 0.0%, 74.4%, 11.3%, 37.3%"));
    }

    #[test]
    fn hsb_round_trips_through_the_csharp_conversions() {
        let red = Hsb::from_rgba([255, 0, 0, 255]);
        assert_eq!((red.hue, red.saturation, red.brightness), (0.0, 1.0, 1.0));
        let c = Hsb::from_rgba([18, 52, 86, 200]);
        assert!((c.hue360() - 210.0).abs() < 1e-9);
        assert_eq!(c.to_rgba(), [18, 52, 86, 200]);
        // Magenta-ish, where the red channel is max and green is below blue.
        let m = Hsb::from_rgba([200, 10, 100, 255]);
        assert_eq!(m.to_rgba(), [200, 10, 100, 255]);
        for rgb in [[0, 0, 0], [255, 255, 255], [12, 200, 7], [90, 90, 250], [250, 240, 3]] {
            let c = [rgb[0], rgb[1], rgb[2], 255];
            assert_eq!(Hsb::from_rgba(c).to_rgba(), c, "{rgb:?}");
        }
        // The int constructor clamps, as the Hue360 and Saturation100 setters do.
        assert_eq!(Hsb::from_degrees(400, 150, -5, 255), Hsb { hue: 1.0, saturation: 1.0, brightness: 0.0, alpha: 255 });
    }

    #[test]
    fn cmyk_converts_both_ways() {
        assert_eq!(Cmyk::from_percent(0, 0, 0, 100, 7).to_rgba(), [0, 0, 0, 7]);
        assert_eq!(Cmyk::from_percent(0, 100, 100, 0, 255).to_rgba(), [255, 0, 0, 255]);
        assert_eq!(Cmyk::from_rgba([18, 52, 86, 255]).to_rgba(), [18, 52, 86, 255]);
    }

    #[test]
    fn hex_and_decimal_follow_the_channel_order() {
        let c = [0x12, 0x34, 0x56, 0x78];
        assert_eq!(to_hex(c, ColorFormat::Rgb), "123456");
        assert_eq!(to_hex(c, ColorFormat::Rgba), "12345678");
        assert_eq!(to_hex(c, ColorFormat::Argb), "78123456");
        assert_eq!(to_decimal(c, ColorFormat::Rgb), 0x123456);
        assert_eq!(to_decimal([255, 0, 0, 255], ColorFormat::Rgba), -16776961);
        assert_eq!(from_decimal(0x123456), [0x12, 0x34, 0x56, 255]);
        assert_eq!(from_hex("#123456", ColorFormat::Rgb), Some([0x12, 0x34, 0x56, 255]));
        assert_eq!(from_hex("0x12345678", ColorFormat::Rgba), Some(c));
        assert_eq!(from_hex("12345", ColorFormat::Rgb), None);
        assert_eq!(from_hex("12345G", ColorFormat::Rgb), None);
        assert_eq!(from_hex("+1+2+3", ColorFormat::Rgb), None);
    }

    #[test]
    fn text_is_parsed_as_parse_color_does() {
        assert_eq!(parse_color(" #ff8000 "), Some([255, 128, 0, 255]));
        assert_eq!(parse_color("0xFF8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_color("ff8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_color("255, 128, 0"), Some([255, 128, 0, 255]));
        assert_eq!(parse_color("rgb(1 2 3)"), Some([1, 2, 3, 255]));
        assert_eq!(parse_color("256, 0, 0"), None);
        assert_eq!(parse_color("1, 2"), None);
        assert_eq!(parse_color("RGB(1, 2, 3)"), None);
        assert_eq!(parse_color("not a color"), None);
        assert_eq!(parse_color("#ff80"), None);
        // Three digits start with 1 or 2, as the C# pattern has them; no leading tab.
        assert_eq!(parse_color("07 0 99"), Some([7, 0, 99, 255]));
        assert_eq!(parse_color("000 000 000"), None);
        assert_eq!(parse_color("rgb(007,0,0)"), None);
        assert_eq!(parse_color("rgb(	1,2,3)"), None);
    }

    #[test]
    fn all_details_matches_my_color_to_string() {
        assert_eq!(
            all_details([255, 128, 0, 255]),
            "RGBA (Red, Green, Blue, Alpha) = 255, 128, 0, 255\r\nHSB (Hue, Saturation, Brightness) = 30.1°, 100.0%, 100.0%\r\nHSL (Hue, Saturation, Lightness) = 30.1°, 100.0%, 50.0%\r\nCMYK (Cyan, Magenta, Yellow, Key) = 0.0%, 49.8%, 100.0%, 0.0%\r\nHex (RGB, RGBA, ARGB) = #FF8000, #FF8000FF, #FFFF8000\r\nDecimal (RGB, RGBA, ARGB) = 16744448, -8388353, -32768"
        );
    }
}
