//! Smart filters (`Imaging/SmartFilterFactory.cs`): making them from a filter or an adjustment, rebuilding them
//! from the recipe a project stores, and running them on a smart object's source.
//!
//! A C# smart filter holds a delegate built from its recipe; here [`apply`] reads the recipe each time. The Image
//! Editor's effects (`library` recipes) are [`crate::imaging::library_effects`].

use tiny_skia::Pixmap;

use crate::adjustment::AdjustmentSettings;
use crate::color::Color;
use crate::geometry::RectI;
use crate::imaging::{adjustments, library_effects};
use crate::imaging::filters::{self, FilterContext, FilterDefinition, FilterValues, dotnet_float};
use crate::kinds::{SmartFilter, SmartFilterRecipe};

/// The recipe kinds (`FilterKind`, `AdjustmentKind`, `LibraryKind`).
pub const FILTER_KIND: &str = "filter";
pub const ADJUSTMENT_KIND: &str = "adjustment";
pub const LIBRARY_KIND: &str = "library";

/// `SmartFilterFactory.CreateFilter`: a smart filter running a Filter menu filter with these values; `index` is its
/// place on the smart object, which keeps two equal filters apart.
pub fn create_filter(filter: &FilterDefinition, values: &FilterValues, context: &FilterContext, index: usize) -> SmartFilter {
    let recipe = SmartFilterRecipe {
        kind: FILTER_KIND.into(),
        id: filter.id(),
        values: Some(values.clone()),
        seed: context.seed,
        foreground: context.foreground,
        background: context.background,
        ..SmartFilterRecipe::default()
    };
    SmartFilter { name: filter.display_name().into(), key: format!("{}#{index}", filter.key(values)), enabled: true, recipe: Some(recipe) }
}

/// `SKColor.ToString()`: `#aarrggbb`.
fn sk_color_string(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.a, c.r, c.g, c.b)
}

/// `SmartFilterFactory.CreateAdjustment`: a smart filter applying an adjustment.
pub fn create_adjustment(name: &str, settings: &AdjustmentSettings, index: usize) -> SmartFilter {
    let snapshot = settings.clone();
    let mut values: Vec<&(String, f32)> = snapshot.values.iter().collect();
    values.sort_by(|a, b| a.0.cmp(&b.0));
    let values: Vec<String> = values.iter().map(|(k, v)| format!("{k}{}", dotnet_float(*v))).collect();
    let colors = |list: &[Color]| list.iter().map(|&c| sk_color_string(c)).collect::<Vec<_>>().join(",");
    let key = format!(
        "{}:{}:{}:{}:{}#{index}",
        snapshot.kind.id(),
        values.join(","),
        snapshot.lut.as_ref().map_or("", |l| l.name.as_str()),
        colors(&snapshot.sample_colors),
        colors(&snapshot.excluded_colors)
    );
    let recipe = SmartFilterRecipe { kind: ADJUSTMENT_KIND.into(), id: snapshot.kind.id().into(), adjustment: Some(snapshot), ..SmartFilterRecipe::default() };
    SmartFilter { name: name.into(), key, enabled: true, recipe: Some(recipe) }
}

/// `SmartFilterFactory.Restore`: a stored smart filter, or `None` when its filter no longer exists (or the recipe
/// is missing), which a project then leaves out.
pub fn restore(name: &str, key: &str, enabled: bool, recipe: Option<&SmartFilterRecipe>) -> Option<SmartFilter> {
    let recipe = recipe?;
    let runs = match recipe.kind.as_str() {
        FILTER_KIND => filters::find(&recipe.id).is_some(),
        ADJUSTMENT_KIND => recipe.adjustment.is_some(),
        // An Image Editor effect: its type must exist and every stored value must read back.
        LIBRARY_KIND => library_effects::restorable(recipe),
        _ => false,
    };
    // The recipe stays as stored; [`apply`] starts its values from the filter's defaults.
    runs.then(|| SmartFilter { name: name.into(), key: key.into(), enabled, recipe: Some(recipe.clone()) })
}

/// A filter's defaults with the stored values over them (`definition.Defaults` then `values[key] = value`).
fn merged_values(definition: &FilterDefinition, stored: Option<&FilterValues>) -> FilterValues {
    let mut values = definition.defaults();
    for (key, value) in stored.into_iter().flatten() {
        match values.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = *value,
            None => values.push((key.clone(), *value)),
        }
    }
    values
}

/// Runs a smart filter on an image: its filter, its adjustment or its Image Editor effect; nothing for a filter
/// without a recipe.
pub fn apply(filter: &SmartFilter, source: &Pixmap) -> Pixmap {
    let Some(recipe) = &filter.recipe else { return source.clone() };
    match recipe.kind.as_str() {
        FILTER_KIND => match filters::find(&recipe.id) {
            Some(definition) => {
                let values = merged_values(definition, recipe.values.as_ref());
                let context = FilterContext { foreground: recipe.foreground, background: recipe.background, seed: recipe.seed };
                definition.apply(source, &values, &context)
            }
            None => source.clone(),
        },
        ADJUSTMENT_KIND => match &recipe.adjustment {
            Some(settings) => {
                let mut copy = source.clone();
                let full = RectI::new(0, 0, copy.width() as i32, copy.height() as i32);
                adjustments::apply(settings, &mut copy, full, None);
                copy
            }
            None => source.clone(),
        },
        LIBRARY_KIND => library_effects::apply(recipe, source),
        _ => source.clone(),
    }
}

/// `SmartObjectLayer.GetFilteredSource`'s work: the enabled filters run in order on a copy of the source.
pub fn apply_all(filters: &[SmartFilter], source: &Pixmap) -> Pixmap {
    let mut current = source.clone();
    for filter in filters.iter().filter(|f| f.enabled) {
        current = apply(filter, &current);
    }
    current
}
