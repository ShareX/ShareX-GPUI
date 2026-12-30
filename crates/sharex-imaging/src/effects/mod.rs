//! Image effects of the Image Editor (`ShareX.ImageEditor/Core/ImageEffects`): a catalog of effects, each with
//! its parameter schema and a function from an image and parameter values to a new image.
//!
//! The editor builds its effect browser and its parameter panel from the schema, as the C# editor does from
//! `ImageEffectBase.Parameters` (`SchemaDrivenEffectDialog`). Effects are pure: they read the source image and
//! return a new one, so the editor can preview them on a copy and apply the last preview.

mod adjustments;
mod drawings;
mod filters;
mod helpers;
mod manipulations;
pub mod skia;
#[cfg(test)]
mod test_util;

pub use manipulations::{auto_crop, resize_image, resize_smooth, resize_target_size, ResizeAnchor};

use image::RgbaImage;
use std::sync::OnceLock;

/// Runs `f` with the effects and helpers here ([`resize_image`] too) working as on an unpremultiplied bitmap, as the
/// Photo editor's smart filters hand them (see [`EffectDefinition::apply_unpremultiplied`]).
pub fn on_unpremultiplied_bitmap<R>(f: impl FnOnce() -> R) -> R {
    helpers::with_store(true, f)
}

/// The groups of the effect browser (`ImageEffectCategory`), in their order there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EffectCategory {
    Manipulations,
    Adjustments,
    Filters,
    Drawings,
}

impl EffectCategory {
    pub const ALL: [EffectCategory; 4] = [Self::Manipulations, Self::Adjustments, Self::Filters, Self::Drawings];

    /// The English name, also the suffix of its `EffectBrowserPanel_Category_` string.
    pub fn name(self) -> &'static str {
        match self {
            Self::Manipulations => "Manipulations",
            Self::Adjustments => "Adjustments",
            Self::Filters => "Filters",
            Self::Drawings => "Drawings",
        }
    }
}

/// The editor control of a parameter and its range (`EffectParameter` and its subclasses).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamKind {
    /// `SliderEffectParameter`: dragged in steps of `tick` when `snap` is on; its value shown with `format`, a .NET
    /// composite format such as `{0:0.0}` or `{0:0}%` (`ValueStringFormat` without its leading `{}`).
    Slider { min: f64, max: f64, default: f64, tick: f64, snap: bool, format: &'static str },
    /// `CheckboxEffectParameter`, shown as a toggle switch.
    Toggle { default: bool },
    /// `EnumEffectParameter`: the option labels and the default index.
    Choice { options: &'static [&'static str], default: usize },
    /// `ColorEffectParameter`, straight RGBA.
    Color { default: [u8; 4] },
    /// `NumericEffectParameter`, a number box with spin buttons.
    Number { min: f64, max: f64, default: f64, increment: f64, decimals: u8 },
    /// `TextEffectParameter`.
    Text { default: &'static str },
    /// `FilePathEffectParameter`: a text box and a Browse... button.
    FilePath { default: &'static str },
}

/// One parameter of an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    /// The key it is saved and looked up under (`EffectParameter.Key`).
    pub key: &'static str,
    /// The English label (`EffectParameter.Label`; the C# editor does not translate these).
    pub label: &'static str,
    pub kind: ParamKind,
}

impl Param {
    pub const fn new(key: &'static str, label: &'static str, kind: ParamKind) -> Self {
        Self { key, label, kind }
    }

    /// `EffectParameters.IntSlider`: whole numbers, ticks of one.
    pub const fn int_slider(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> Self {
        Self::new(key, label, ParamKind::Slider { min: min as f64, max: max as f64, default: default as f64, tick: 1.0, snap: true, format: "{0:0}" })
    }

    /// `EffectParameters.FloatSlider` with its defaults: ticks of one, snapped, shown as a whole number.
    pub const fn slider(key: &'static str, label: &'static str, min: f64, max: f64, default: f64) -> Self {
        Self::new(key, label, ParamKind::Slider { min, max, default, tick: 1.0, snap: true, format: "{0:0}" })
    }

    /// A slider's `tickFrequency` and `isSnapToTickEnabled`.
    pub const fn ticks(self, tick: f64, snap: bool) -> Self {
        match self.kind {
            ParamKind::Slider { min, max, default, format, .. } => Self { kind: ParamKind::Slider { min, max, default, tick, snap, format }, ..self },
            _ => self,
        }
    }

    /// A slider's `valueStringFormat`, without the leading `{}` (`"{0:0.0}"`).
    pub const fn format(self, format: &'static str) -> Self {
        match self.kind {
            ParamKind::Slider { min, max, default, tick, snap, .. } => Self { kind: ParamKind::Slider { min, max, default, tick, snap, format }, ..self },
            _ => self,
        }
    }

    /// A number box's `increment`.
    pub const fn increment(self, increment: f64) -> Self {
        match self.kind {
            ParamKind::Number { min, max, default, decimals, .. } => Self { kind: ParamKind::Number { min, max, default, increment, decimals }, ..self },
            _ => self,
        }
    }

    /// `EffectParameters.DoubleNumeric`: a number box with `decimals` decimals (its `formatString`, `"0.0"` by
    /// default) stepping by `increment`.
    pub const fn number(key: &'static str, label: &'static str, min: f64, max: f64, default: f64, increment: f64, decimals: u8) -> Self {
        Self::new(key, label, ParamKind::Number { min, max, default, increment, decimals })
    }

    /// `EffectParameters.Text`.
    pub const fn text(key: &'static str, label: &'static str, default: &'static str) -> Self {
        Self::new(key, label, ParamKind::Text { default })
    }

    /// How the editor shows `value`: a slider's value with its format, a number box's with its decimals.
    pub fn display(&self, value: f64) -> String {
        match self.kind {
            ParamKind::Slider { format, .. } => format_dotnet(format, value),
            ParamKind::Number { decimals, .. } => {
                let pattern = if decimals == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(decimals as usize)) };
                format_custom(&pattern, value)
            }
            _ => format_custom("0.##", value),
        }
    }

    pub const fn toggle(key: &'static str, label: &'static str, default: bool) -> Self {
        Self::new(key, label, ParamKind::Toggle { default })
    }

    pub const fn choice(key: &'static str, label: &'static str, options: &'static [&'static str], default: usize) -> Self {
        Self::new(key, label, ParamKind::Choice { options, default })
    }

    pub const fn color(key: &'static str, label: &'static str, default: [u8; 4]) -> Self {
        Self::new(key, label, ParamKind::Color { default })
    }

    /// `EffectParameters.IntNumeric`.
    pub const fn int_number(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> Self {
        Self::new(key, label, ParamKind::Number { min: min as f64, max: max as f64, default: default as f64, increment: 1.0, decimals: 0 })
    }

    pub const fn file_path(key: &'static str, label: &'static str) -> Self {
        Self::new(key, label, ParamKind::FilePath { default: "" })
    }

    /// The value the parameter starts at.
    pub fn default_value(&self) -> Value {
        match self.kind {
            ParamKind::Slider { default, .. } | ParamKind::Number { default, .. } => Value::Number(default),
            ParamKind::Toggle { default } => Value::Bool(default),
            ParamKind::Choice { default, .. } => Value::Choice(default),
            ParamKind::Color { default } => Value::Color(default),
            ParamKind::Text { default } | ParamKind::FilePath { default } => Value::Text(default.to_string()),
        }
    }

    /// `value` brought into the parameter's range and type, so effects never see a value the control could not
    /// produce.
    pub fn clamp(&self, value: Value) -> Value {
        match (self.kind, value) {
            (ParamKind::Slider { min, max, .. } | ParamKind::Number { min, max, .. }, Value::Number(v)) if v.is_finite() => {
                Value::Number(v.clamp(min, max))
            }
            (ParamKind::Toggle { .. }, v @ Value::Bool(_)) => v,
            (ParamKind::Choice { options, .. }, Value::Choice(i)) if i < options.len() => Value::Choice(i),
            (ParamKind::Color { .. }, v @ Value::Color(_)) => v,
            (ParamKind::Text { .. } | ParamKind::FilePath { .. }, v @ Value::Text(_)) => v,
            _ => self.default_value(),
        }
    }
}

/// `string.Format(format, value)` for the composite formats the effect sliders use: literal text around one `{0:pattern}`
/// (or `{0}`), the pattern a .NET custom numeric format of `0`, `.`, `0` and `#` digits and an optional `%`.
pub fn format_dotnet(format: &str, value: f64) -> String {
    let format = format.strip_prefix("{}").unwrap_or(format);
    let Some(open) = format.find("{0") else { return format.to_string() };
    let Some(close) = format[open..].find('}').map(|c| open + c) else { return format.to_string() };
    let inner = &format[open + 2..close];
    let pattern = inner.strip_prefix(':').unwrap_or("");
    let body = if pattern.is_empty() { format!("{value}") } else { format_custom(pattern, value) };
    format!("{}{}{}", &format[..open], body, &format[close + 1..])
}

/// A positive `value` rounded to `decimals`, a half up, as .NET's formats round it: from its 15 significant digits, so
/// that 1.005, a little less than that in binary, becomes 1.01.
pub(crate) fn round_half_up(value: f64, decimals: usize) -> f64 {
    let scale = 10f64.powi(decimals as i32);
    let scaled = value * scale;
    format!("{scaled:.14e}").parse().unwrap_or(scaled).round() / scale
}

/// A .NET custom numeric format such as `0`, `0.0`, `0.##` or `0%`: rounded half away from zero, `-` kept on a
/// negative value that rounds to zero, as .NET Core does.
pub fn format_custom(pattern: &str, value: f64) -> String {
    let percent = pattern.contains('%');
    let v = if percent { value * 100.0 } else { value };
    let decimals_part = pattern.split_once('.').map_or("", |(_, d)| d);
    let required = decimals_part.chars().filter(|c| *c == '0').count();
    let optional = decimals_part.chars().filter(|c| *c == '#').count();
    let total = required + optional;
    let rounded = round_half_up(v.abs(), total);
    let mut text = format!("{rounded:.total$}");
    if optional > 0 {
        let mut trimmed = 0;
        while trimmed < optional && text.ends_with('0') {
            text.pop();
            trimmed += 1;
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    let sign = if v < 0.0 { "-" } else { "" };
    format!("{sign}{text}{}", if percent { "%" } else { "" })
}

/// A parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Choice(usize),
    Color([u8; 4]),
    Text(String),
}

/// The values of an effect's parameters, in the order of its schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    params: &'static [Param],
    values: Vec<Value>,
    /// When each value last changed, in `set` calls (0: never), for effects that care which of two values the
    /// user changed last (`NumericParameterState.LastChangedSequence`).
    changed: Vec<u64>,
    sets: u64,
}

impl Values {
    /// Every parameter at its default.
    pub fn defaults(params: &'static [Param]) -> Self {
        Self { params, values: params.iter().map(Param::default_value).collect(), changed: vec![0; params.len()], sets: 0 }
    }

    pub fn params(&self) -> &'static [Param] {
        self.params
    }

    pub fn get(&self, index: usize) -> &Value {
        &self.values[index]
    }

    /// Sets parameter `index`, clamped to its range. Returns whether the value changed.
    pub fn set(&mut self, index: usize, value: Value) -> bool {
        let value = self.params[index].clamp(value);
        if self.values[index] == value {
            return false;
        }
        self.values[index] = value;
        self.sets += 1;
        self.changed[index] = self.sets;
        true
    }

    /// Which of the parameters `a` and `b` changed last: `Less` when `a` did, `Greater` when `b` did, `Equal` when
    /// neither changed.
    pub fn changed_last(&self, a: &str, b: &str) -> std::cmp::Ordering {
        let seq = |key| self.index_of(key).map_or(0, |i| self.changed[i]);
        seq(b).cmp(&seq(a))
    }

    /// Sets the parameter named `key`, if the effect has it.
    pub fn set_key(&mut self, key: &str, value: Value) -> bool {
        self.index_of(key).is_some_and(|i| self.set(i, value))
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.params.iter().position(|p| p.key == key)
    }

    fn value(&self, key: &str) -> Option<&Value> {
        self.index_of(key).map(|i| &self.values[i])
    }

    /// A number parameter (0 when the effect has no such parameter).
    pub fn number(&self, key: &str) -> f64 {
        match self.value(key) {
            Some(Value::Number(v)) => *v,
            _ => 0.0,
        }
    }

    pub fn f32(&self, key: &str) -> f32 {
        self.number(key) as f32
    }

    /// A whole-number parameter, rounded half away from zero (`IntNumeric`; sliders snap to whole numbers).
    pub fn int(&self, key: &str) -> i32 {
        self.number(key).round() as i32
    }

    pub fn bool(&self, key: &str) -> bool {
        matches!(self.value(key), Some(Value::Bool(true)))
    }

    pub fn choice(&self, key: &str) -> usize {
        match self.value(key) {
            Some(Value::Choice(i)) => *i,
            _ => 0,
        }
    }

    pub fn color(&self, key: &str) -> [u8; 4] {
        match self.value(key) {
            Some(Value::Color(c)) => *c,
            _ => [0, 0, 0, 0],
        }
    }

    pub fn text(&self, key: &str) -> &str {
        match self.value(key) {
            Some(Value::Text(s)) => s,
            _ => "",
        }
    }
}

/// What the editor does when an effect is chosen in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    /// Changes only the image (`ApplyImageEffect`): annotations stay where they are.
    Image,
    /// An editor operation (`EditorOperationCatalog`): it changes the image size or orientation, so the editor
    /// applies it itself and moves the annotations with the image.
    Operation(Operation),
}

/// The editor operations of the effect browser (`EditorOperationKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    AutoCrop,
    Crop,
    ResizeImage,
    ResizeCanvas,
    Rotate90Clockwise,
    Rotate90CounterClockwise,
    Rotate180,
    RotateCustomAngle,
    FlipHorizontal,
    FlipVertical,
}

/// An effect of the catalog (`ImageEffectBase`).
pub struct EffectDefinition {
    /// The id its name is localized and its favorites and recent entries are saved under (`Id`).
    pub id: &'static str,
    /// The English name (`Name`), used when its `EffectBrowserPanel_Effect_<id>` string is missing.
    pub name: &'static str,
    pub description: &'static str,
    /// A `sharex-icons` key.
    pub icon: &'static str,
    pub category: EffectCategory,
    /// Applied at once from the browser, without its panel (`EffectExecutionMode.Immediate`).
    pub immediate: bool,
    pub kind: EffectKind,
    pub params: &'static [Param],
    apply: fn(&RgbaImage, &Values) -> RgbaImage,
}

impl EffectDefinition {
    /// Every parameter at its default.
    pub fn defaults(&self) -> Values {
        Values::defaults(self.params)
    }

    /// Runs the effect on `source`. An empty source, values of another effect, or an effect that fails (an image too
    /// large to make: a resize typed as 10000 x 300000) give a copy of the source.
    pub fn apply(&self, source: &RgbaImage, values: &Values) -> RgbaImage {
        if source.width() == 0 || source.height() == 0 || !std::ptr::eq(values.params, self.params) {
            return source.clone();
        }
        sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(source, values))).unwrap_or_else(|_| source.clone())
    }

    fn run(&self, source: &RgbaImage, values: &Values) -> RgbaImage {
        // The Image Editor's bitmaps are premultiplied, so a translucent pixel's colour reaches the effect as it reads
        // back from that (`SKBitmap.Pixels`), which can be a level off what was decoded.
        if !helpers::straight_store()
            && let Some(held) = helpers::premultiplied_round_trip(source)
        {
            return (self.apply)(&held, values);
        }
        (self.apply)(source, values)
    }

    /// Runs the effect as the Photo editor's smart filters do (`SmartFilterFactory.LibraryFunc`): on an
    /// unpremultiplied bitmap, so the effects that read or write raw pixels see the straight colours instead of the
    /// premultiplied ones the Image Editor's bitmaps hold. The two differ only on translucent pixels.
    pub fn apply_unpremultiplied(&self, source: &RgbaImage, values: &Values) -> RgbaImage {
        on_unpremultiplied_bitmap(|| self.apply(source, values))
    }

    /// Opens a panel (`ExecutionMode.Previewable`): the browser adds "..." to its name.
    pub fn opens_panel(&self) -> bool {
        !self.immediate
    }
}

impl std::fmt::Debug for EffectDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EffectDefinition").field("id", &self.id).finish_non_exhaustive()
    }
}

/// A parameter list as a `'static` slice.
macro_rules! params {
    ($($p:expr),* $(,)?) => {{
        const P: &[Param] = &[$($p),*];
        P
    }};
}
pub(crate) use params;

/// An effect that changes only the image ([`EffectKind::Image`]): applied at once from the browser when it has no
/// parameters (`EffectExecutionMode.Immediate`), else through its panel.
pub(crate) fn effect(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    icon: &'static str,
    category: EffectCategory,
    params: &'static [Param],
    apply: fn(&RgbaImage, &Values) -> RgbaImage,
) -> EffectDefinition {
    EffectDefinition { id, name, description, icon, category, immediate: params.is_empty(), kind: EffectKind::Image, params, apply }
}

/// Every effect, by category, then by English name ignoring case (`DiscoveredEffectRegistry`, `OrdinalIgnoreCase`).
pub fn catalog() -> &'static [EffectDefinition] {
    static CATALOG: OnceLock<Vec<EffectDefinition>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut all: Vec<EffectDefinition> = manipulations::definitions();
        all.extend(adjustments::definitions());
        all.extend(filters::definitions());
        all.extend(drawings::definitions());
        all.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.name.to_uppercase().cmp(&b.name.to_uppercase())));
        all
    })
}

/// The effect with `id`, ignoring case, also under the older ids the C# browser still reads (`EffectAliases`).
pub fn find(id: &str) -> Option<&'static EffectDefinition> {
    let id = normalize_id(id);
    let id = match id.as_str() {
        "resize" => "resize_image",
        "canvas" => "resize_canvas",
        "crop" => "crop_image",
        "auto_crop" | "editor_auto_crop" => "auto_crop_image",
        "rotate" => "rotate_custom_angle",
        "rotate_90" => "rotate_90_clockwise",
        "rotate_90_cc" => "rotate_90_counter_clockwise",
        other => other,
    };
    catalog().iter().find(|d| d.id == id)
}

/// `EffectItem.NormalizeEffectId`: lower-case letters and digits, other runs as one `_`, no `_` at the ends.
pub fn normalize_id(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_underscore = false;
    for c in value.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    out.trim_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_ids_are_unique_and_normalized() {
        let mut ids: Vec<&str> = catalog().iter().map(|d| d.id).collect();
        for id in &ids {
            assert_eq!(normalize_id(id), *id);
        }
        ids.sort();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len);
    }

    #[test]
    fn catalog_is_sorted_by_category_then_name() {
        let names: Vec<(EffectCategory, String)> = catalog().iter().map(|d| (d.category, d.name.to_uppercase())).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn every_parameter_default_is_in_range_and_keys_are_unique() {
        for d in catalog() {
            let mut keys: Vec<&str> = d.params.iter().map(|p| p.key).collect();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), d.params.len(), "{}", d.id);
            for p in d.params {
                assert_eq!(p.clamp(p.default_value()), p.default_value(), "{}.{}", d.id, p.key);
            }
            assert_eq!(d.immediate, d.params.is_empty(), "{}: immediate effects are the ones without parameters", d.id);
        }
    }

    #[test]
    fn every_effect_runs_on_tiny_images_at_its_defaults() {
        for d in catalog() {
            for (w, h) in [(1, 1), (2, 1), (1, 3), (7, 5)] {
                let src = RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 30) as u8, (y * 40) as u8, 100, 255]));
                let out = d.apply(&src, &d.defaults());
                assert!(out.width() > 0 && out.height() > 0, "{} on {w}x{h}", d.id);
            }
        }
    }

    #[test]
    fn find_accepts_old_ids_and_any_case() {
        assert_eq!(find("Rotate 90").map(|d| d.id), Some("rotate_90_clockwise"));
        assert_eq!(find("editor_auto_crop").map(|d| d.id), Some("auto_crop_image"));
        assert_eq!(find("TWIRL").map(|d| d.id), Some("twirl"));
        assert!(find("nope").is_none());
    }

    #[test]
    fn slider_values_show_with_their_dotnet_format() {
        assert_eq!(format_dotnet("{0:0}", 2.5), "3");
        assert_eq!(format_dotnet("{0:0}", -0.4), "-0");
        assert_eq!(format_dotnet("{}{0:0.0}", 1.25), "1.3");
        assert_eq!(format_dotnet("{0:0.00}", 1.5), "1.50");
        // A little less than the half in binary.
        assert_eq!((format_custom("0.00", 144.795), format_custom("0%", 5.105)), ("144.80".into(), "511%".into()));
        assert_eq!(format_dotnet("{0:0.#}", 1.0), "1");
        assert_eq!(format_dotnet("{0:0.#}", 1.25), "1.3");
        assert_eq!(format_dotnet("{0:0}%", 40.0), "40%");
        assert_eq!(Param::number("n", "N", 0.0, 5.0, 1.0, 0.1, 1).display(2.0), "2.0");
    }

    #[test]
    fn values_clamp_to_the_parameter_range() {
        let d = find("twirl").unwrap();
        let mut v = d.defaults();
        assert!(v.set_key("angle", Value::Number(10_000.0)));
        assert_eq!(v.number("angle"), 360.0);
        assert!(!v.set_key("angle", Value::Bool(true)) || v.number("angle") == 90.0);
        assert_eq!(v.number("angle"), 90.0, "a value of the wrong type resets to the default");
    }
}
