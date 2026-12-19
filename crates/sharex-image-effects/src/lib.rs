//! Applies image effect presets (`ShareX.ImageEffectsLib`): the effects of the Image effects window and of the "Add
//! image effects" after capture task. The presets themselves are `sharex_core::image_effects`.
//!
//! Each effect reads its properties through the preset model, which gives the C# defaults and setter clamps, and is
//! ported call for call from its C# `Apply` and the HelpersLib Skia helpers it calls (`SkiaImageHelpers`,
//! `SkiaColorMatrixManager`, `SkiaConvolutionMatrixManager`, `SkiaDrawing`), on the SkiaSharp-compatible operations of
//! `sharex_imaging::effects::skia`. Images are straight-alpha RGBA.

mod adjustments;
mod drawings;
mod filters;
mod manipulations;
pub mod package;

use image::RgbaImage;
use sharex_core::image_effects::{EffectGroup, GradientStop, ImageEffectPreset, PresetEffect};
use sharex_imaging::effects::skia::DotNetRandom;

/// A straight RGBA pixel.
pub(crate) type Px = [u8; 4];

/// Runs a preset's enabled effects in order on a copy of `image` (`ImageEffectPreset.ApplyEffects`). `None` when an
/// effect gives no image, which stops the preset there.
pub fn apply_preset(preset: &ImageEffectPreset, image: &RgbaImage) -> Option<RgbaImage> {
    let mut result = image.clone();
    for effect in preset.effects.iter().filter(|e| e.enabled()) {
        result = apply_effect(effect, result)?;
    }
    Some(result)
}

/// Runs one effect (`ImageEffect.Apply`). An effect of an unknown type leaves the image as it is. `None` also when
/// the effect fails, as when a C# effect throws: values the user typed can ask for an image too large to make (a
/// canvas margin of a million pixels), which must fail the effect, not the app.
pub fn apply_effect(effect: &PresetEffect, image: RgbaImage) -> Option<RgbaImage> {
    sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_effect(effect, image))).unwrap_or(None)
}

fn run_effect(effect: &PresetEffect, image: RgbaImage) -> Option<RgbaImage> {
    let Some(def) = effect.def() else {
        return Some(image);
    };
    match dispatch(def.group, effect, image) {
        Applied::Done(result) => result,
        Applied::NotPorted(image) => Some(image),
    }
}

/// Applies `effect` through its group's module.
fn dispatch(group: EffectGroup, effect: &PresetEffect, image: RgbaImage) -> Applied {
    match group {
        EffectGroup::Adjustments => adjustments::apply(effect, image),
        EffectGroup::Drawings => drawings::apply(effect, image),
        EffectGroup::Filters => filters::apply(effect, image),
        EffectGroup::Manipulations => manipulations::apply(effect, image),
    }
}

/// Whether an effect type is ported yet; until then [`apply_effect`] leaves the image as it is.
#[cfg(test)]
fn is_ported(type_name: &str) -> bool {
    let Some(def) = sharex_core::image_effects::effect_def(type_name) else {
        return false;
    };
    let probe = RgbaImage::new(1, 1);
    let effect = PresetEffect::new(def);
    !matches!(dispatch(def.group, &effect, probe), Applied::NotPorted(_))
}

/// The size checks of the effects: 1 GiB of pixels at most, checked before allocating, since a failed allocation aborts
/// the process where a failed check is a panic [`apply_effect`] turns into a failed effect.
pub(crate) use sharex_imaging::effects::skia::{check_size, fits};

// ---------------------------------------------------------------------------------------------------------------------
// Helpers the groups share

/// A straight color property as a pixel.
pub(crate) fn color(e: &PresetEffect, name: &str) -> Px {
    e.color(name).to_array()
}

/// A gradient stop's color as a straight pixel.
pub(crate) fn stop_px(stop: &GradientStop) -> Px {
    stop.color.to_array()
}

/// `Math.Round` of a float, to even.
pub(crate) fn round_f32(v: f32) -> i32 {
    (v as f64).round_ties_even() as i32
}

/// `SkiaImageHelpers.ApplyAspectRatio`: a zero width or height follows the image's aspect ratio.
pub(crate) fn apply_aspect_ratio(width: i32, height: i32, (iw, ih): (i32, i32)) -> (i32, i32) {
    if width == 0 {
        (round_f32(height as f32 / ih as f32 * iw as f32), height)
    } else if height == 0 {
        (width, round_f32(width as f32 / iw as f32 * ih as f32))
    } else {
        (width, height)
    }
}

/// `RandomFast.Next(min, max)`: `min` to `max`, both included.
pub(crate) fn next_inclusive(random: &mut DotNetRandom, min: i32, max: i32) -> i32 {
    if min >= max {
        return min;
    }
    random.next_range(min, max.saturating_add(1))
}

/// What a group module did with an effect.
pub(crate) enum Applied {
    /// The effect ran: the new image, or `None` when the C# effect returns null.
    Done(Option<RgbaImage>),
    /// The module has no port of this type yet; the image comes back untouched.
    NotPorted(RgbaImage),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_is_ported() {
        let missing: Vec<&str> =
            sharex_core::image_effects::EFFECTS.iter().map(|d| d.type_name).filter(|t| !is_ported(t)).collect();
        assert!(missing.is_empty(), "not ported: {missing:?}");
    }

    #[test]
    fn an_effect_that_cannot_make_its_image_fails_without_a_panic() {
        let mut canvas = PresetEffect::new(sharex_core::image_effects::effect_def("Canvas").unwrap());
        canvas.set_margins("Margin", sharex_core::image_effects::Margins::all(1_000_000));
        assert_eq!(apply_effect(&canvas, RgbaImage::new(4, 4)), None);
    }

    #[test]
    fn a_preset_runs_only_its_enabled_effects() {
        let mut preset = ImageEffectPreset::default();
        let mut invert = PresetEffect::new(sharex_core::image_effects::effect_def("Inverse").unwrap());
        invert.set_enabled(false);
        preset.effects.push(invert);
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        assert_eq!(apply_preset(&preset, &image), Some(image));
    }
}
