//! The Image Editor's effects as smart filters (`SmartFilterFactory`'s library recipes: `LibraryFunc`,
//! `CreateLibrary`, `Restore`, `EncodeValue`, `DecodeValue`). The effects themselves are
//! `sharex_imaging::effects`, the port of `ShareX.ImageEditor/Core/ImageEffects`; this maps the C# effect types and
//! the values a recipe stores onto it.
//!
//! A recipe names its effect by the C# type's full name and stores each parameter's value as text: `d:` a double,
//! `m:` a decimal, `b:` a bool, `s:` a string, `c:` a colour (`AARRGGBB`), `i:` an int, `f:` a float, `e:` an enum
//! (`Type|Member`), `n:` none. A parameter takes a stored value only of the type its C# class reads (a slider a
//! double, a number box a decimal, double or int, and so on) and its default otherwise.

use image::RgbaImage;
use tiny_skia::Pixmap;

use sharex_imaging::effects;
use sharex_tools::metadata::dotnet_double;
/// The effects' schema and values, for a parameter dialog.
pub use sharex_imaging::effects::{EffectCategory, EffectDefinition, Param, ParamKind, Value, Values};

use crate::imaging::library_types::TYPES;
use crate::kinds::{SmartFilter, SmartFilterRecipe};

/// A C# effect type (`ImageEffectBase` subclass).
#[derive(Debug)]
pub struct LibraryType {
    /// `Type.FullName`, which a recipe's `Id` holds.
    pub full_name: &'static str,
    /// `Type.Name`, which a smart filter's key starts with.
    pub name: &'static str,
    /// `ImageEffectBase.Id`, the effect in `sharex_imaging::effects`.
    pub id: &'static str,
    /// The choice parameters' enum types, by parameter key.
    pub enums: &'static [LibraryEnum],
    /// The sliders declared with `EffectParameters.IntSlider`, which round their value half to even
    /// (`(int)Math.Round(value)`).
    pub int_sliders: &'static [&'static str],
}

/// The enum a choice parameter's options are values of, with its members in the options' order.
#[derive(Debug)]
pub struct LibraryEnum {
    pub key: &'static str,
    /// `Type.FullName` (nested types with `+`).
    pub type_name: &'static str,
    pub members: &'static [&'static str],
}

impl LibraryType {
    /// The effect type a recipe's `Id` names.
    pub fn by_full_name(full_name: &str) -> Option<&'static LibraryType> {
        TYPES.iter().find(|t| t.full_name == full_name)
    }

    /// Every effect type, in the order of their full names.
    pub fn all() -> &'static [LibraryType] {
        TYPES
    }

    /// The effect it runs.
    pub fn definition(&self) -> Option<&'static EffectDefinition> {
        effects::find(self.id)
    }

    fn enum_of(&self, key: &str) -> Option<&'static LibraryEnum> {
        self.enums.iter().find(|e| e.key == key)
    }
}

/// A stored value read back (`DecodeValue`'s result).
#[derive(Clone, Debug, PartialEq)]
pub enum StoredValue {
    None,
    Double(f64),
    /// A decimal, as its invariant text.
    Decimal(String),
    Bool(bool),
    Text(String),
    /// `0xAARRGGBB`.
    Color(u32),
    Int(i32),
    Float(f32),
    /// An enum value: its type's full name and member name.
    Enum(String, String),
}

/// `DecodeValue`. `None` where C# throws (a number that does not parse, an enum without `|`), which makes `Restore`
/// leave the filter out; an enum type C# cannot find reads as [`StoredValue::None`].
pub fn decode_value(text: &str) -> Option<StoredValue> {
    // C# tests `Length < 2` and takes `text[2..]`, both in UTF-16 units.
    let mut chars = text.char_indices();
    let Some((_, tag)) = chars.next() else { return Some(StoredValue::None) };
    if tag.len_utf16() == 2 {
        // The tag is half of a surrogate pair, which no case matches.
        return Some(StoredValue::None);
    }
    // One UTF-16 unit only: `Length < 2`.
    let Some((i, second)) = chars.next() else { return Some(StoredValue::None) };
    if second.len_utf16() == 2 {
        // The cut falls inside a surrogate pair: the body starts with a lone low surrogate, which no number, colour
        // or enum parses, and which a string keeps (as U+FFFD here).
        let rest = &text[i + second.len_utf8()..];
        return match tag {
            'd' | 'm' | 'i' | 'f' | 'c' => None,
            'b' => Some(StoredValue::Bool(false)),
            's' => Some(StoredValue::Text(format!("\u{FFFD}{rest}"))),
            // The type name holds the surrogate, so C# finds no type; without a `|` it throws.
            'e' => rest.contains('|').then_some(StoredValue::None),
            _ => Some(StoredValue::None),
        };
    }
    let body = &text[i + second.len_utf8()..];
    Some(match tag {
        'd' => StoredValue::Double(parse_float(body)?),
        'm' => StoredValue::Decimal(parse_decimal(body)?),
        'b' => StoredValue::Bool(body == "1"),
        's' => StoredValue::Text(body.to_string()),
        'c' => StoredValue::Color(u32::from_str_radix(body.trim(), 16).ok()?),
        'i' => StoredValue::Int(body.trim().parse().ok()?),
        'f' => StoredValue::Float(parse_float(body)? as f32),
        'e' => {
            let (type_name, member) = body.split_once('|')?;
            let known = TYPES.iter().flat_map(|t| t.enums.iter()).find(|e| e.type_name == type_name);
            match known {
                Some(e) if e.members.contains(&member) => StoredValue::Enum(type_name.to_string(), member.to_string()),
                _ => StoredValue::None,
            }
        }
        _ => StoredValue::None,
    })
}

/// `decimal.Parse` with the invariant culture (`NumberStyles.Number`): white space around, a leading or a trailing
/// sign, group separators in the whole part, one decimal point, no exponent, and at most `decimal.MaxValue` after
/// rounding. Returns the value as invariant text without group separators.
fn parse_decimal(text: &str) -> Option<String> {
    let white = |c: char| c == ' ' || ('\t'..='\r').contains(&c);
    let t = text.trim_matches(white);
    // A trailing sign may have white space before it (`1 -`).
    let (sign, digits) = if let Some(rest) = t.strip_prefix('-') {
        ("-", rest)
    } else if let Some(rest) = t.strip_prefix('+') {
        ("", rest)
    } else if let Some(rest) = t.strip_suffix('-') {
        ("-", rest.trim_end_matches(white))
    } else if let Some(rest) = t.strip_suffix('+') {
        ("", rest.trim_end_matches(white))
    } else {
        ("", t)
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    // A group separator can't come first.
    if whole.starts_with(',') {
        return None;
    }
    if !whole.chars().all(|c| c.is_ascii_digit() || c == ',') || !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let whole: String = whole.chars().filter(|&c| c != ',').collect();
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    // `decimal.MaxValue` is 79,228,162,514,264,337,593,543,950,335; at 29 digits a fraction no longer fits and
    // rounds the whole part, up from .5.
    const MAX: &str = "79228162514264337593543950335";
    let significant = whole.trim_start_matches('0');
    if significant.len() > 29 || (significant.len() == 29 && (significant > MAX || (significant == MAX && fraction.starts_with(['5', '6', '7', '8', '9'])))) {
        return None;
    }
    let whole = if whole.is_empty() { "0" } else { &whole };
    Some(if fraction.is_empty() { format!("{sign}{whole}") } else { format!("{sign}{whole}.{fraction}") })
}

/// `double.Parse` with the invariant culture: Rust's parser, without the `inf` .NET does not read.
fn parse_float(text: &str) -> Option<f64> {
    let t = text.trim();
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned.eq_ignore_ascii_case("inf") {
        return None;
    }
    t.parse::<f64>().ok()
}

/// `EncodeValue` of a parameter's value, as the C# dialog would have stored it for that parameter.
fn encode_value(ty: &LibraryType, key: &str, kind: &ParamKind, value: &Value) -> String {
    match (kind, value) {
        (ParamKind::Slider { .. }, Value::Number(v)) => format!("d:{}", dotnet_double(*v)),
        (ParamKind::Number { .. }, Value::Number(v)) => format!("m:{}", dotnet_decimal(*v)),
        (_, Value::Bool(b)) => format!("b:{}", if *b { 1 } else { 0 }),
        (_, Value::Choice(i)) => match ty.enum_of(key) {
            Some(e) => format!("e:{}|{}", e.type_name, e.members.get(*i).copied().unwrap_or("")),
            None => "n:".into(),
        },
        (_, Value::Color([r, g, b, a])) => format!("c:{:02X}{:02X}{:02X}{:02X}", a, r, g, b),
        (_, Value::Text(s)) => format!("s:{s}"),
        _ => "n:".into(),
    }
}

/// The value's `ToString()`, which a smart filter's key shows.
fn display_value(ty: &LibraryType, key: &str, kind: &ParamKind, value: &Value) -> String {
    match (kind, value) {
        (ParamKind::Slider { .. }, Value::Number(v)) => dotnet_double(*v),
        (ParamKind::Number { .. }, Value::Number(v)) => dotnet_decimal(*v),
        (_, Value::Bool(b)) => if *b { "True" } else { "False" }.into(),
        (_, Value::Choice(i)) => ty.enum_of(key).and_then(|e| e.members.get(*i)).copied().unwrap_or("").into(),
        (_, Value::Color([r, g, b, a])) => format!("#{a:02x}{r:02x}{g:02x}{b:02x}"),
        (_, Value::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

/// A decimal made from a double (`(decimal)v`, which keeps 15 significant digits), as its invariant text.
pub fn dotnet_decimal(v: f64) -> String {
    let text = format!("{:.*e}", 14, v);
    let rounded: f64 = text.parse().unwrap_or(v);
    let mut s = format!("{rounded}");
    if s.contains('e') {
        s = format!("{rounded:.20}").trim_end_matches('0').trim_end_matches('.').to_string();
    }
    s
}

/// The effect's values from a recipe: each parameter takes its stored value when the value has the type the C#
/// parameter reads (`EffectParameter.Apply`), and its default otherwise.
pub fn values_from_recipe(ty: &LibraryType, definition: &EffectDefinition, stored: &[(String, String)]) -> Values {
    let mut values = definition.defaults();
    for (index, param) in definition.params.iter().enumerate() {
        let Some((_, text)) = stored.iter().find(|(k, _)| k == param.key) else { continue };
        let Some(stored) = decode_value(text) else { continue };
        let value = match (param.kind, stored) {
            (ParamKind::Slider { .. }, StoredValue::Double(v)) if ty.int_sliders.contains(&param.key) => Value::Number(v.round_ties_even()),
            (ParamKind::Slider { .. }, StoredValue::Double(v)) => Value::Number(v),
            (ParamKind::Number { .. }, StoredValue::Decimal(m)) => Value::Number(m.trim().parse().unwrap_or(0.0)),
            (ParamKind::Number { .. }, StoredValue::Double(v)) => Value::Number(v),
            (ParamKind::Number { .. }, StoredValue::Int(i)) => Value::Number(i as f64),
            (ParamKind::Toggle { .. }, StoredValue::Bool(b)) => Value::Bool(b),
            (ParamKind::Choice { .. }, StoredValue::Enum(type_name, member)) => match ty.enum_of(param.key) {
                Some(e) if e.type_name == type_name => match e.members.iter().position(|m| *m == member) {
                    Some(i) => Value::Choice(i),
                    None => continue,
                },
                _ => continue,
            },
            (ParamKind::Color { .. }, StoredValue::Color(c)) => Value::Color([(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]),
            (ParamKind::Text { .. } | ParamKind::FilePath { .. }, StoredValue::Text(s)) => Value::Text(s),
            _ => continue,
        };
        values.set(index, value);
    }
    values
}

/// `SmartFilterFactory.CreateLibrary`: a smart filter running an effect with these values; `index` is its place on
/// the smart object. It stores what the Photo editor's dialog stores: every parameter it has an editor for, which
/// file paths have not.
pub fn create_library(ty: &LibraryType, name: &str, values: &Values, index: usize) -> SmartFilter {
    let params = values.params();
    let mut library = Vec::new();
    let mut shown = Vec::new();
    for (i, p) in params.iter().enumerate() {
        if matches!(p.kind, ParamKind::FilePath { .. }) {
            continue;
        }
        library.push((p.key.to_string(), encode_value(ty, p.key, &p.kind, values.get(i))));
        shown.push(format!("{}={}", p.key, display_value(ty, p.key, &p.kind, values.get(i))));
    }
    let recipe = SmartFilterRecipe { kind: super::smart_filters::LIBRARY_KIND.into(), id: ty.full_name.into(), library: Some(library), ..SmartFilterRecipe::default() };
    SmartFilter { name: name.into(), key: format!("{}{}#{index}", ty.name, shown.join(",")), enabled: true, recipe: Some(recipe) }
}

/// Whether `Restore` keeps a library recipe: its type exists and every stored value reads back.
pub fn restorable(recipe: &SmartFilterRecipe) -> bool {
    LibraryType::by_full_name(&recipe.id).is_some() && recipe.library.iter().flatten().all(|(_, v)| decode_value(v).is_some())
}

/// `LibraryFunc`: the effect run on the image's straight colours (`ToUnpremul`), and the result premultiplied again
/// (`ImageOps.Convert`). An effect the port does not have leaves the image as it is.
pub fn apply(recipe: &SmartFilterRecipe, source: &Pixmap) -> Pixmap {
    let Some(ty) = LibraryType::by_full_name(&recipe.id) else { return source.clone() };
    let Some(definition) = ty.definition() else { return source.clone() };
    let values = values_from_recipe(ty, definition, recipe.library.as_deref().unwrap_or(&[]));
    let straight = unpremultiply(source);
    let result = if ty.id == "resize_image" {
        // The C# effect keeps the aspect ratio on the largest dimension (`AspectRatioAnchor`, not a parameter); the
        // port picks the side changed last, which a recipe has no notion of.
        let (w, h) = effects::resize_target_size(
            straight.width(),
            straight.height(),
            values.int("width"),
            values.int("height"),
            values.bool("maintain_aspect_ratio"),
            effects::ResizeAnchor::LargestDimension,
        );
        effects::on_unpremultiplied_bitmap(|| effects::resize_image(&straight, w, h))
    } else {
        definition.apply_unpremultiplied(&straight, &values)
    };
    premultiply(&result)
}

/// Skia's premultiplied to straight conversion (`SKPixmap.ReadPixels` into an unpremultiplied bitmap), as its raster
/// pipeline does it on x64: bytes loaded as `byte * (1/255)`, each channel times `1 / alpha`, stored rounded half to
/// even (`_mm_cvtps_epi32`). Checked on every channel and alpha pair.
pub fn unpremultiply(source: &Pixmap) -> RgbaImage {
    const INV_255: f32 = 1.0 / 255.0;
    let mut out = RgbaImage::new(source.width(), source.height());
    for (o, p) in out.pixels_mut().zip(source.data().chunks_exact(4)) {
        let a = p[3];
        if a == 0 {
            o.0 = [0, 0, 0, 0];
            continue;
        }
        let scale = 1.0 / (a as f32 * INV_255);
        let ch = |c: u8| ((c as f32 * INV_255 * scale).clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
        o.0 = [ch(p[0]), ch(p[1]), ch(p[2]), a];
    }
    out
}

/// Drawing a straight image into a premultiplied one (`ImageOps.Convert`): each channel times alpha, rounded.
pub fn premultiply(image: &RgbaImage) -> Pixmap {
    let mut out = crate::surface::new_pixmap(image.width() as i32, image.height() as i32);
    for (o, p) in out.data_mut().chunks_exact_mut(4).zip(image.pixels()) {
        let [r, g, b, a] = p.0;
        let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
        o.copy_from_slice(&[m(r), m(g), m(b), a]);
    }
    out
}
