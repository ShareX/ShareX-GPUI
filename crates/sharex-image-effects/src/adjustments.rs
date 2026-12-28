//! The Adjustments effects (`ShareX.ImageEffectsLib/Adjustments`): color matrices from `SkiaColorMatrixManager`
//! and the per-pixel color changes of `SkiaImageHelpers`.

use image::RgbaImage;
use sharex_core::image_effects::PresetEffect;
use sharex_imaging::effects::skia;

// `SkiaColorMatrixManager`'s grayscale weights.
const RW: f32 = 0.212671;
const GW: f32 = 0.715160;
const BW: f32 = 0.072169;

/// An `ImageColorMatrix`: 5 x 5 in GDI+'s layout, a color as a row vector times the matrix, the last row the
/// translation.
type GdiMatrix = [[f32; 5]; 5];

/// `ImageColorMatrix.Apply`: drawn through `CreateFilter`, which hands Skia the transposed 4 x 5 matrix.
fn apply_matrix(image: &RgbaImage, m: &GdiMatrix) -> RgbaImage {
    let mut skia_matrix = [0.0f32; 20];
    for row in 0..4 {
        for col in 0..5 {
            skia_matrix[row * 5 + col] = m[col][row];
        }
    }
    skia::color_matrix(image, &skia_matrix)
}

fn diagonal_rgb(r: [f32; 3], g: [f32; 3], b: [f32; 3]) -> GdiMatrix {
    [[r[0], r[1], r[2], 0.0, 0.0], [g[0], g[1], g[2], 0.0, 0.0], [b[0], b[1], b[2], 0.0, 0.0], [0.0, 0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 0.0, 1.0]]
}

fn inverse() -> GdiMatrix {
    [[-1.0, 0.0, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0, 0.0], [1.0, 1.0, 1.0, 0.0, 1.0]]
}

fn alpha(value: f32, add: f32) -> GdiMatrix {
    [[1.0, 0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, value, 0.0], [0.0, 0.0, 0.0, add, 1.0]]
}

fn brightness(v: f32) -> GdiMatrix {
    [[1.0, 0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0, 0.0], [v, v, v, 0.0, 1.0]]
}

fn contrast(v: f32) -> GdiMatrix {
    diagonal_rgb([v, 0.0, 0.0], [0.0, v, 0.0], [0.0, 0.0, v])
}

fn black_white() -> GdiMatrix {
    let mut m = diagonal_rgb([1.5; 3], [1.5; 3], [1.5; 3]);
    m[4] = [-1.0, -1.0, -1.0, 0.0, 1.0];
    m
}

fn polaroid() -> GdiMatrix {
    let mut m = diagonal_rgb([1.438, -0.062, -0.062], [-0.122, 1.378, -0.122], [-0.016, -0.016, 1.483]);
    m[4] = [-0.03, 0.05, -0.02, 0.0, 1.0];
    m
}

fn grayscale(v: f32) -> GdiMatrix {
    diagonal_rgb([RW * v; 3], [GW * v; 3], [BW * v; 3])
}

fn sepia(v: f32) -> GdiMatrix {
    diagonal_rgb([0.393 * v, 0.349 * v, 0.272 * v], [0.769 * v, 0.686 * v, 0.534 * v], [0.189 * v, 0.168 * v, 0.131 * v])
}

fn hue(angle: f32) -> GdiMatrix {
    let a = angle * (std::f64::consts::PI / 180.0) as f32;
    let (c, s) = ((a as f64).cos() as f32, (a as f64).sin() as f32);
    diagonal_rgb(
        [(RW + (c * (1.0 - RW))) + (s * -RW), (RW + (c * -RW)) + (s * 0.143), (RW + (c * -RW)) + (s * -(1.0 - RW))],
        [(GW + (c * -GW)) + (s * -GW), (GW + (c * (1.0 - GW))) + (s * 0.14), (GW + (c * -GW)) + (s * GW)],
        [(BW + (c * -BW)) + (s * (1.0 - BW)), (BW + (c * -BW)) + (s * -0.283), (BW + (c * (1.0 - BW))) + (s * BW)],
    )
}

fn saturation(v: f32) -> GdiMatrix {
    let i = 1.0 - v;
    diagonal_rgb([(i * RW) + v, i * RW, i * RW], [i * GW, (i * GW) + v, i * GW], [i * BW, i * BW, (i * BW) + v])
}

fn colorize(color: [u8; 3], v: f32) -> GdiMatrix {
    let [r, g, b] = color.map(|c| c as f32 / 255.0);
    let inv = 1.0 - v;
    diagonal_rgb(
        [inv + (v * r * RW), v * g * RW, v * b * RW],
        [v * r * GW, inv + (v * g * GW), v * b * GW],
        [v * r * BW, v * g * BW, inv + (v * b * BW)],
    )
}

/// `MatrixColor`'s matrix from its twenty values.
fn matrix_color(e: &PresetEffect) -> GdiMatrix {
    let f = |n: &str| e.float(n);
    [
        [f("Rr"), f("Gr"), f("Br"), f("Ar"), 0.0],
        [f("Rg"), f("Gg"), f("Bg"), f("Ag"), 0.0],
        [f("Rb"), f("Gb"), f("Bb"), f("Ab"), 0.0],
        [f("Ra"), f("Ga"), f("Ba"), f("Aa"), 0.0],
        [f("Ro"), f("Go"), f("Bo"), f("Ao"), 1.0],
    ]
}

/// `SkiaColorMatrixManager.ChangeGamma`: a lookup table on the color channels, the value clamped to 0.1..5.
fn change_gamma(image: &RgbaImage, value: f32) -> RgbaImage {
    let value = value.clamp(0.1, 5.0);
    let table: Vec<u8> = (0..256).map(|x| (255.0 * (x as f64 / 255.0).powf(1.0 / value as f64)).round_ties_even().clamp(0.0, 255.0) as u8).collect();
    let mut out = image.clone();
    for p in out.pixels_mut() {
        for c in 0..3 {
            p[c] = table[p[c] as usize];
        }
    }
    out
}

/// `SkiaImageHelpers.ReplaceColor`: every pixel equal to the source color (or, with a threshold, within that sum of
/// RGB differences of it) becomes the target color. The source is the first pixel with `auto_source`.
fn replace_color(image: &RgbaImage, source: [u8; 4], target: [u8; 4], auto_source: bool, threshold: i32) -> RgbaImage {
    let mut px = crate::filters::lock(image);
    let source = if auto_source { px.first().copied().unwrap_or(source) } else { source };
    for c in px.iter_mut() {
        let hit = if threshold == 0 {
            *c == source
        } else {
            // `ColorHelpers.ColorsAreClose`: the sum of the RGB differences, alpha left out.
            (0..3).map(|i| (c[i] as i32 - source[i] as i32).abs()).sum::<i32>() <= threshold
        };
        if hit {
            *c = target;
        }
    }
    crate::filters::unlock(image.width(), image.height(), px)
}

/// `ColorHelpers.PerceivedBrightness`.
fn perceived_brightness(c: [u8; 3]) -> i32 {
    let [r, g, b] = c.map(|v| v as f64);
    ((r * r * 0.299) + (g * g * 0.587) + (b * b * 0.114)).sqrt() as i32
}

/// `SkiaImageHelpers.SelectiveColor`: each pixel takes the color of the palette (light to dark in `palette_size`
/// steps, one per perceived brightness) nearest to its own perceived brightness, keeping its alpha.
fn selective_color(image: &RgbaImage, light: [u8; 3], dark: [u8; 3], palette_size: i32) -> RgbaImage {
    let size = palette_size.max(2);
    let mut palette: Vec<(i32, [u8; 3])> = Vec::new();
    for i in 0..size {
        let t = i as f32 / (size - 1) as f32;
        // `ColorHelpers.Lerp`, truncating each channel.
        let color = [0, 1, 2].map(|c| (light[c] as f32 + (dark[c] as f32 - light[c] as f32) * t) as i32 as u8);
        let key = perceived_brightness(color);
        if !palette.iter().any(|(k, _)| *k == key) {
            palette.push((key, color));
        }
    }
    // The color for each brightness, found once rather than for every pixel.
    let nearest: [[u8; 3]; 256] = std::array::from_fn(|b| {
        // `Aggregate` keeps the current entry only when it is strictly closer, so a tie goes to the later one.
        let mut best = palette[0];
        for &next in &palette[1..] {
            if (best.0 - b as i32).abs() >= (next.0 - b as i32).abs() {
                best = next;
            }
        }
        best.1
    });
    let mut px = crate::filters::lock(image);
    for c in px.iter_mut() {
        let b = perceived_brightness([c[0], c[1], c[2]]).clamp(0, 255) as usize;
        c[..3].copy_from_slice(&nearest[b]);
    }
    crate::filters::unlock(image.width(), image.height(), px)
}

/// The new image, or `None` when the C# effect returns null.
pub(crate) fn apply(effect: &PresetEffect, image: RgbaImage) -> Option<RgbaImage> {
    let m = match effect.type_name() {
        "Alpha" => alpha(effect.float("Value"), effect.float("Addition")),
        "BlackWhite" => black_white(),
        "Brightness" => brightness(effect.float("Value")),
        "Colorize" => {
            let c = effect.color("Color");
            colorize([c.r, c.g, c.b], effect.float("Value"))
        }
        "Contrast" => contrast(effect.float("Value")),
        "Grayscale" => grayscale(effect.float("Value")),
        "Hue" => hue(effect.float("Angle")),
        "Inverse" => inverse(),
        "MatrixColor" => matrix_color(effect),
        "Polaroid" => polaroid(),
        "Saturation" => saturation(effect.float("Value")),
        "Sepia" => sepia(effect.float("Value")),
        "Gamma" => return Some(change_gamma(&image, effect.float("Value"))),
        "ReplaceColor" => {
            let (s, t) = (effect.color("SourceColor"), effect.color("TargetColor"));
            let out = replace_color(&image, s.to_array(), t.to_array(), effect.bool("AutoSourceColor"), effect.int("Threshold"));
            return Some(out);
        }
        "SelectiveColor" => {
            let (l, d) = (effect.color("LightColor"), effect.color("DarkColor"));
            // `MathHelpers.Clamp(PaletteSize, 2, 100)` in `Apply`.
            let out = selective_color(&image, [l.r, l.g, l.b], [d.r, d.g, d.b], effect.int("PaletteSize").clamp(2, 100));
            return Some(out);
        }
        other => unreachable!("{other} is no adjustment"),
    };
    Some(apply_matrix(&image, &m))
}
