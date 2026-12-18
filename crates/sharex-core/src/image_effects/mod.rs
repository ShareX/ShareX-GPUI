//! Image effect presets (`ShareX.ImageEffectsLib`): the effects the Image effects window edits and the "Add image
//! effects" after capture task applies, saved in `TaskSettingsImage.ImageEffectPresets`.
//!
//! An effect keeps its properties as the JSON it was read from, in order, so a settings file reads and saves back the
//! same, whatever an effect holds. [`schema::EFFECTS`] describes every effect type: its properties, their kinds (which
//! pick their editors), the C# defaults and the clamps of the C# setters, generated from the C# classes of
//! `legacy/ShareX.ImageEffectsLib`. The typed getters read a property through the schema, so a missing or
//! unreadable value reads as its default and a value out of range as the setter would have clamped it.

pub mod schema;
pub mod schema_types;
pub mod values;

use serde::de::{MapAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sharex_annotate::Rgba8;
use std::fmt;

pub use schema::EFFECTS;
pub use schema_types::{EffectDef, EffectGroup, EnumValue, PropDef, PropKind};
pub use values::{Font, Gradient, GradientMode, GradientStop, Margins};

/// The namespace and assembly of the effect classes, for the `$type` Json.NET writes without a binder.
const TYPE_PREFIX: &str = "ShareX.ImageEffectsLib.";
const TYPE_SUFFIX: &str = ", ShareX.ImageEffectsLib";

/// The effect type named `type_name` (`Canvas`).
pub fn effect_def(type_name: &str) -> Option<&'static EffectDef> {
    EFFECTS.iter().find(|d| d.type_name == type_name)
}

/// The effect's name in the UI language (`ImageEffectsLocalization.GetEffectName`).
pub fn effect_name(def: &EffectDef) -> &'static str {
    sharex_l10n::tr_name(sharex_l10n::image_effects::CATALOG, &format!("ImageEffect_{}", def.type_name)).unwrap_or(def.name)
}

/// A property's label in the UI language (`ImageEffectsLocalization.GetPropertyName`).
pub fn prop_label(prop: &PropDef) -> &'static str {
    sharex_l10n::tr_name(sharex_l10n::image_effects::CATALOG, &format!("ImageEffectProperty_{}", prop.name)).unwrap_or(prop.label)
}

/// A property's description in the UI language, or "" (`ImageEffectsLocalization.GetPropertyDescription`).
pub fn prop_description(def: &EffectDef, prop: &PropDef) -> &'static str {
    if prop.description.trim().is_empty() {
        return "";
    }
    sharex_l10n::tr_name(sharex_l10n::image_effects::CATALOG, &format!("ImageEffectPropertyDescription_{}_{}", def.type_name, prop.name))
        .unwrap_or(prop.description)
}

/// An enum value's label in the UI language (`ImageEffectsLocalization.GetEnumValue`).
pub fn enum_label(resource: &str, value: &EnumValue) -> &'static str {
    sharex_l10n::tr_name(sharex_l10n::image_effects::CATALOG, &format!("ImageEffectEnum_{resource}_{}", value.name)).unwrap_or(value.label)
}

/// One of the three gradients `AddDefaultGradient` picks from.
fn random_default_gradient(mode: GradientMode) -> Gradient {
    let (from, to) = match fastrand::u8(0..3) {
        0 => (0x00BB8A, 0x0069A3),
        1 => (0xFF0387, 0xFF8F03),
        _ => (0xB80BC3, 0x6236FF),
    };
    Gradient { mode, stops: vec![GradientStop { color: Rgba8::rgb(from), location: 0.0 }, GradientStop { color: Rgba8::rgb(to), location: 100.0 }] }
}

/// One effect of a preset: its JSON properties in the order they were read or created. Two effects are equal when
/// they hold the same properties, in any order (a trip through `serde_json::Value` sorts them).
#[derive(Clone, Debug)]
pub struct PresetEffect {
    props: Vec<(String, Value)>,
}

impl PartialEq for PresetEffect {
    fn eq(&self, other: &Self) -> bool {
        self.props.len() == other.props.len() && self.props.iter().all(|(k, v)| other.raw(k) == Some(v))
    }
}

impl PresetEffect {
    /// A new effect of type `def` with the C# defaults, as `Activator.CreateInstance` and Json.NET would save it.
    pub fn new(def: &EffectDef) -> Self {
        let mut props = vec![("$type".to_string(), Value::String(format!("{TYPE_PREFIX}{}{TYPE_SUFFIX}", def.type_name)))];
        for p in def.props {
            props.push((p.name.to_string(), serde_json::from_str(p.default).unwrap_or(Value::Null)));
        }
        props.push(("Enabled".into(), Value::Bool(true)));
        if def.null_name {
            props.push(("Name".into(), Value::Null));
        }
        let mut effect = Self { props };
        // `Glow` and `DrawTextEx` pick each default gradient at random, `RandomFast.Next(0, 2)` being inclusive.
        match def.type_name {
            "Glow" => effect.set_gradient("Gradient", &random_default_gradient(GradientMode::ForwardDiagonal)),
            "DrawTextEx" => {
                for name in ["Gradient", "OutlineGradient", "ShadowGradient"] {
                    effect.set_gradient(name, &random_default_gradient(GradientMode::Horizontal));
                }
            }
            _ => {}
        }
        // The default texts are localized (`ImageEffectDefault_Text_watermark`, `ImageEffectDefault_Text`).
        let default_text = match def.type_name {
            "DrawText" => Some("ImageEffectDefault_Text_watermark"),
            "DrawTextEx" => Some("ImageEffectDefault_Text"),
            _ => None,
        };
        if let Some(text) = default_text.and_then(|k| sharex_l10n::tr_name(sharex_l10n::image_effects::CATALOG, k)) {
            effect.set_text("Text", text);
        }
        effect
    }

    /// The class name from `$type`: `"ShareX.ImageEffectsLib.Canvas, ShareX.ImageEffectsLib"`, or just `"Canvas"`
    /// as the packager's binder writes it.
    pub fn type_name(&self) -> &str {
        let t = self.raw("$type").and_then(Value::as_str).unwrap_or("");
        let t = t.split(',').next().unwrap_or("").trim();
        t.rsplit('.').next().unwrap_or(t)
    }

    /// Its type, or `None` for a type this version doesn't know (kept as read).
    pub fn def(&self) -> Option<&'static EffectDef> {
        effect_def(self.type_name())
    }

    /// The JSON value of a property as saved, if any.
    pub fn raw(&self, name: &str) -> Option<&Value> {
        self.props.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Sets a property's JSON value, keeping its place. A new one goes where the C# order puts it: `Name` last,
    /// after the base class's `Enabled`, and an effect's own property before both.
    pub fn set_raw(&mut self, name: &str, value: Value) {
        if let Some(slot) = self.props.iter_mut().find(|(k, _)| k == name) {
            slot.1 = value;
            return;
        }
        let at = if name == "Name" { None } else { self.props.iter().position(|(k, _)| k == "Enabled" || k == "Name") };
        let at = at.unwrap_or(self.props.len());
        self.props.insert(at, (name.to_string(), value));
    }

    /// The properties in order, `$type`, `Enabled` and `Name` included.
    pub fn raw_props(&self) -> &[(String, Value)] {
        &self.props
    }

    /// `ImageEffect.Enabled`, true when missing.
    pub fn enabled(&self) -> bool {
        self.raw("Enabled").and_then(Value::as_bool).unwrap_or(true)
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.set_raw("Enabled", Value::Bool(enabled));
    }

    /// `ImageEffect.Name`, the custom name the list shows instead of the effect's own.
    pub fn custom_name(&self) -> &str {
        self.raw("Name").and_then(Value::as_str).unwrap_or("")
    }

    /// Sets the custom name. An empty one is left out, as Json.NET leaves out the default "" (`DefaultValueHandling.
    /// Ignore`); the `null` a new effect may carry stays when the name stays empty.
    pub fn set_custom_name(&mut self, name: &str) {
        if !name.is_empty() {
            self.set_raw("Name", Value::String(name.into()));
        } else if matches!(self.raw("Name"), Some(Value::String(_))) {
            self.props.retain(|(k, _)| k != "Name");
        }
    }

    fn prop_def(&self, name: &str) -> Option<&'static PropDef> {
        self.def().and_then(|d| d.prop(name))
    }

    /// The value of a property, or its default when it is missing.
    fn value_or_default(&self, name: &str) -> Value {
        match self.raw(name) {
            Some(v) if !v.is_null() => v.clone(),
            _ => self.prop_def(name).and_then(|p| serde_json::from_str(p.default).ok()).unwrap_or(Value::Null),
        }
    }

    fn default_of(&self, name: &str) -> Option<Value> {
        self.prop_def(name).and_then(|p| serde_json::from_str(p.default).ok())
    }

    fn clamps(&self, name: &str) -> (Option<f64>, Option<f64>) {
        match self.prop_def(name).map(|p| p.kind) {
            Some(PropKind::Int { min, max } | PropKind::Byte { min, max } | PropKind::Float { min, max }) => (min, max),
            _ => (None, None),
        }
    }

    fn clamp(&self, name: &str, v: f64) -> f64 {
        let (min, max) = self.clamps(name);
        let v = min.map_or(v, |m| v.max(m));
        let mut v = max.map_or(v, |m| v.min(m));
        if let Some(PropKind::Byte { .. }) = self.prop_def(name).map(|p| p.kind) {
            // A `byte` holds 0 to 255; Json.NET refuses anything else.
            v = v.clamp(0.0, 255.0);
        }
        if self.type_name() == "Blur" && name == "Radius" && (v as i64) % 2 == 0 {
            // `Blur.Radius` makes an even radius odd.
            v += 1.0;
        }
        v
    }

    /// An integer property, clamped as its setter clamps it.
    pub fn int(&self, name: &str) -> i32 {
        let v = self.value_or_default(name).as_f64().or_else(|| self.default_of(name).and_then(|d| d.as_f64())).unwrap_or(0.0);
        self.clamp(name, v).clamp(i32::MIN as f64, i32::MAX as f64) as i32
    }

    pub fn set_int(&mut self, name: &str, v: i32) {
        let v = self.clamp(name, v as f64) as i64;
        self.set_raw(name, Value::from(v));
    }

    /// A float property, clamped as its setter clamps it.
    pub fn float(&self, name: &str) -> f32 {
        let v = self.value_or_default(name).as_f64().or_else(|| self.default_of(name).and_then(|d| d.as_f64())).unwrap_or(0.0);
        self.clamp(name, v) as f32
    }

    pub fn set_float(&mut self, name: &str, v: f32) {
        let v = self.clamp(name, v as f64) as f32;
        self.set_raw(name, values::float_json(v));
    }

    pub fn bool(&self, name: &str) -> bool {
        self.value_or_default(name).as_bool().or_else(|| self.default_of(name).and_then(|d| d.as_bool())).unwrap_or(false)
    }

    pub fn set_bool(&mut self, name: &str, v: bool) {
        self.set_raw(name, Value::Bool(v));
    }

    fn str_value(&self, name: &str) -> Option<String> {
        self.value_or_default(name).as_str().map(str::to_string)
    }

    fn parsed<T>(&self, name: &str, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.str_value(name).and_then(|s| parse(&s)).or_else(|| self.default_of(name).as_ref().and_then(Value::as_str).and_then(&parse))
    }

    /// A string property (text, file or folder).
    pub fn text(&self, name: &str) -> String {
        self.str_value(name).unwrap_or_default()
    }

    pub fn set_text(&mut self, name: &str, v: &str) {
        self.set_raw(name, Value::String(v.into()));
    }

    pub fn color(&self, name: &str) -> Rgba8 {
        self.parsed(name, values::parse_color).unwrap_or(Rgba8::BLACK)
    }

    pub fn set_color(&mut self, name: &str, c: Rgba8) {
        self.set_raw(name, Value::String(values::format_color(c)));
    }

    /// A `Point` or `Size` property.
    pub fn pair(&self, name: &str) -> (i32, i32) {
        self.parsed(name, values::parse_pair).unwrap_or((0, 0))
    }

    pub fn set_pair(&mut self, name: &str, v: (i32, i32)) {
        self.set_raw(name, Value::String(values::format_pair(v)));
    }

    pub fn margins(&self, name: &str) -> Margins {
        let crop = self.type_name() == "Crop";
        // `Crop.Margin` refuses a margin with a negative side, keeping its default.
        self.parsed(name, |s| Margins::parse(s).filter(|m| !crop || !m.has_negative())).unwrap_or_default()
    }

    /// Sets a margins property; a `Crop` margin with a negative side is refused, as its setter refuses it.
    pub fn set_margins(&mut self, name: &str, m: Margins) {
        if self.type_name() == "Crop" && m.has_negative() {
            return;
        }
        self.set_raw(name, Value::String(m.format()));
    }

    pub fn font(&self, name: &str) -> Font {
        self.parsed(name, Font::parse).unwrap_or(Font { name: "Arial".into(), size: 8.25, unit: values::FontUnit::Point, style: 0 })
    }

    pub fn set_font(&mut self, name: &str, f: &Font) {
        self.set_raw(name, Value::String(f.format()));
    }

    pub fn gradient(&self, name: &str) -> Gradient {
        Gradient::from_json(&self.value_or_default(name)).unwrap_or_default()
    }

    pub fn set_gradient(&mut self, name: &str, g: &Gradient) {
        self.set_raw(name, g.to_json());
    }

    /// An enum property's value (a flags enum's bits).
    pub fn enum_value(&self, name: &str) -> i64 {
        let Some(PropKind::Enum { values, flags, .. }) = self.prop_def(name).map(|p| p.kind) else {
            return 0;
        };
        values::parse_enum(&self.value_or_default(name), values, flags)
            .or_else(|| self.default_of(name).and_then(|d| values::parse_enum(&d, values, flags)))
            .unwrap_or(0)
    }

    /// An enum property's value name (the first matching name for a flags combination).
    pub fn enum_name(&self, name: &str) -> &'static str {
        let v = self.enum_value(name);
        match self.prop_def(name).map(|p| p.kind) {
            Some(PropKind::Enum { values, .. }) => values.iter().find(|e| e.value == v).map(|e| e.name).unwrap_or(""),
            _ => "",
        }
    }

    pub fn set_enum_value(&mut self, name: &str, v: i64) {
        if let Some(PropKind::Enum { values, flags, .. }) = self.prop_def(name).map(|p| p.kind) {
            self.set_raw(name, values::format_enum(v, values, flags));
        }
    }

    /// The text the effect list shows (`ImageEffect.ToString`): the custom name, or the effect's name with its
    /// summary after a colon.
    pub fn display_name(&self) -> String {
        let custom = self.custom_name();
        if !custom.is_empty() {
            return custom.to_string();
        }
        let Some(def) = self.def() else {
            return self.type_name().to_string();
        };
        let name = effect_name(def);
        match self.summary() {
            Some(s) if !s.is_empty() => format!("{name}: {s}"),
            _ => name.to_string(),
        }
    }

    /// `GetSummary` of each effect.
    pub fn summary(&self) -> Option<String> {
        let px = |v: i32| if v > 0 { format!("{v}px") } else { v.to_string() };
        let pct = |v: f32| if v > 0.0 { format!("{v}%") } else { v.to_string() };
        let rgb = |c: Rgba8| format!("{}, {}, {}", c.r, c.g, c.b);
        let margins = |m: Margins| if m.uniform() == -1 { format!("{}, {}, {}, {}", m.left, m.top, m.right, m.bottom) } else { m.uniform().to_string() };
        let file_name = |name: &str| {
            let path = self.text(name);
            (!path.is_empty()).then(|| file_name_safe(&path).to_string())
        };
        let truncated = |name: &str| {
            let text = self.text(name);
            (!text.is_empty()).then(|| truncate(&text, 20, "..."))
        };
        let dotnet_bool = |b: bool| if b { "True" } else { "False" };
        Some(match self.type_name() {
            "Alpha" => format!("{}, {}", self.float("Value"), self.float("Addition")),
            "Brightness" | "Contrast" | "Gamma" | "Grayscale" | "Saturation" | "Sepia" => self.float("Value").to_string(),
            "Colorize" => rgb(self.color("Color")),
            "Hue" | "Rotate" => format!("{}°", self.float("Angle")),
            "DrawBackground" => return (!self.bool("UseGradient")).then(|| rgb(self.color("Color"))),
            "DrawBackgroundImage" => return file_name("ImageFilePath"),
            "DrawBorder" => format!("{}px", self.int("Size")),
            "DrawCheckerboard" => format!("{0}x{0}", self.int("Size")),
            "DrawImage" => return file_name("ImageLocation"),
            "DrawParticles" => return file_name("ImageFolder"),
            "DrawText" | "DrawTextEx" => return truncated("Text"),
            "Blur" | "GaussianBlur" => self.int("Radius").to_string(),
            "ColorDepth" => {
                let bits = self.int("BitsPerChannel");
                format!("{bits} bit{}", if bits > 1 { "s" } else { "" })
            }
            "Glow" | "Outline" | "Pixelate" | "Shadow" => self.int("Size").to_string(),
            "Reflection" => self.int("Percentage").to_string(),
            "Slice" => format!("{}, {}", self.int("MinSliceHeight"), self.int("MaxSliceHeight")),
            "TornEdge" | "WaveEdge" => format!("{}, {}", self.int("Depth"), self.int("Range")),
            "AutoCrop" => return (self.int("Padding") > 0).then(|| self.int("Padding").to_string()),
            "Canvas" | "Crop" => margins(self.margins("Margin")),
            "Flip" => format!("{}, {}", dotnet_bool(self.bool("Horizontally")), dotnet_bool(self.bool("Vertically"))),
            "ForceProportions" => format!("{}, {}", self.int("ProportionalWidth"), self.int("ProportionalHeight")),
            "Resize" => format!("{}, {}", px(self.int("Width")), px(self.int("Height"))),
            "RoundedCorners" => self.int("CornerRadius").to_string(),
            "Scale" => format!("{}, {}", pct(self.float("WidthPercentage")), pct(self.float("HeightPercentage"))),
            "Skew" => format!("{}px, {}px", self.int("Horizontally"), self.int("Vertically")),
            _ => return None,
        })
    }
}

/// `FileHelpers.GetFileNameSafe`: the part after the last `\`, or else the last `/`.
fn file_name_safe(path: &str) -> &str {
    let pos = path.rfind('\\').or_else(|| path.rfind('/'));
    match pos {
        Some(p) => &path[p + 1..],
        None => path,
    }
}

/// `StringExtensions.Truncate(maxLength, endings)`, counted in characters.
fn truncate(s: &str, max: usize, endings: &str) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(endings.chars().count());
    if keep == 0 {
        return s.to_string();
    }
    s.chars().take(keep).collect::<String>() + endings
}

/// `ImageEffectPreset`: a name and its effects, run in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageEffectPreset {
    pub name: String,
    pub effects: Vec<PresetEffect>,
    /// Other keys the file had, kept in order after `Effects`.
    pub other: Vec<(String, Value)>,
}

impl ImageEffectPreset {
    /// `ImageEffectPreset.GetDefaultPreset`: a canvas with 30px at the bottom and a gradient text watermark.
    pub fn default_preset() -> Self {
        let mut canvas = PresetEffect::new(effect_def("Canvas").expect("Canvas"));
        canvas.set_margins("Margin", Margins { left: 0, top: 0, right: 0, bottom: 30 });
        let mut text = PresetEffect::new(effect_def("DrawText").expect("DrawText"));
        text.set_pair("Offset", (0, 0));
        text.set_bool("UseGradient", true);
        Self { name: String::new(), effects: vec![canvas, text], other: Vec::new() }
    }

    /// The text the preset list shows (`ImageEffectPreset.ToString`): its name, or "Name".
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            "Name"
        } else {
            &self.name
        }
    }
}

/// Reads `ImageEffectPresets`: `null` is no presets and a `null` preset is dropped, where serde would refuse them and
/// fail the whole settings file (Json.NET takes both).
pub fn deserialize_presets<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ImageEffectPreset>, D::Error> {
    let items: Option<Vec<Option<ImageEffectPreset>>> = Option::deserialize(d)?;
    Ok(items.unwrap_or_default().into_iter().flatten().collect())
}

/// The C# default of `TaskSettingsImage.ImageEffectPresets`.
pub fn default_presets() -> Vec<ImageEffectPreset> {
    vec![ImageEffectPreset::default_preset()]
}

/// A JSON value written with object keys in the order ShareX's classes declare them (a gradient's `Type` before
/// `Colors`, a stop's `Color` before `Location`); serde_json's own maps are sorted.
struct Ordered<'a>(&'a Value);

impl Serialize for Ordered<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        const FIRST: [&str; 4] = ["Type", "Colors", "Color", "Location"];
        match self.0 {
            Value::Object(o) => {
                let mut map = s.serialize_map(Some(o.len()))?;
                for k in FIRST.iter().filter(|k| o.contains_key(**k)) {
                    map.serialize_entry(k, &Ordered(&o[*k]))?;
                }
                for (k, v) in o.iter().filter(|(k, _)| !FIRST.contains(&k.as_str())) {
                    map.serialize_entry(k, &Ordered(v))?;
                }
                map.end()
            }
            Value::Array(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for v in a {
                    seq.serialize_element(&Ordered(v))?;
                }
                seq.end()
            }
            v => v.serialize(s),
        }
    }
}

fn serialize_props<S: SerializeMap>(map: &mut S, props: &[(String, Value)]) -> Result<(), S::Error> {
    for (k, v) in props {
        map.serialize_entry(k, &Ordered(v))?;
    }
    Ok(())
}

impl Serialize for PresetEffect {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.props.len()))?;
        serialize_props(&mut map, &self.props)?;
        map.end()
    }
}

/// Reads an object's entries in order.
struct EntriesVisitor;

impl<'de> Visitor<'de> for EntriesVisitor {
    type Value = Vec<(String, Value)>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some((k, v)) = a.next_entry::<String, Value>()? {
            entries.push((k, v));
        }
        Ok(entries)
    }
}

impl<'de> Deserialize<'de> for PresetEffect {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self { props: d.deserialize_map(EntriesVisitor)? })
    }
}

impl Serialize for ImageEffectPreset {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2 + self.other.len()))?;
        map.serialize_entry("Name", &self.name)?;
        map.serialize_entry("Effects", &self.effects)?;
        serialize_props(&mut map, &self.other)?;
        map.end()
    }
}

/// An item of `Effects`: an effect, or `None` for anything that isn't an object, which is dropped as Json.NET
/// would fail on it.
struct MaybeEffect(Option<PresetEffect>);

impl<'de> Deserialize<'de> for MaybeEffect {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = MaybeEffect;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an effect")
            }
            fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<MaybeEffect, A::Error> {
                Ok(MaybeEffect(Some(PresetEffect { props: EntriesVisitor.visit_map(a)? })))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<MaybeEffect, A::Error> {
                while a.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(MaybeEffect(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
            fn visit_unit<E>(self) -> Result<MaybeEffect, E> {
                Ok(MaybeEffect(None))
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for ImageEffectPreset {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = ImageEffectPreset;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an image effect preset")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<ImageEffectPreset, A::Error> {
                let mut preset = ImageEffectPreset::default();
                while let Some(k) = a.next_key::<String>()? {
                    match k.as_str() {
                        "Name" => preset.name = a.next_value::<Value>()?.as_str().unwrap_or("").to_string(),
                        "Effects" => {
                            let items: Option<Vec<MaybeEffect>> = a.next_value()?;
                            preset.effects = items.unwrap_or_default().into_iter().filter_map(|e| e.0).collect();
                        }
                        _ => preset.other.push((k, a.next_value()?)),
                    }
                }
                Ok(preset)
            }
        }
        d.deserialize_map(V)
    }
}
