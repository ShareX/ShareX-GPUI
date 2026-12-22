//! The property values of image effects as ShareX saves them: the strings `System.Drawing`'s and HelpersLib's type
//! converters write (`"235, 235, 235"`, `"5, 5"`, `"0, 0, 0, 30"`, `"Arial, 11.25pt"`), and the gradient object.

use super::schema_types::EnumValue;
use serde_json::{Map, Value};
use sharex_annotate::Rgba8;

/// Reads a `System.Drawing.Color` (`ColorConverter`): `"R, G, B"`, `"A, R, G, B"`, a known or
/// system color name or `#RRGGBB`.
pub fn parse_color(text: &str) -> Option<Rgba8> {
    let t = text.trim();
    if t.contains(',') {
        let n: Vec<i64> = t.split(',').map(|p| p.trim().parse::<i64>()).collect::<Result<_, _>>().ok()?;
        let c = |v: i64| u8::try_from(v).ok();
        return match n.as_slice() {
            [r, g, b] => Some(Rgba8 { r: c(*r)?, g: c(*g)?, b: c(*b)?, a: 255 }),
            [a, r, g, b] => Some(Rgba8 { r: c(*r)?, g: c(*g)?, b: c(*b)?, a: c(*a)? }),
            _ => None,
        };
    }
    Rgba8::from_known_name(t).or_else(|| crate::drawing::system_color(t)).or_else(|| Rgba8::parse(t))
}

/// Writes a color picked in the editor as `ColorConverter` writes an unnamed color: `"R, G, B"` when opaque,
/// `"A, R, G, B"` otherwise.
pub fn format_color(c: Rgba8) -> String {
    if c.a == 255 {
        format!("{}, {}, {}", c.r, c.g, c.b)
    } else {
        format!("{}, {}, {}, {}", c.a, c.r, c.g, c.b)
    }
}

fn ints(text: &str) -> Option<Vec<i32>> {
    text.split(',').map(|p| p.trim().parse::<i32>().ok()).collect()
}

/// Reads a `System.Drawing.Point` or `Size` (`"x, y"`).
pub fn parse_pair(text: &str) -> Option<(i32, i32)> {
    match ints(text)?.as_slice() {
        [x, y] => Some((*x, *y)),
        _ => None,
    }
}

pub fn format_pair((x, y): (i32, i32)) -> String {
    format!("{x}, {y}")
}

/// `ImageMargins`: left, top, right and bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Margins {
    pub const fn all(v: i32) -> Self {
        Self { left: v, top: v, right: v, bottom: v }
    }

    /// `ImageMargins.All`: the value of every side when they are equal, else -1.
    pub fn uniform(&self) -> i32 {
        if self.left == self.top && self.top == self.right && self.right == self.bottom {
            self.left
        } else {
            -1
        }
    }

    pub fn has_negative(&self) -> bool {
        self.left < 0 || self.top < 0 || self.right < 0 || self.bottom < 0
    }

    /// `ImageMarginsConverter.ConvertFrom`: one value for every side, or four.
    pub fn parse(text: &str) -> Option<Self> {
        match ints(text)?.as_slice() {
            [v] => Some(Self::all(*v)),
            [l, t, r, b] => Some(Self { left: *l, top: *t, right: *r, bottom: *b }),
            _ => None,
        }
    }

    pub fn format(&self) -> String {
        format!("{}, {}, {}, {}", self.left, self.top, self.right, self.bottom)
    }
}

/// `ImageFontUnit`, in the enum's order, which is the order `ImageFontConverter` tries their suffixes in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontUnit {
    World,
    Display,
    Pixel,
    #[default]
    Point,
    Inch,
    Document,
    Millimeter,
}

impl FontUnit {
    const ALL: [FontUnit; 7] = [Self::World, Self::Display, Self::Pixel, Self::Point, Self::Inch, Self::Document, Self::Millimeter];

    /// `ImageFont.GetUnitSuffix`.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::World => "world",
            Self::Display => "display",
            Self::Pixel => "px",
            Self::Inch => "in",
            Self::Document => "doc",
            Self::Millimeter => "mm",
            Self::Point => "pt",
        }
    }
}

/// `ImageFontStyle` flags.
pub mod font_style {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKEOUT: u8 = 8;
    /// In the enum's order, for `Enum.ToString` of a combination.
    pub const NAMES: [(u8, &str); 4] = [(BOLD, "Bold"), (ITALIC, "Italic"), (UNDERLINE, "Underline"), (STRIKEOUT, "Strikeout")];
}

/// `ImageFont`: a family, a size in its unit and a style.
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub name: String,
    pub size: f32,
    pub unit: FontUnit,
    /// [`font_style`] flags.
    pub style: u8,
}

impl Font {
    /// The size in pixels at 96 DPI (`ImageFont.PixelSize`).
    pub fn pixel_size(&self) -> f32 {
        match self.unit {
            FontUnit::Point => self.size * 96.0 / 72.0,
            FontUnit::Inch => self.size * 96.0,
            FontUnit::Document => self.size * 96.0 / 300.0,
            FontUnit::Millimeter => self.size * 96.0 / 25.4,
            _ => self.size,
        }
    }

    /// `ImageFontConverter.ConvertFrom`: `"Arial, 11.25pt"`, with `, style=Bold, Italic` after it when not regular.
    pub fn parse(text: &str) -> Option<Self> {
        let pieces: Vec<&str> = text.split(',').collect();
        let mut size_text = pieces.get(1).map(|s| s.trim()).unwrap_or("8.25pt");
        let mut unit = FontUnit::Point;
        for candidate in FontUnit::ALL {
            let suffix = candidate.suffix();
            let at = size_text.len().wrapping_sub(suffix.len());
            if size_text.len() >= suffix.len() && size_text.is_char_boundary(at) && size_text[at..].eq_ignore_ascii_case(suffix) {
                unit = candidate;
                size_text = size_text[..at].trim_end();
                break;
            }
        }
        let size: f32 = size_text.parse().ok()?;
        let mut style = 0;
        if pieces.len() > 2 {
            // `Enum.TryParse` of the rest: every name must be known, or the style stays regular.
            let rest = pieces[2..].join(",").replace("style=", "");
            let parsed: Option<u8> = rest
                .split(',')
                .map(|n| {
                    let n = n.trim();
                    if n.eq_ignore_ascii_case("Regular") {
                        Some(0)
                    } else {
                        font_style::NAMES.iter().find(|(_, name)| name.eq_ignore_ascii_case(n)).map(|(v, _)| *v)
                    }
                })
                .try_fold(0u8, |acc, v| v.map(|v| acc | v));
            style = parsed.unwrap_or(0);
        }
        Some(Self { name: pieces[0].trim().to_string(), size, unit, style })
    }

    /// `ImageFont.ToString`.
    pub fn format(&self) -> String {
        let mut s = format!("{}, {}{}", self.name, self.size, self.unit.suffix());
        if self.style != 0 {
            let names: Vec<&str> = font_style::NAMES.iter().filter(|(v, _)| self.style & v != 0).map(|(_, n)| *n).collect();
            s.push_str(", style=");
            s.push_str(&names.join(", "));
        }
        s
    }
}

/// `ImageGradientMode` (`LinearGradientMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GradientMode {
    Horizontal,
    #[default]
    Vertical,
    ForwardDiagonal,
    BackwardDiagonal,
}

impl GradientMode {
    pub const ALL: [GradientMode; 4] = [Self::Horizontal, Self::Vertical, Self::ForwardDiagonal, Self::BackwardDiagonal];

    pub fn name(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
            Self::ForwardDiagonal => "ForwardDiagonal",
            Self::BackwardDiagonal => "BackwardDiagonal",
        }
    }

    fn from_json(v: &Value) -> Self {
        match v {
            Value::String(s) => Self::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(s)).unwrap_or_default(),
            Value::Number(n) => n.as_u64().and_then(|i| Self::ALL.get(i as usize).copied()).unwrap_or_default(),
            _ => Self::default(),
        }
    }
}

/// One stop of a gradient: a color at a location from 0 to 100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub color: Rgba8,
    pub location: f32,
}

/// `GradientInfo`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gradient {
    pub mode: GradientMode,
    pub stops: Vec<GradientStop>,
}

impl Gradient {
    pub fn from_json(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let mode = o.get("Type").map(GradientMode::from_json).unwrap_or_default();
        let stops = o
            .get("Colors")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        let color = s.get("Color").and_then(Value::as_str).and_then(parse_color).unwrap_or(Rgba8::BLACK);
                        // `GradientStop.Location` clamps to 0..100.
                        let location = (s.get("Location").and_then(Value::as_f64).unwrap_or(0.0) as f32).clamp(0.0, 100.0);
                        s.is_object().then_some(GradientStop { color, location })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self { mode, stops })
    }

    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("Type".into(), Value::String(self.mode.name().into()));
        let stops = self
            .stops
            .iter()
            .map(|s| {
                let mut m = Map::new();
                m.insert("Color".into(), Value::String(format_color(s.color)));
                m.insert("Location".into(), float_json(s.location));
                Value::Object(m)
            })
            .collect();
        o.insert("Colors".into(), Value::Array(stops));
        Value::Object(o)
    }

    /// `GradientInfo.Sort`: the stops by location, keeping the order of equal ones.
    pub fn sort(&mut self) {
        self.stops.sort_by(|a, b| a.location.total_cmp(&b.location));
    }
}

/// A float as Json.NET writes a `float`: its shortest form, always with a decimal point (`1.0`, `0.6`).
pub fn float_json(v: f32) -> Value {
    let shortest: f64 = format!("{v}").parse().unwrap_or(0.0);
    serde_json::Number::from_f64(shortest).map(Value::Number).unwrap_or(Value::from(0.0))
}

/// Reads an enum value saved as its name or its number; a flags enum as names joined with ", ".
pub fn parse_enum(v: &Value, values: &[EnumValue], flags: bool) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) if flags => s
            .split(',')
            .map(|n| values.iter().find(|e| e.name.eq_ignore_ascii_case(n.trim())).map(|e| e.value))
            .try_fold(0i64, |acc, v| v.map(|v| acc | v)),
        Value::String(s) => values.iter().find(|e| e.name.eq_ignore_ascii_case(s.trim())).map(|e| e.value),
        _ => None,
    }
}

/// Writes an enum value as `StringEnumConverter` does: its name, or for flags the names of its set bits in the
/// enum's order (the zero value's name when none is set).
pub fn format_enum(value: i64, values: &[EnumValue], flags: bool) -> Value {
    if let Some(e) = values.iter().find(|e| e.value == value) {
        return Value::String(e.name.into());
    }
    if flags {
        let names: Vec<&str> = values.iter().filter(|e| e.value != 0 && value & e.value == e.value).map(|e| e.name).collect();
        if !names.is_empty() {
            return Value::String(names.join(", "));
        }
    }
    Value::from(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_read_as_the_color_converter_reads_them() {
        assert_eq!(parse_color("235, 235, 235"), Some(Rgba8::rgb(0xEBEBEB)));
        assert_eq!(parse_color("125, 0, 0, 0"), Some(Rgba8 { r: 0, g: 0, b: 0, a: 125 }));
        assert_eq!(parse_color("LightGray"), Some(Rgba8::rgb(0xD3D3D3)));
        assert_eq!(parse_color("Transparent").map(|c| c.a), Some(0));
        assert_eq!(parse_color("Highlight"), crate::drawing::DColor::parse("Highlight").map(|c| c.0));
        assert!(parse_color("Highlight").is_some());
        assert_eq!(parse_color("300, 0, 0"), None);
        assert_eq!(format_color(Rgba8::rgb(0xEBEBEB)), "235, 235, 235");
        assert_eq!(format_color(Rgba8 { r: 0, g: 0, b: 0, a: 125 }), "125, 0, 0, 0");
    }

    #[test]
    fn margins_take_one_or_four_values() {
        assert_eq!(Margins::parse("0, 0, 0, 30"), Some(Margins { left: 0, top: 0, right: 0, bottom: 30 }));
        assert_eq!(Margins::parse("5"), Some(Margins::all(5)));
        assert_eq!(Margins::parse("1, 2"), None);
        assert_eq!(Margins::all(5).uniform(), 5);
        assert_eq!(Margins::parse("0, 0, 0, 30").unwrap().uniform(), -1);
        assert_eq!(Margins::parse("0, 0, 0, 30").unwrap().format(), "0, 0, 0, 30");
    }

    #[test]
    fn fonts_round_trip_with_unit_and_style() {
        let f = Font::parse("Arial, 11.25pt").unwrap();
        assert_eq!((f.name.as_str(), f.size, f.unit, f.style), ("Arial", 11.25, FontUnit::Point, 0));
        assert_eq!(f.format(), "Arial, 11.25pt");
        assert_eq!(f.pixel_size(), 15.0);
        let b = Font::parse("Segoe UI, 20px, style=Bold, Italic").unwrap();
        assert_eq!((b.unit, b.style), (FontUnit::Pixel, font_style::BOLD | font_style::ITALIC));
        assert_eq!(b.format(), "Segoe UI, 20px, style=Bold, Italic");
        // An unknown style name leaves it regular, as `Enum.TryParse` fails.
        assert_eq!(Font::parse("Arial, 9pt, style=Fancy").unwrap().style, 0);
        // No size: 8.25pt.
        assert_eq!(Font::parse("Arial").unwrap().size, 8.25);
        // Not a size, with a character the suffix check must not cut.
        assert_eq!(Font::parse("Arial, 1€"), None);
    }

    #[test]
    fn gradients_round_trip_in_the_saved_order() {
        let json: Value = serde_json::from_str(r#"{"Type":"Horizontal","Colors":[{"Color":"184, 11, 195","Location":0.0},{"Color":"98, 54, 255","Location":100.0}]}"#).unwrap();
        let g = Gradient::from_json(&json).unwrap();
        assert_eq!(g.mode, GradientMode::Horizontal);
        assert_eq!(g.stops[1], GradientStop { color: Rgba8::rgb(0x6236FF), location: 100.0 });
        assert_eq!(g.to_json(), json);
        let far: Value = serde_json::from_str(r#"{"Colors":[{"Color":"Red","Location":150.0}]}"#).unwrap();
        assert_eq!(Gradient::from_json(&far).unwrap().stops[0].location, 100.0);
    }

    #[test]
    fn floats_are_written_in_their_shortest_form() {
        assert_eq!(float_json(0.6).to_string(), "0.6");
        assert_eq!(float_json(1.0).to_string(), "1.0");
    }

    #[test]
    fn flags_read_and_write_as_names() {
        const SIDES: &[EnumValue] = &[
            EnumValue { name: "None", value: 0, label: "None" },
            EnumValue { name: "Top", value: 1, label: "Top" },
            EnumValue { name: "Bottom", value: 2, label: "Bottom" },
            EnumValue { name: "Left", value: 4, label: "Left" },
            EnumValue { name: "Right", value: 8, label: "Right" },
        ];
        assert_eq!(parse_enum(&Value::from("Top, Bottom, Left, Right"), SIDES, true), Some(15));
        assert_eq!(format_enum(15, SIDES, true), Value::from("Top, Bottom, Left, Right"));
        assert_eq!(format_enum(0, SIDES, true), Value::from("None"));
        assert_eq!(format_enum(5, SIDES, true), Value::from("Top, Left"));
        assert_eq!(parse_enum(&Value::from("Diagonal"), SIDES, true), None);
        assert_eq!(parse_enum(&Value::from(4), SIDES, false), Some(4));
    }
}
