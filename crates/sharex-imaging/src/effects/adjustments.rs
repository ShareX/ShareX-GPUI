//! The Adjustments effects (`Core/ImageEffects/Adjustments`).

use super::helpers::*;
use super::skia::*;
use super::{effect, params, EffectCategory::*, EffectDefinition, Param, Values};
use image::RgbaImage;

const IDENTITY: [f32; 20] = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

pub(super) fn definitions() -> Vec<EffectDefinition> {
    vec![
        effect(
            "alpha",
            "Alpha",
            "Adjusts the alpha transparency.",
            "image-effect/droplet",
            Adjustments,
            params![Param::slider("amount", "Alpha", 0.0, 100.0, 100.0)],
            |s, v| {
                let a = v.f32("amount") / 100.0;
                color_matrix(s, &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, a, 0.0])
            },
        ),
        effect(
            "brightness",
            "Brightness",
            "Adjusts image brightness.",
            "app/sun",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 0.0)],
            |s, v| {
                let t = v.f32("amount") / 100.0;
                color_matrix(s, &[1.0, 0.0, 0.0, 0.0, t, 0.0, 1.0, 0.0, 0.0, t, 0.0, 0.0, 1.0, 0.0, t, 0.0, 0.0, 0.0, 1.0, 0.0])
            },
        ),
        effect(
            "color_matrix",
            "Color matrix",
            "Applies a color matrix transformation.",
            "app/grid",
            Adjustments,
            params![
                Param::number("rr", "Rr", -5.0, 5.0, 1.0, 0.1, 1),
                Param::number("rg", "Rg", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("rb", "Rb", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("ra", "Ra", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("ro", "Ro", -255.0, 255.0, 0.0, 1.0, 0),
                Param::number("gr", "Gr", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("gg", "Gg", -5.0, 5.0, 1.0, 0.1, 1),
                Param::number("gb", "Gb", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("ga", "Ga", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("go", "Go", -255.0, 255.0, 0.0, 1.0, 0),
                Param::number("br", "Br", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("bg", "Bg", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("bb", "Bb", -5.0, 5.0, 1.0, 0.1, 1),
                Param::number("ba", "Ba", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("bo", "Bo", -255.0, 255.0, 0.0, 1.0, 0),
                Param::number("ar", "Ar", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("ag", "Ag", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("ab", "Ab", -5.0, 5.0, 0.0, 0.1, 1),
                Param::number("aa", "Aa", -5.0, 5.0, 1.0, 0.1, 1),
                Param::number("ao", "Ao", -255.0, 255.0, 0.0, 1.0, 0),
            ],
            |s, v| {
                // The offsets go to Skia as they are, in 0..1 units (so 1 already adds a full 255).
                const KEYS: [&str; 20] =
                    ["rr", "rg", "rb", "ra", "ro", "gr", "gg", "gb", "ga", "go", "br", "bg", "bb", "ba", "bo", "ar", "ag", "ab", "aa", "ao"];
                let m: [f32; 20] = std::array::from_fn(|i| v.f32(KEYS[i]));
                color_matrix(s, &m)
            },
        ),
        effect(
            "contrast",
            "Contrast",
            "Adjusts image contrast.",
            "app/contrast",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 0.0)],
            |s, v| {
                let mut scale = (100.0 + v.f32("amount")) / 100.0;
                scale *= scale;
                let shift = 0.5 * (1.0 - scale);
                color_matrix(s, &[scale, 0.0, 0.0, 0.0, shift, 0.0, scale, 0.0, 0.0, shift, 0.0, 0.0, scale, 0.0, shift, 0.0, 0.0, 0.0, 1.0, 0.0])
            },
        ),
        effect(
            "cross_process",
            "Cross process",
            "Simulates film cross-processing with shifted colors and high contrast.",
            "app/camera",
            Adjustments,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 100.0)],
            |s, v| {
                let k = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
                if k <= 0.0 {
                    return s.clone();
                }
                const CROSS: [f32; 20] = [1.2, 0.1, -0.1, 0.0, 0.05, -0.1, 1.3, 0.0, 0.0, 0.02, -0.1, 0.0, 0.8, 0.0, 0.1, 0.0, 0.0, 0.0, 1.0, 0.0];
                color_matrix(s, &mix_with_identity(&CROSS, k))
            },
        ),
        effect(
            "gamma",
            "Gamma",
            "Adjusts the gamma level.",
            "image-effect/gauge",
            Adjustments,
            params![Param::slider("amount", "Amount", 0.1, 5.0, 1.0).ticks(0.1, false).format("{0:0.0}")],
            |s, v| {
                let amount = v.f32("amount");
                let table: [u8; 256] = std::array::from_fn(|i| {
                    let val = i as f32 / 255.0;
                    let corrected = (val as f64).powf(1.0 / amount as f64) as f32;
                    (corrected.clamp(0.0, 1.0) * 255.0) as u8
                });
                color_table(s, None, Some(&table), Some(&table), Some(&table))
            },
        ),
        effect(
            "grayscale",
            "Grayscale",
            "Converts the image to grayscale.",
            "image-effect/eclipse",
            Adjustments,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 100.0)],
            |s, v| {
                let strength = v.f32("strength");
                if strength >= 100.0 {
                    color_matrix(s, &GRAYSCALE)
                } else if strength <= 0.0 {
                    s.clone()
                } else {
                    let k = strength / 100.0;
                    let inv = 1.0 - k;
                    let (r, g, b) = (0.2126 * k, 0.7152 * k, 0.0722 * k);
                    color_matrix(s, &[r + inv, g, b, 0.0, 0.0, r, g + inv, b, 0.0, 0.0, r, g, b + inv, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0])
                }
            },
        ),
        effect(
            "hue",
            "Hue",
            "Adjusts the hue of the image.",
            "app/screen-color-picker",
            Adjustments,
            params![Param::slider("amount", "Amount", -180.0, 180.0, 0.0)],
            |s, v| {
                let radians = (v.f32("amount") as f64 * std::f64::consts::PI / 180.0) as f32;
                let c = (radians as f64).cos() as f32;
                let sn = (radians as f64).sin() as f32;
                color_matrix(
                    s,
                    &[
                        0.213 + c * 0.787 - sn * 0.213,
                        0.715 - c * 0.715 - sn * 0.715,
                        0.072 - c * 0.072 + sn * 0.928,
                        0.0,
                        0.0,
                        0.213 - c * 0.213 + sn * 0.143,
                        0.715 + c * 0.285 + sn * 0.140,
                        0.072 - c * 0.072 - sn * 0.283,
                        0.0,
                        0.0,
                        0.213 - c * 0.213 - sn * 0.787,
                        0.715 - c * 0.715 + sn * 0.715,
                        0.072 + c * 0.928 + sn * 0.072,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        1.0,
                        0.0,
                    ],
                )
            },
        ),
        effect(
            "invert",
            "Invert",
            "Inverts image colors.",
            "image-effect/invert",
            Adjustments,
            params![],
            |s, _| color_matrix(s, &[-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
        ),
        effect(
            "polaroid",
            "Polaroid",
            "Applies a Polaroid effect.",
            "app/camera",
            Adjustments,
            params![],
            |s, _| {
                color_matrix(
                    s,
                    &[1.438, -0.062, -0.062, 0.0, 0.0, -0.122, 1.378, -0.122, 0.0, 0.0, -0.016, -0.016, 1.483, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                )
            },
        ),
        effect(
            "saturation",
            "Saturation",
            "Adjusts the color saturation.",
            "image-effect/droplets",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 0.0)],
            |s, v| {
                let x = 1.0 + v.f32("amount") / 100.0;
                let inv = 1.0 - x;
                let (r, g, b) = (inv * 0.3086, inv * 0.6094, inv * 0.0820);
                color_matrix(s, &[r + x, g, b, 0.0, 0.0, r, g + x, b, 0.0, 0.0, r, g, b + x, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0])
            },
        ),
        effect(
            "sepia",
            "Sepia",
            "Applies a sepia tone effect.",
            "image-effect/coffee",
            Adjustments,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 100.0)],
            |s, v| {
                let k = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
                if k <= 0.0 {
                    return s.clone();
                }
                const SEPIA: [f32; 20] =
                    [0.393, 0.769, 0.189, 0.0, 0.0, 0.349, 0.686, 0.168, 0.0, 0.0, 0.272, 0.534, 0.131, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
                color_matrix(s, &mix_with_identity(&SEPIA, k))
            },
        ),
        effect(
            "black_and_white",
            "Black & White",
            "Converts the image to black and white.",
            "app/contrast",
            Adjustments,
            params![],
            |s, _| {
                pixel_op(s, |c| {
                    let lum = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
                    if lum > 127.0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
                })
            },
        ),
        effect(
            "channel_swap",
            "Channel swap",
            "Swaps color channels for creative color effects.",
            "image-effect/shuffle",
            Adjustments,
            params![Param::choice(
                "mode",
                "Swap mode",
                &["Red \u{2194} Green", "Red \u{2194} Blue", "Green \u{2194} Blue", "Rotate R\u{2192}G\u{2192}B", "Rotate B\u{2192}G\u{2192}R"],
                0
            )],
            |s, v| {
                let mode = v.choice("mode");
                pixel_op(s, move |[r, g, b, a]| match mode {
                    0 => [g, r, b, a],
                    1 => [b, g, r, a],
                    2 => [r, b, g, a],
                    3 => [b, r, g, a],
                    _ => [g, b, r, a],
                })
            },
        ),
        effect(
            "color_balance",
            "Color Balance",
            "Adjusts color balance in shadows, midtones, and highlights.",
            "app/sliders",
            Adjustments,
            params![
                Param::slider("shadow_cyan_red", "Shadows: Cyan-Red", -100.0, 100.0, 0.0),
                Param::slider("shadow_magenta_green", "Shadows: Magenta-Green", -100.0, 100.0, 0.0),
                Param::slider("shadow_yellow_blue", "Shadows: Yellow-Blue", -100.0, 100.0, 0.0),
                Param::slider("mid_cyan_red", "Midtones: Cyan-Red", -100.0, 100.0, 0.0),
                Param::slider("mid_magenta_green", "Midtones: Magenta-Green", -100.0, 100.0, 0.0),
                Param::slider("mid_yellow_blue", "Midtones: Yellow-Blue", -100.0, 100.0, 0.0),
                Param::slider("highlight_cyan_red", "Highlights: Cyan-Red", -100.0, 100.0, 0.0),
                Param::slider("highlight_magenta_green", "Highlights: Magenta-Green", -100.0, 100.0, 0.0),
                Param::slider("highlight_yellow_blue", "Highlights: Yellow-Blue", -100.0, 100.0, 0.0),
            ],
            color_balance,
        ),
        effect(
            "exposure",
            "Exposure",
            "Adjusts the exposure level.",
            "image-effect/aperture",
            Adjustments,
            params![Param::slider("amount", "Exposure", -100.0, 100.0, 0.0)],
            |s, v| {
                // The slider goes to 100 but the amount, in stops, is clamped to 10 (as in C#).
                let amount = v.f32("amount").clamp(-10.0, 10.0);
                if amount.abs() < 0.0001 {
                    return s.clone();
                }
                let gain = 2f32.powf(amount);
                pixel_op(s, |c| [to_byte(c[0] as f32 * gain), to_byte(c[1] as f32 * gain), to_byte(c[2] as f32 * gain), c[3]])
            },
        ),
        effect(
            "levels",
            "Levels",
            "Adjusts image color levels.",
            "image-effect/sliders-vertical",
            Adjustments,
            params![
                Param::int_slider("input_black", "Input black", 0, 255, 0),
                Param::int_slider("input_white", "Input white", 0, 255, 255),
                Param::slider("gamma", "Gamma", 0.1, 5.0, 1.0).ticks(0.1, false).format("{0:0.0}"),
                Param::int_slider("output_black", "Output black", 0, 255, 0),
                Param::int_slider("output_white", "Output white", 0, 255, 255),
            ],
            levels,
        ),
        effect(
            "posterize",
            "Posterize",
            "Reduces the number of colors to create a poster-like effect.",
            "app/layers",
            Adjustments,
            params![Param::int_slider("levels", "Levels", 2, 64, 8)],
            |s, v| {
                let scale = (v.int("levels").clamp(2, 64) - 1) as f32;
                let quantize = move |value: u8| {
                    let bucket = round_half_even(value as f32 * scale / 255.0);
                    to_byte(bucket * 255.0 / scale)
                };
                pixel_op(s, move |c| [quantize(c[0]), quantize(c[1]), quantize(c[2]), c[3]])
            },
        ),
        effect(
            "replace_color",
            "Replace Color",
            "Replaces a specific color.",
            "image-effect/replace",
            Adjustments,
            params![
                Param::color("target_color", "Target color", [255, 255, 255, 255]),
                Param::color("replace_color", "Replace color", [0, 0, 0, 255]),
                Param::slider("tolerance", "Tolerance", 0.0, 255.0, 40.0),
            ],
            |s, v| {
                // The slider is already in 0..255, and C# scales it by 2.55 again: kept.
                let tol = (v.f32("tolerance") * 2.55) as i32;
                let (target, replace) = (v.color("target_color"), v.color("replace_color"));
                pixel_op(s, move |c| {
                    let matches = (0..4).all(|i| (c[i] as i32 - target[i] as i32).abs() <= tol);
                    if matches { replace } else { c }
                })
            },
        ),
        effect(
            "shadows_highlights",
            "Shadows / Highlights",
            "Adjusts shadows and highlights.",
            "app/theme",
            Adjustments,
            params![
                Param::slider("shadows", "Shadows", -100.0, 100.0, 0.0),
                Param::slider("highlights", "Highlights", -100.0, 100.0, 0.0),
            ],
            |s, v| {
                let shadows = v.f32("shadows").clamp(-100.0, 100.0);
                let highlights = v.f32("highlights").clamp(-100.0, 100.0);
                if shadows.abs() < 0.0001 && highlights.abs() < 0.0001 {
                    return s.clone();
                }
                let (ss, hs) = (shadows / 100.0, highlights / 100.0);
                pixel_op(s, move |c| {
                    let luma = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0;
                    let shadow_weight = (1.0 - luma) * (1.0 - luma);
                    let highlight_weight = luma * luma;
                    let delta = (ss * shadow_weight - hs * highlight_weight) * 255.0;
                    [to_byte(c[0] as f32 + delta), to_byte(c[1] as f32 + delta), to_byte(c[2] as f32 + delta), c[3]]
                })
            },
        ),
        effect(
            "solarize",
            "Solarize",
            "Applies a solarize effect.",
            "app/sun",
            Adjustments,
            params![Param::int_slider("threshold", "Threshold", 0, 255, 128)],
            |s, v| {
                let threshold = v.int("threshold").clamp(0, 255);
                let f = move |c: u8| if c as i32 > threshold { 255 - c } else { c };
                pixel_op(s, move |c| [f(c[0]), f(c[1]), f(c[2]), c[3]])
            },
        ),
        effect(
            "split_toning",
            "Split Toning",
            "Tints shadows and highlights with different colors.",
            "app/blend",
            Adjustments,
            params![
                Param::color("shadow_tint", "Shadow Tint", [40, 50, 120, 255]),
                Param::color("highlight_tint", "Highlight Tint", [200, 170, 100, 255]),
                Param::slider("strength", "Strength", 0.0, 100.0, 30.0),
                Param::slider("balance", "Balance", -100.0, 100.0, 0.0),
            ],
            split_toning,
        ),
        effect(
            "temperature_tint",
            "Temperature / Tint",
            "Adjusts the color temperature and tint.",
            "image-effect/thermometer",
            Adjustments,
            params![
                Param::slider("temperature", "Temperature", -100.0, 100.0, 0.0),
                Param::slider("tint", "Tint", -100.0, 100.0, 0.0),
            ],
            |s, v| {
                let temperature = v.f32("temperature").clamp(-100.0, 100.0);
                let tint = v.f32("tint").clamp(-100.0, 100.0);
                if temperature.abs() < 0.0001 && tint.abs() < 0.0001 {
                    return s.clone();
                }
                let temp_delta = temperature / 100.0 * 64.0;
                let tint_delta = tint / 100.0 * 64.0;
                pixel_op(s, move |c| {
                    let r = c[0] as f32 + temp_delta - tint_delta * 0.25;
                    let g = c[1] as f32 + tint_delta;
                    let b = c[2] as f32 - temp_delta - tint_delta * 0.25;
                    [to_byte(r), to_byte(g), to_byte(b), c[3]]
                })
            },
        ),
        effect(
            "threshold",
            "Threshold",
            "Applies a contrast threshold.",
            "image-effect/binary",
            Adjustments,
            params![Param::int_slider("value", "Threshold", 0, 255, 128)],
            |s, v| {
                let threshold = v.int("value").clamp(0, 255);
                pixel_op(s, move |c| {
                    let luma = (c[0] as i32 * 77 + c[1] as i32 * 150 + c[2] as i32 * 29) >> 8;
                    let bw = if luma >= threshold { 255 } else { 0 };
                    [bw, bw, bw, c[3]]
                })
            },
        ),
        effect(
            "vibrance",
            "Vibrance",
            "Adjusts the color vibrance.",
            "app/sparkles",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 0.0)],
            |s, v| {
                let amount = v.f32("amount").clamp(-100.0, 100.0) / 100.0;
                if amount.abs() < 0.0001 {
                    return s.clone();
                }
                pixel_op(s, move |c| {
                    let (r, g, b) = (c[0] as f32, c[1] as f32, c[2] as f32);
                    let max = r.max(g.max(b));
                    let min = r.min(g.min(b));
                    let saturation = (max - min) / 255.0;
                    let gray = (r + g + b) / 3.0;
                    let factor = if amount >= 0.0 { 1.0 + amount * (1.0 - saturation) } else { 1.0 + amount };
                    [to_byte(gray + (r - gray) * factor), to_byte(gray + (g - gray) * factor), to_byte(gray + (b - gray) * factor), c[3]]
                })
            },
        ),
        effect(
            "auto_contrast",
            "Auto contrast",
            "Automatically adjusts the contrast.",
            "app/magic-wand",
            Adjustments,
            params![Param::slider("clip_percent", "Clip percent", 0.0, 20.0, 0.5).ticks(0.1, false).format("{0:0.0}")],
            auto_contrast,
        ),
        effect(
            "clarity",
            "Clarity",
            "Enhances midtone contrast for added depth and punch.",
            "app/eye",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 0.0)],
            clarity,
        ),
        effect(
            "colorize",
            "Colorize",
            "Colorizes the image.",
            "app/palette",
            Adjustments,
            params![Param::color("color", "Color", [255, 165, 0, 255]), Param::slider("strength", "Strength", 0.0, 100.0, 50.0)],
            colorize,
        ),
        effect(
            "dehaze",
            "Dehaze",
            "Removes or adds atmospheric haze.",
            "image-effect/sunset",
            Adjustments,
            params![Param::slider("amount", "Amount", -100.0, 100.0, 50.0)],
            dehaze,
        ),
        effect(
            "duotone_gradient_map",
            "Duotone / Gradient map",
            "Maps grayscale tones to a custom multi-color gradient.",
            "app/blend",
            Adjustments,
            params![
                Param::color("shadow_color", "Shadow color", [24, 28, 78, 255]),
                Param::color("midtone_color", "Midtone color", [182, 60, 132, 255]),
                Param::color("highlight_color", "Highlight color", [255, 224, 132, 255]),
                Param::slider("contrast", "Contrast", 50.0, 200.0, 110.0),
                Param::slider("gamma", "Gamma", 0.1, 5.0, 1.0).ticks(0.1, false).format("{0:0.0}"),
                Param::slider("blend", "Blend", 0.0, 100.0, 100.0),
            ],
            duotone_gradient_map,
        ),
        effect(
            "film_emulation",
            "Film emulation",
            "Applies cinematic analog film looks with grain and fade.",
            "app/film",
            Adjustments,
            params![
                Param::choice("preset", "Preset", &["Classic", "Warm", "Cool", "Faded", "Cross processed"], 0),
                Param::slider("tone_strength", "Tone strength", 0.0, 100.0, 65.0),
                Param::slider("grain_amount", "Grain amount", 0.0, 100.0, 12.0),
                Param::slider("fade_amount", "Fade amount", 0.0, 100.0, 10.0),
                Param::slider("contrast_amount", "Contrast amount", 50.0, 150.0, 110.0),
            ],
            film_emulation,
        ),
        effect(
            "lomo",
            "Lomo",
            "Applies a lomography look with high contrast, warm tones, and vignette.",
            "image-effect/aperture",
            Adjustments,
            params![Param::slider("strength", "Strength", 0.0, 100.0, 100.0)],
            lomo,
        ),
    ]
}

const GRAYSCALE: [f32; 20] =
    [0.2126, 0.7152, 0.0722, 0.0, 0.0, 0.2126, 0.7152, 0.0722, 0.0, 0.0, 0.2126, 0.7152, 0.0722, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// `identity[i] * (1 - s) + matrix[i] * s`.
fn mix_with_identity(matrix: &[f32; 20], s: f32) -> [f32; 20] {
    std::array::from_fn(|i| IDENTITY[i] * (1.0 - s) + matrix[i] * s)
}

/// `ApplyPixelOperation`. On a `Bgra8888` bitmap (what the editor and the C# reference hand to effects) it reads and
/// writes the raw pixels, which Skia keeps premultiplied: `op` sees premultiplied channels and its result is taken as
/// premultiplied. Opaque pixels are the same either way; half transparent ones differ for every non-linear `op`.
fn pixel_op(src: &RgbaImage, op: impl Fn(Px) -> Px + Sync) -> RgbaImage {
    map_pixels(src, |c| from_raw(op(to_raw(c))))
}

/// Whether raw pixels are straight on this thread (`helpers::straight_store`, which `map_pixels` carries to its
/// threads): then [`to_raw`] and [`from_raw`] keep the pixel as it is.
fn straight() -> bool {
    super::helpers::straight_store()
}

/// The raw (premultiplied) pixel Skia stores for a straight one (`SkPremultiplyARGBInline`, `SkMulDiv255Round`).
fn to_raw(c: Px) -> Px {
    if straight() {
        return c;
    }
    match c[3] {
        255 => c,
        0 => TRANSPARENT,
        a => {
            let m = |v: u8| {
                let p = v as u32 * a as u32 + 128;
                ((p + (p >> 8)) >> 8) as u8
            };
            [m(c[0]), m(c[1]), m(c[2]), a]
        }
    }
}

/// A raw pixel read back straight, as encoding the bitmap does; a color above its alpha saturates.
fn from_raw(p: Px) -> Px {
    if straight() {
        return p;
    }
    match p[3] {
        255 => p,
        0 => TRANSPARENT,
        a => {
            let u = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            [u(p[0]), u(p[1]), u(p[2]), a]
        }
    }
}

fn color_balance(s: &RgbaImage, v: &Values) -> RgbaImage {
    const KEYS: [&str; 9] = [
        "shadow_cyan_red",
        "shadow_magenta_green",
        "shadow_yellow_blue",
        "mid_cyan_red",
        "mid_magenta_green",
        "mid_yellow_blue",
        "highlight_cyan_red",
        "highlight_magenta_green",
        "highlight_yellow_blue",
    ];
    let raw: [f32; 9] = std::array::from_fn(|i| v.f32(KEYS[i]));
    if raw.iter().all(|x| x.abs() < 0.01) {
        return s.clone();
    }
    let [s_cr, s_mg, s_yb, m_cr, m_mg, m_yb, h_cr, h_mg, h_yb] = raw.map(|x| x / 100.0);
    pixel_op(s, move |c| {
        let (mut r, mut g, mut b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        let shadow_weight = (1.0 - lum * 4.0).clamp(0.0, 1.0);
        let highlight_weight = ((lum - 0.75) * 4.0).clamp(0.0, 1.0);
        let mid_weight = (1.0 - shadow_weight - highlight_weight).max(0.0);
        let r_shift = (s_cr * shadow_weight + m_cr * mid_weight + h_cr * highlight_weight) * 0.5;
        let g_shift = (s_mg * shadow_weight + m_mg * mid_weight + h_mg * highlight_weight) * 0.5;
        let b_shift = (s_yb * shadow_weight + m_yb * mid_weight + h_yb * highlight_weight) * 0.5;
        r = (r + r_shift).clamp(0.0, 1.0);
        g = (g + g_shift).clamp(0.0, 1.0);
        b = (b + b_shift).clamp(0.0, 1.0);
        [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]]
    })
}

fn levels(s: &RgbaImage, v: &Values) -> RgbaImage {
    let in_black = v.int("input_black").clamp(0, 255);
    let mut in_white = v.int("input_white").clamp(0, 255);
    let mut out_black = v.int("output_black").clamp(0, 255);
    let mut out_white = v.int("output_white").clamp(0, 255);
    let gamma = v.f32("gamma").clamp(0.1, 5.0);
    if in_white <= in_black {
        in_white = (in_black + 1).min(255);
    }
    if out_white < out_black {
        std::mem::swap(&mut out_black, &mut out_white);
    }
    if in_black == 0 && in_white == 255 && (gamma - 1.0).abs() < 0.0001 && out_black == 0 && out_white == 255 {
        return s.clone();
    }
    let in_range = (in_white - in_black) as f32;
    let out_range = (out_white - out_black) as f32;
    // The mapping depends only on the byte, so it is worked out once for each of the 256 values.
    let lut: [u8; 256] = std::array::from_fn(|value| {
        let normalized = ((value as i32 - in_black) as f32 / in_range).clamp(0.0, 1.0);
        to_byte(out_black as f32 + normalized.powf(gamma) * out_range)
    });
    pixel_op(s, move |c| [lut[c[0] as usize], lut[c[1] as usize], lut[c[2] as usize], c[3]])
}

fn split_toning(s: &RgbaImage, v: &Values) -> RgbaImage {
    let strength = v.f32("strength").clamp(0.0, 100.0) / 100.0;
    if strength < 0.001 {
        return s.clone();
    }
    let balance = v.f32("balance").clamp(-100.0, 100.0) / 200.0 + 0.5;
    let (st, ht) = (v.color("shadow_tint"), v.color("highlight_tint"));
    let (s_r, s_g, s_b) = (st[0] as f32 / 255.0, st[1] as f32 / 255.0, st[2] as f32 / 255.0);
    let (h_r, h_g, h_b) = (ht[0] as f32 / 255.0, ht[1] as f32 / 255.0, ht[2] as f32 / 255.0);
    // Its own SmoothStep: a zero range compares with the far edge.
    let smooth = |e0: f32, e1: f32, x: f32| {
        let range = e1 - e0;
        if range <= 0.0 {
            return if x >= e1 { 1.0 } else { 0.0 };
        }
        let t = ((x - e0) / range).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // Pegtop soft light.
    let soft_light = |base: f32, blend: f32| (1.0 - 2.0 * blend) * base * base + 2.0 * blend * base;
    pixel_op(s, move |c| {
        let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        let shadow_weight = 1.0 - smooth(0.0, balance, lum);
        let highlight_weight = smooth(balance, 1.0, lum);
        let tr = s_r * shadow_weight + h_r * highlight_weight;
        let tg = s_g * shadow_weight + h_g * highlight_weight;
        let tb = s_b * shadow_weight + h_b * highlight_weight;
        let r = lerp(r, soft_light(r, tr), strength);
        let g = lerp(g, soft_light(g, tg), strength);
        let b = lerp(b, soft_light(b, tb), strength);
        [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]]
    })
}

/// .NET `Math.Min` / `MathF.Min`: NaN when either value is NaN (Rust's `min` drops the NaN).
fn dn_min(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() { f32::NAN } else { a.min(b) }
}

/// .NET `Math.Max` / `MathF.Max`: NaN when either value is NaN.
fn dn_max(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() { f32::NAN } else { a.max(b) }
}

/// A raw pixel as Skia's float pipeline loads it, premultiplied: a premultiplied bitmap's bytes as they are, an
/// unpremultiplied one's ([`straight`]) multiplied by alpha in float (the pipeline's `premul` stage).
fn raw_f(c: Px) -> [f32; 4] {
    if straight() {
        let a = c[3] as f32 / 255.0;
        return [c[0] as f32 / 255.0 * a, c[1] as f32 / 255.0 * a, c[2] as f32 / 255.0 * a, a];
    }
    let p = to_raw(c);
    p.map(|v| v as f32 / 255.0)
}

/// Skia's store of a float premultiplied pixel, read back straight. Into an unpremultiplied bitmap the pipeline
/// divides by alpha first (`unpremul`) and stores the straight colour.
fn store_f(o: [f32; 4]) -> Px {
    if straight() {
        let a = o[3].clamp(0.0, 1.0);
        let scale = if a > 0.0 { 1.0 / a } else { 0.0 };
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        return [q(o[0] * scale), q(o[1] * scale), q(o[2] * scale), q(a)];
    }
    from_raw(o.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
}

fn auto_contrast(s: &RgbaImage, v: &Values) -> RgbaImage {
    let clip_percent = v.f32("clip_percent").clamp(0.0, 20.0);
    let src = Src::new(s);
    let total = src.px.len();
    let clip_count = round_half_even(total as f32 * (clip_percent / 100.0)) as i64;
    let mut hist = [[0i64; 256]; 3];
    for c in src.px {
        let c = skia_px(*c);
        hist[0][c[0] as usize] += 1;
        hist[1][c[1] as usize] += 1;
        hist[2][c[2] as usize] += 1;
    }
    let find_range = |h: &[i64; 256]| {
        let mut min = 0;
        let mut sum = 0;
        for (i, n) in h.iter().enumerate() {
            sum += n;
            if sum > clip_count {
                min = i as i32;
                break;
            }
        }
        let mut max = 255;
        sum = 0;
        for i in (0..256).rev() {
            sum += h[i];
            if sum > clip_count {
                max = i as i32;
                break;
            }
        }
        (min, max)
    };
    let ranges = [find_range(&hist[0]), find_range(&hist[1]), find_range(&hist[2])];
    if ranges.iter().all(|(min, max)| max <= min) {
        return s.clone();
    }
    let stretch = |value: u8, (min, max): (i32, i32)| -> u8 {
        if max <= min {
            return value;
        }
        let value = value as i32;
        if value <= min {
            return 0;
        }
        if value >= max {
            return 255;
        }
        round_half_even((value - min) as f32 * 255.0 / (max - min) as f32) as u8
    };
    map_pixels(s, |c| {
        let c = skia_px(c);
        [stretch(c[0], ranges[0]), stretch(c[1], ranges[1]), stretch(c[2], ranges[2]), c[3]]
    })
}

fn clarity(s: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("amount").clamp(-100.0, 100.0) / 100.0;
    if amount.abs() < 0.001 {
        return s.clone();
    }
    let radius = (s.width().max(s.height()) as f32 * 0.02).max(3.0);
    let blurred = blur(s, radius, radius);
    let (src, blur_px) = (Src::new(s), Src::new(&blurred));
    par_rows(src.w, src.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let c = skia_px(src.at(x, y));
            let b = skia_px(blur_px.at(x, y));
            let (sr, sg, sb) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let (br, bg, bb) = (b[0] as f32 / 255.0, b[1] as f32 / 255.0, b[2] as f32 / 255.0);
            let lum = 0.299 * sr + 0.587 * sg + 0.114 * sb;
            let diff = lum - 0.5;
            let midtone_mask = (-8.0 * diff * diff).exp();
            let strength = amount * midtone_mask * 1.5;
            let r = (sr + (sr - br) * strength).clamp(0.0, 1.0);
            let g = (sg + (sg - bg) * strength).clamp(0.0, 1.0);
            let b = (sb + (sb - bb) * strength).clamp(0.0, 1.0);
            *out = [to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0), c[3]];
        }
    })
}

fn colorize(s: &RgbaImage, v: &Values) -> RgbaImage {
    let mut strength = v.f32("strength");
    if strength <= 0.0 {
        return s.clone();
    }
    if strength > 100.0 {
        strength = 100.0;
    }
    let color = v.color("color");
    let tint = [color[0], color[1], color[2]].map(|c| c as f32 / 255.0 * (color[3] as f32 / 255.0));
    let tint_alpha = color[3] as f32 / 255.0;
    // The grayscale matrix, then `SKColorFilter.CreateBlendMode(color, Modulate)`, drawn alone at full strength, else
    // with the paint's alpha over the source.
    let paint_alpha = if strength >= 100.0 { 1.0 } else { (255.0 * (strength / 100.0)) as u8 as f32 / 255.0 };
    let over_source = strength < 100.0;
    map_pixels(s, move |c| {
        let d = raw_f(c);
        let a = d[3];
        let gray = if a > 0.0 { clamp01(0.2126 * (d[0] / a) + 0.7152 * (d[1] / a) + 0.0722 * (d[2] / a)) } else { 0.0 };
        let f = [tint[0] * gray * a, tint[1] * gray * a, tint[2] * gray * a, tint_alpha * a].map(|x| x * paint_alpha);
        if over_source {
            store_f(std::array::from_fn(|i| f[i] + d[i] * (1.0 - f[3])))
        } else {
            store_f(f)
        }
    })
}

fn dehaze(s: &RgbaImage, v: &Values) -> RgbaImage {
    let amount = v.f32("amount").clamp(-100.0, 100.0) / 100.0;
    if amount.abs() < 0.001 {
        return s.clone();
    }
    let src = Src::new(s);
    let count = src.px.len();
    let top_n = (count / 1000).max(1);
    let sum3 = |c: Px| c[0] as usize + c[1] as usize + c[2] as usize;
    // The brightness at index `count - top_n` of the sorted brightnesses, found from a histogram of r + g + b
    // (brightness is that sum / 3, which keeps the order).
    let mut hist = [0usize; 766];
    for c in src.px {
        hist[sum3(skia_px(*c))] += 1;
    }
    let k = count - top_n;
    let mut seen = 0;
    let mut threshold_sum = 765;
    for (sum, n) in hist.iter().enumerate() {
        seen += n;
        if seen > k {
            threshold_sum = sum;
            break;
        }
    }
    // Summed in f32 and in pixel order, as C# does (a large bright area runs past f32's exact integers).
    let (mut sum_r, mut sum_g, mut sum_b, mut atm_count) = (0f32, 0f32, 0f32, 0u32);
    for c in src.px {
        let c = skia_px(*c);
        if sum3(c) >= threshold_sum {
            sum_r += c[0] as f32;
            sum_g += c[1] as f32;
            sum_b += c[2] as f32;
            atm_count += 1;
        }
    }
    let (atm_r, atm_g, atm_b) =
        if atm_count > 0 { (sum_r / atm_count as f32, sum_g / atm_count as f32, sum_b / atm_count as f32) } else { (200.0, 200.0, 200.0) };
    map_pixels(s, move |c| {
        let c = skia_px(c);
        let (mut r, mut g, mut b) = (c[0] as f32, c[1] as f32, c[2] as f32);
        if amount > 0.0 {
            // 0 / 0 is NaN in a black channel of the atmosphere, and .NET's Min and Max keep it: such pixels go black.
            let dark = dn_min(r / atm_r, dn_min(g / atm_g, b / atm_b));
            let t = dn_max(1.0 - amount * dark, 0.1);
            r = (r - atm_r * (1.0 - t)) / t;
            g = (g - atm_g * (1.0 - t)) / t;
            b = (b - atm_b * (1.0 - t)) / t;
        } else {
            let haze = -amount;
            r += (atm_r - r) * haze;
            g += (atm_g - g) * haze;
            b += (atm_b - b) * haze;
        }
        [to_byte(r), to_byte(g), to_byte(b), c[3]]
    })
}

fn duotone_gradient_map(s: &RgbaImage, v: &Values) -> RgbaImage {
    let contrast = v.f32("contrast").clamp(50.0, 200.0) / 100.0;
    // The slider goes from 0.1 to 5, the effect clamps to 0.3..3 (as in C#).
    let gamma = v.f32("gamma").clamp(0.3, 3.0);
    let blend = v.f32("blend").clamp(0.0, 100.0) / 100.0;
    let (shadows, mids, highs) = (v.color("shadow_color"), v.color("midtone_color"), v.color("highlight_color"));
    let lerp_color = |a: Px, b: Px, t: f32| -> [u8; 3] { std::array::from_fn(|i| to_byte(lerp(a[i] as f32, b[i] as f32, t))) };
    map_pixels(s, move |c| {
        let c = skia_px(c);
        let mut lum = (0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / 255.0;
        lum = ((lum - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        lum = lum.powf(1.0 / gamma);
        let t = lum.clamp(0.0, 1.0);
        let mapped = if t <= 0.5 { lerp_color(shadows, mids, t * 2.0) } else { lerp_color(mids, highs, (t - 0.5) * 2.0) };
        let ch = |i: usize| to_byte(lerp(c[i] as f32, mapped[i] as f32, blend));
        [ch(0), ch(1), ch(2), c[3]]
    })
}

fn film_emulation(s: &RgbaImage, v: &Values) -> RgbaImage {
    const SEED: i32 = 1977;
    let preset = v.choice("preset");
    let tone = v.f32("tone_strength").clamp(0.0, 100.0) / 100.0;
    let grain = v.f32("grain_amount").clamp(0.0, 100.0) / 100.0;
    let fade = v.f32("fade_amount").clamp(0.0, 100.0) / 100.0;
    let contrast = v.f32("contrast_amount").clamp(50.0, 150.0) / 100.0;
    if tone <= 0.0 && grain <= 0.0 && fade <= 0.0 && (contrast - 1.0).abs() < 0.0001 {
        return s.clone();
    }
    let preset_fn = move |r: f32, g: f32, b: f32| -> (f32, f32, f32) {
        let (tr, tg, tb) = match preset {
            1 => (r * 1.10 + g * 0.015, g * 1.04, b * 0.88 + r * 0.01),
            2 => (r * 0.94 + b * 0.02, g * 1.01 + b * 0.01, b * 1.10 + g * 0.01),
            3 => {
                let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                (lerp(r, lum + 0.04, 0.22), lerp(g, lum + 0.03, 0.18), lerp(b, lum - 0.01, 0.26))
            }
            4 => (r.max(0.0001).powf(0.88) * 1.08, g.max(0.0001).powf(1.05) * 0.98, b.max(0.0001).powf(0.82) * 1.12),
            _ => (r * 1.05 + g * 0.02, g * 1.02 + r * 0.01, b * 0.94 + g * 0.02),
        };
        (clamp01(tr), clamp01(tg), clamp01(tb))
    };
    let src = Src::new(s);
    par_rows(src.w, src.h, |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let c = skia_px(src.at(x, y));
            let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let (tr, tg, tb) = preset_fn(r, g, b);
            let mut px = [lerp(r, tr, tone), lerp(g, tg, tone), lerp(b, tb, tone)];
            let fade_scale = 1.0 - fade * 0.35;
            let black_lift = fade * 0.06;
            for p in &mut px {
                *p = (*p - 0.5) * contrast + 0.5;
                *p = *p * fade_scale + black_lift;
            }
            if grain > 0.0 {
                let (xi, yi) = (x as i32, y as i32);
                let amp = grain * 0.10;
                px[0] += (hash01(xi, yi, SEED) * 2.0 - 1.0) * amp;
                px[1] += (hash01(xi, yi, SEED ^ 117) * 2.0 - 1.0) * amp;
                px[2] += (hash01(xi, yi, SEED ^ 911) * 2.0 - 1.0) * amp;
            }
            *out = [to_byte(clamp01(px[0]) * 255.0), to_byte(clamp01(px[1]) * 255.0), to_byte(clamp01(px[2]) * 255.0), c[3]];
        }
    })
}

fn lomo(s: &RgbaImage, v: &Values) -> RgbaImage {
    let k = (v.f32("strength") / 100.0).clamp(0.0, 1.0);
    if k <= 0.0 {
        return s.clone();
    }
    const LOMO: [f32; 20] = [1.3, 0.05, -0.05, 0.0, 0.02, -0.02, 1.1, -0.02, 0.0, 0.01, -0.05, 0.0, 0.9, 0.0, -0.02, 0.0, 0.0, 0.0, 1.0, 0.0];
    let colored = color_matrix(s, &mix_with_identity(&LOMO, k));
    // The vignette: a radial gradient from `SKColors.Transparent` (white at zero alpha) at half the radius to black at
    // `180 * strength` alpha at the corners, interpolated unpremultiplied (so it is grayish midway), drawn source-over
    // with a paint that isn't antialiased.
    let (w, h) = (s.width() as f32, s.height() as f32);
    let radius = diagonal_of(s) * 0.5;
    let colors = [[255, 255, 255, 0], [0, 0, 0, (180.0 * k) as u8]];
    let mut canvas = canvas_from_image(&colored);
    let shader = sharex_render::sk_shader::Shader::radial((w / 2.0, h / 2.0), radius, &colors, Some(&[0.5, 1.0]), sharex_render::sk_shader::TileMode::Clamp);
    if let Some(shader) = shader {
        canvas.fill_rect_shader(0.0, 0.0, w, h, &shader, sharex_render::sk_canvas::BlendMode::SrcOver, false);
    }
    from_canvas(&canvas)
}

#[cfg(test)]
mod tests {
    use super::super::test_util::run;
    use super::super::Value;
    use super::*;

    fn one(c: Px) -> RgbaImage {
        from_pixels(1, 1, vec![c])
    }

    fn sample() -> RgbaImage {
        RgbaImage::from_fn(9, 7, |x, y| image::Rgba([(x * 28) as u8, (y * 36) as u8, (200 - x * 15) as u8, if x == 8 { 128 } else { 255 }]))
    }

    #[test]
    fn every_adjustment_is_ported_once() {
        let ids: Vec<&str> = definitions().iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), 32);
        for d in definitions() {
            assert_eq!(d.category, Adjustments, "{}", d.id);
        }
    }

    #[test]
    fn every_effect_runs_at_its_defaults_and_keeps_the_size() {
        for d in definitions() {
            for src in [sample(), one([10, 200, 30, 255]), one([0, 0, 0, 0])] {
                let out = d.apply(&src, &d.defaults());
                assert_eq!(out.dimensions(), src.dimensions(), "{}", d.id);
            }
        }
    }

    #[test]
    fn effects_change_the_image_at_their_defaults_where_they_should() {
        let src = sample();
        let changes = [
            "auto_contrast",
            "black_and_white",
            "channel_swap",
            "colorize",
            "cross_process",
            "dehaze",
            "duotone_gradient_map",
            "film_emulation",
            "grayscale",
            "invert",
            "lomo",
            "polaroid",
            "posterize",
            "sepia",
            "solarize",
            "split_toning",
            "threshold",
        ];
        let keeps = [
            "alpha",
            "brightness",
            "clarity",
            "color_balance",
            "color_matrix",
            "contrast",
            "exposure",
            "levels",
            "saturation",
            "shadows_highlights",
            "temperature_tint",
            "vibrance",
        ];
        for id in changes {
            assert_ne!(run(id, &src, &[]), src, "{id} should change the image");
        }
        // As C#'s `source.Copy()` of a premultiplied bitmap hands it back.
        let held = premultiplied_round_trip(&src).unwrap_or_else(|| src.clone());
        for id in keeps {
            assert_eq!(run(id, &src, &[]), held, "{id} should keep the image at its defaults");
        }
    }

    #[test]
    fn exact_values() {
        assert_eq!(run("invert", &one([10, 20, 30, 255]), &[]).get_pixel(0, 0).0, [245, 235, 225, 255]);
        assert_eq!(run("threshold", &one([150, 140, 90, 255]), &[]).get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(run("threshold", &one([100, 100, 90, 255]), &[]).get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(run("solarize", &one([200, 128, 129, 255]), &[]).get_pixel(0, 0).0, [55, 128, 126, 255]);
        assert_eq!(run("posterize", &one([60, 200, 128, 255]), &[("levels", Value::Number(2.0))]).get_pixel(0, 0).0, [0, 255, 255, 255]);
        assert_eq!(run("exposure", &one([100, 50, 200, 255]), &[("amount", Value::Number(1.0))]).get_pixel(0, 0).0, [200, 100, 255, 255]);
        assert_eq!(run("channel_swap", &one([1, 2, 3, 255]), &[("mode", Value::Choice(3))]).get_pixel(0, 0).0, [3, 1, 2, 255]);
        // Gamma 2 on 128 at alpha 77, which reads back as 129 (premultiplied 39): (129 / 255)^(1/2) * 255 = 181.37,
        // truncated.
        assert_eq!(run("gamma", &one([128, 0, 255, 77]), &[("amount", Value::Number(2.0))]).get_pixel(0, 0).0, [181, 0, 255, 77]);
        let levels = run("levels", &one([100, 150, 200, 255]), &[("input_black", Value::Number(100.0)), ("input_white", Value::Number(200.0))]);
        assert_eq!(levels.get_pixel(0, 0).0, [0, 128, 255, 255]);
        let stretched = run("auto_contrast", &from_pixels(2, 1, vec![[50, 50, 50, 255], [150, 150, 150, 255]]), &[("clip_percent", Value::Number(0.0))]);
        assert_eq!(stretched.as_raw().as_slice(), &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn pixel_operations_see_premultiplied_channels() {
        // Raw 200 * 128 / 255 = 100 is under the threshold, so the half transparent pixel is not solarized (only
        // rounded through its premultiplied value).
        assert_eq!(run("solarize", &one([200, 200, 200, 128]), &[]).get_pixel(0, 0).0, [199, 199, 199, 128]);
        assert_eq!(run("solarize", &one([200, 200, 200, 255]), &[]).get_pixel(0, 0).0, [55, 55, 55, 255]);
        // Black & White writes opaque pixels.
        assert_eq!(run("black_and_white", &one([255, 255, 255, 100]), &[]).get_pixel(0, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn dehaze_of_a_black_atmosphere_goes_black_as_in_dotnet() {
        // A pure red image: the atmosphere's green and blue are 0, 0 / 0 is NaN and .NET's Min and Max keep it.
        let out = run("dehaze", &from_pixels(2, 2, vec![[200, 0, 0, 255]; 4]), &[]);
        assert!(out.pixels().all(|p| p.0 == [0, 0, 0, 255]));
        let black = run("dehaze", &from_pixels(2, 1, vec![[0, 0, 0, 255]; 2]), &[("amount", Value::Number(-50.0))]);
        assert!(black.pixels().all(|p| p.0 == [0, 0, 0, 255]));
    }

    #[test]
    fn hash01_is_in_unit_range_and_deterministic() {
        for (x, y) in [(0, 0), (5, 9), (-3, 1000)] {
            let h = hash01(x, y, 1977);
            assert!((0.0..=1.0).contains(&h));
            assert_eq!(h, hash01(x, y, 1977));
        }
        assert_ne!(hash01(1, 2, 1977), hash01(2, 1, 1977));
    }
}
