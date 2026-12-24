//! Colors derived from the user's accent color (`ShareX.Avalonia/Theming/AccentPalette.cs`).
//!
//! Text meets WCAG AA contrast whatever accent is picked: text on an accent fill reaches 4.5:1 and accent colored
//! text on a theme surface reaches 4.5:1. Accent colored indicators (borders, rings) on a theme surface reach 3:1.
//! Accent colored icons on a theme surface use the accent as picked.
//!
//! Every step matches the reference, including its rounding: .NET's `Math.Round` rounds halves to even, so this
//! module uses [`f64::round_ties_even`].

use crate::Rgba8;

/// Contrast of text with its background (WCAG AA).
pub const TEXT_CONTRAST: f64 = 4.5;
/// Contrast of borders, rings and other indicators with their background.
pub const NON_TEXT_CONTRAST: f64 = 3.0;
/// How much darker the end of the accent fill gradient is than its start.
pub const GRADIENT_DARKEN_AMOUNT: f64 = 0.10;

/// Text drawn on a dark accent fill.
pub const LIGHT_TEXT: Rgba8 = Rgba8::rgb(0xFFFFFF);
/// Text drawn on a light accent fill.
pub const DARK_TEXT: Rgba8 = Rgba8::rgb(0x111111);

const STEPS: u32 = 100;

/// The colors derived from one accent for one theme (`AccentPalette`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccentPalette {
    /// The user's accent color, made opaque.
    pub accent: Rgba8,
    /// Start of the accent fill. Equal to `accent` unless it had to be nudged so text on it is readable.
    pub fill_start: Rgba8,
    /// End of the accent fill gradient, slightly darker than `fill_start`.
    pub fill_end: Rgba8,
    /// Text and icon color for content drawn on the accent fill.
    pub on_fill: Rgba8,
    /// Accent color for text drawn on a theme surface (window, panel, menu, control backgrounds).
    pub text: Rgba8,
    /// Accent color for borders, rings and other indicators drawn on a theme surface.
    pub border: Rgba8,
    /// Lighter fill variants for hover and pressed states (`SystemAccentColorLight1..3`). Each keeps `on_fill`
    /// readable.
    pub fill_light: [Rgba8; 3],
    /// Darker fill variants (`SystemAccentColorDark1..3`). Each keeps `on_fill` readable.
    pub fill_dark: [Rgba8; 3],
}

impl AccentPalette {
    /// The palette of `accent` (alpha is ignored) on a theme whose backgrounds are `surfaces`. Returns `None` when
    /// `surfaces` is empty, where the reference throws.
    pub fn new(accent: Rgba8, surfaces: &[Rgba8]) -> Option<Self> {
        if surfaces.is_empty() {
            return None;
        }
        let accent = opaque(accent);
        let (fill_start, on_fill) = fill(accent);
        let fill_end = darken(fill_start, GRADIENT_DARKEN_AMOUNT);

        let readable = |c: Rgba8| contrast_ratio(on_fill, c) >= TEXT_CONTRAST;
        let toward = |target: Rgba8| [0.10, 0.20, 0.30].map(|amount| approach(fill_start, target, amount, readable));
        let fill_light = toward(Rgba8::WHITE);
        let fill_dark = toward(Rgba8::BLACK);

        let surfaces: Vec<Rgba8> = surfaces.iter().copied().map(opaque).collect();
        let average = surfaces.iter().map(|s| relative_luminance(*s)).sum::<f64>() / surfaces.len() as f64;
        let away = if average < 0.5 { Rgba8::WHITE } else { Rgba8::BLACK };
        let text = reach(accent, away, |c| meets_all(c, &surfaces, TEXT_CONTRAST));
        let border = reach(fill_start, away, |c| meets_all(c, &surfaces, NON_TEXT_CONTRAST));

        Some(Self { accent, fill_start, fill_end, on_fill, text, border, fill_light, fill_dark })
    }

    /// Accent color for icons drawn on a theme surface: the accent as picked, with no contrast adjustment, so icons
    /// match the user's color even when it is close to the background.
    pub fn icon(&self) -> Rgba8 {
        self.accent
    }
}

/// WCAG contrast ratio of two colors, 1 to 21. Alpha is ignored.
pub fn contrast_ratio(first: Rgba8, second: Rgba8) -> f64 {
    let a = relative_luminance(first);
    let b = relative_luminance(second);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever stands out more from `c` (`AccentPalette.GetHaloColor`). Alpha is ignored.
pub fn halo_color(c: Rgba8) -> Rgba8 {
    if contrast_ratio(c, Rgba8::BLACK) >= contrast_ratio(c, Rgba8::WHITE) { Rgba8::BLACK } else { Rgba8::WHITE }
}

/// WCAG relative luminance, 0 to 1, with the reference's 0.03928 linearization threshold.
pub fn relative_luminance(c: Rgba8) -> f64 {
    let linearize = |channel: u8| {
        let v = channel as f64 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linearize(c.r) + 0.7152 * linearize(c.g) + 0.0722 * linearize(c.b)
}

/// White or near-black text, whichever needs the smaller change to the accent to reach 4.5:1 against both gradient
/// stops. White text darkens the fill, dark text lightens it. Most accents need no change.
fn fill(accent: Rgba8) -> (Rgba8, Rgba8) {
    let (light_fill, light_steps) = nudge(accent, LIGHT_TEXT, Rgba8::BLACK);
    let (dark_fill, dark_steps) = nudge(accent, DARK_TEXT, Rgba8::WHITE);
    if light_steps != dark_steps {
        return if light_steps < dark_steps { (light_fill, LIGHT_TEXT) } else { (dark_fill, DARK_TEXT) };
    }
    if fill_contrast(LIGHT_TEXT, light_fill) >= fill_contrast(DARK_TEXT, dark_fill) { (light_fill, LIGHT_TEXT) } else { (dark_fill, DARK_TEXT) }
}

fn nudge(accent: Rgba8, text: Rgba8, target: Rgba8) -> (Rgba8, u32) {
    for step in 0..=STEPS {
        let fill = blend(accent, target, step as f64 / STEPS as f64);
        if fill_contrast(text, fill) >= TEXT_CONTRAST {
            return (fill, step);
        }
    }
    (target, STEPS + 1)
}

fn fill_contrast(text: Rgba8, fill_start: Rgba8) -> f64 {
    contrast_ratio(text, fill_start).min(contrast_ratio(text, darken(fill_start, GRADIENT_DARKEN_AMOUNT)))
}

/// The closest blend from `color` toward `target` that satisfies the condition.
fn reach(color: Rgba8, target: Rgba8, condition: impl Fn(Rgba8) -> bool) -> Rgba8 {
    (0..=STEPS).map(|step| blend(color, target, step as f64 / STEPS as f64)).find(|c| condition(*c)).unwrap_or(target)
}

/// The furthest blend from `color` toward `target`, up to `max_amount`, that still satisfies the condition.
fn approach(color: Rgba8, target: Rgba8, max_amount: f64, condition: impl Fn(Rgba8) -> bool) -> Rgba8 {
    let mut result = color;
    let max_step = (max_amount * STEPS as f64).round_ties_even() as u32;
    for step in 1..=max_step {
        let candidate = blend(color, target, step as f64 / STEPS as f64);
        if !condition(candidate) {
            break;
        }
        result = candidate;
    }
    result
}

fn meets_all(color: Rgba8, surfaces: &[Rgba8], ratio: f64) -> bool {
    surfaces.iter().all(|s| contrast_ratio(color, *s) >= ratio)
}

fn opaque(c: Rgba8) -> Rgba8 {
    c.with_alpha(0xFF)
}

/// `(byte)Math.Round(value)`.
fn to_byte(value: f64) -> u8 {
    value.round_ties_even().clamp(0.0, 255.0) as u8
}

fn darken(c: Rgba8, amount: f64) -> Rgba8 {
    let factor = (1.0 - amount).clamp(0.0, 1.0);
    let f = |v: u8| to_byte(v as f64 * factor);
    Rgba8 { r: f(c.r), g: f(c.g), b: f(c.b), a: 0xFF }
}

fn blend(from: Rgba8, to: Rgba8, amount: f64) -> Rgba8 {
    let f = |a: u8, b: u8| to_byte(a as f64 + (b as f64 - a as f64) * amount);
    Rgba8 { r: f(from.r, to.r), g: f(from.g, to.g), b: f(from.b, to.b), a: 0xFF }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(dark: bool) -> Vec<Rgba8> {
        crate::Palette::get(if dark { crate::ThemeKind::Dark } else { crate::ThemeKind::Light }).accent_surfaces().to_vec()
    }

    #[test]
    fn halo_stands_out_from_the_color() {
        assert_eq!(halo_color(Rgba8::rgb(0x0078D7)), Rgba8::BLACK);
        assert_eq!(halo_color(Rgba8::rgb(0x202020)), Rgba8::WHITE);
        assert!((contrast_ratio(Rgba8::BLACK, Rgba8::WHITE) - 21.0).abs() < 0.01);
    }

    /// The default accent gives the colors measured on the C# app (the values `Palette` held before it derived them).
    #[test]
    fn default_accent_matches_the_reference() {
        let accent = Rgba8::rgb(0x09AAFF);
        let dark = AccentPalette::new(accent, &surfaces(true)).unwrap();
        assert_eq!(dark.fill_start, accent);
        assert_eq!(dark.fill_end, Rgba8::rgb(0x0899E6));
        assert_eq!(dark.on_fill, DARK_TEXT);
        assert_eq!(dark.text, Rgba8::rgb(0x0EACFF));
        assert_eq!(dark.border, accent);
        assert_eq!(dark.icon(), accent);

        let light = AccentPalette::new(accent, &surfaces(false)).unwrap();
        assert_eq!(light.fill_start, accent);
        assert_eq!(light.on_fill, DARK_TEXT);
        assert_eq!(light.text, Rgba8::rgb(0x0670A8));
        assert_eq!(light.border, Rgba8::rgb(0x078DD4));
    }

    #[test]
    fn contrast_targets_hold_for_any_accent() {
        for dark in [true, false] {
            let s = surfaces(dark);
            for hex in [0x000000, 0xFFFFFF, 0xFFFF00, 0x7F7F7F, 0xFF0000, 0x00FF00, 0x0000FF, 0x2E2E2E, 0xF5F5F7, 0x1F6FEB, 0x0078D4] {
                let p = AccentPalette::new(Rgba8::rgb(hex), &s).unwrap();
                assert!(fill_contrast(p.on_fill, p.fill_start) >= TEXT_CONTRAST, "{hex:06X} fill");
                assert!(meets_all(p.text, &s, TEXT_CONTRAST), "{hex:06X} text");
                assert!(meets_all(p.border, &s, NON_TEXT_CONTRAST), "{hex:06X} border");
                for c in p.fill_light.iter().chain(&p.fill_dark) {
                    assert!(contrast_ratio(p.on_fill, *c) >= TEXT_CONTRAST, "{hex:06X} variant");
                }
            }
        }
    }

    #[test]
    fn alpha_is_ignored_and_surfaces_are_required() {
        let s = surfaces(true);
        let a = AccentPalette::new(Rgba8::argb(0x400078D4), &s).unwrap();
        assert_eq!(a, AccentPalette::new(Rgba8::rgb(0x0078D4), &s).unwrap());
        assert_eq!(a.accent.a, 0xFF);
        assert!(AccentPalette::new(Rgba8::rgb(0x0078D4), &[]).is_none());
    }

    /// The Windows default blue needs white text and darkens toward black only as far as that takes.
    #[test]
    fn windows_blue_takes_white_text() {
        let p = AccentPalette::new(Rgba8::rgb(0x0078D4), &surfaces(true)).unwrap();
        assert_eq!(p.on_fill, LIGHT_TEXT);
        assert_eq!(p.fill_start, Rgba8::rgb(0x0078D4));
        // Accent text on the dark surfaces moves toward white until it reaches 4.5:1.
        assert_ne!(p.text, p.accent);
        assert!(meets_all(p.text, &surfaces(true), TEXT_CONTRAST));
    }

    #[test]
    fn rounding_is_half_to_even() {
        // 0x55 * 0.9 = 76.5 rounds to 76 in .NET, not 77.
        assert_eq!(darken(Rgba8::rgb(0x555555), 0.10), Rgba8::rgb(0x4C4C4C));
        // 0xFF * 0.9 = 229.5 rounds to 230.
        assert_eq!(darken(Rgba8::rgb(0xFFFFFF), 0.10), Rgba8::rgb(0xE6E6E6));
        assert_eq!(blend(Rgba8::rgb(0x000000), Rgba8::rgb(0x010101), 0.5), Rgba8::rgb(0x000000));
        assert_eq!(blend(Rgba8::rgb(0x000000), Rgba8::rgb(0x030303), 0.5), Rgba8::rgb(0x020202));
    }

    #[test]
    fn the_halo_is_the_color_with_the_higher_contrast() {
        assert_eq!(halo_color(Rgba8::WHITE), Rgba8::BLACK);
        assert_eq!(halo_color(Rgba8::BLACK), Rgba8::WHITE);
        // Red is dark by its plain channel weights (0.21), but black still stands out more from it.
        assert_eq!(halo_color(Rgba8::rgb(0xFF0000)), Rgba8::BLACK);
    }

    #[test]
    fn luminance_and_contrast() {
        assert!((contrast_ratio(Rgba8::BLACK, Rgba8::WHITE) - 21.0).abs() < 1e-9);
        assert!((contrast_ratio(Rgba8::WHITE, Rgba8::WHITE) - 1.0).abs() < 1e-9);
        assert!((relative_luminance(Rgba8::WHITE) - 1.0).abs() < 1e-9);
    }
}
