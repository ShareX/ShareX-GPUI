//! Applying adjustments to pixels (`Imaging/Adjustments.cs`: `Adjustments`). The settings themselves
//! (`AdjustmentKind`, `AdjustmentSettings`) are in [`crate::adjustment`], which adjustment layers and smart filters
//! store.
//!
//! Every adjustment but HDR Toning is a function of one straight colour in 0..1 ([`PixelFunction`]), built once from
//! the settings ([`create_function`]) and run over an area with [`apply_function`], blended by an optional weight
//! (masks, selections, opacity). The maths is the C# maths in single precision, in the same order.

use tiny_skia::Pixmap;

use crate::adjustment::{AdjustmentKind, AdjustmentSettings};
use crate::color::{self, Color};
use crate::geometry::{Point, RectI};
use crate::imaging::color_math::{self as cm, clamp, max_nan, min_nan};
use crate::imaging::{color_match, flood_fill, hdr_toning, par_chunks_mut_with_work};
use crate::resources::{FOREGROUND_TO_BACKGROUND, GradientDefinition};

/// A colour function (`Adjustments.PixelFunction`): straight red, green and blue in, adjusted ones out.
pub type PixelFunction = Box<dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Send + Sync>;

/// A weight from 0 to 1 for a bitmap pixel (`Func<int, int, float>`): masks, selections and opacity.
pub type Weight<'a> = &'a (dyn Fn(i32, i32) -> f32 + Sync);

/// `Adjustments.Apply(settings, ...)`: an adjustment applied to an area of the pixmap, blended with the original by the
/// weight. HDR Toning works on the whole area at once; every other kind pixel by pixel.
pub fn apply(settings: &AdjustmentSettings, pixmap: &mut Pixmap, area: RectI, weight: Option<Weight>) {
    if settings.kind == AdjustmentKind::HdrToning {
        let area = RectI::intersection(area, RectI::new(0, 0, pixmap.width() as i32, pixmap.height() as i32));
        // C# goes on for an inverted area (`SKRectI.IsEmpty` is only the zero rectangle) and throws allocating a
        // negative size; nothing is the safe answer.
        if area.width() > 0 && area.height() > 0 {
            hdr_toning::apply(settings, pixmap, area, weight);
        }
        return;
    }
    apply_function(&create_function(settings), pixmap, area, weight);
}

/// `Adjustments.Apply(function, ...)`: a colour function run over an area of the pixmap. Transparent pixels and
/// pixels of weight 0 or less are left alone; a weight below 1 mixes the result with the original colour.
pub fn apply_function(function: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync), pixmap: &mut Pixmap, area: RectI, weight: Option<Weight>) {
    let width = pixmap.width() as i32;
    let area = RectI::intersection(area, RectI::new(0, 0, width, pixmap.height() as i32));
    // An inverted area does nothing, as the C# loops over it do.
    if area.width() <= 0 || area.height() <= 0 {
        return;
    }
    let stride = width as usize * 4;
    let rows = &mut pixmap.data_mut()[area.top as usize * stride..area.bottom as usize * stride];
    let per_chunk = rows_per_chunk(area.height());
    let work = area.width() as usize * area.height() as usize;
    par_chunks_mut_with_work(rows, stride * per_chunk, work, |start, chunk| {
        for (k, row) in chunk.chunks_exact_mut(stride).enumerate() {
            let y = area.top + (start / stride + k) as i32;
            for x in area.left..area.right {
                let px = &mut row[x as usize * 4..x as usize * 4 + 4];
                let p = color::load(px);
                if p >> 24 == 0 {
                    continue;
                }
                let w = weight.map_or(1.0, |f| f(x, y));
                if w <= 0.0 {
                    continue;
                }
                let (r0, g0, b0, a) = cm::unpack(p);
                let (mut r, mut g, mut b) = function(r0, g0, b0);
                if w < 1.0 {
                    r = r0 + (r - r0) * w;
                    g = g0 + (g - g0) * w;
                    b = b0 + (b - b0) * w;
                }
                color::store(px, cm::pack_unpremul(r, g, b, a));
            }
        }
    });
}

/// Rows handed to a worker at a time: enough work to be worth a thread, enough chunks to share out.
pub(crate) fn rows_per_chunk(height: i32) -> usize {
    (height as usize / 64).max(1)
}

/// `Adjustments.CreateFunction`: the colour function of an adjustment's settings. HDR Toning has none (it works on
/// whole areas), and neither has Color Lookup without a table; both return the identity, as in C#.
pub fn create_function(s: &AdjustmentSettings) -> PixelFunction {
    use AdjustmentKind as K;
    match s.kind {
        K::BrightnessContrast => {
            let brightness = s.get("brightness", 0.0) / 150.0;
            let contrast = s.get("contrast", 0.0) / 100.0;
            let legacy = s.get("legacy", 0.0) > 0.0;
            let mut lut = [0f32; 256];
            for (i, out) in lut.iter_mut().enumerate() {
                let mut v = i as f32 / 255.0;
                if legacy {
                    v += brightness * 0.5;
                } else {
                    // Brightness bends the midtones like a gamma curve so that highlights are not clipped.
                    v = if brightness >= 0.0 { 1.0 - (1.0 - v).powf(1.0 + brightness * 1.5) } else { v.powf(1.0 - brightness * 1.5) };
                }
                let factor = if contrast >= 0.0 { 1.0 / max_nan(0.01, 1.0 - contrast * 0.99) } else { 1.0 + contrast };
                v = (v - 0.5) * factor + 0.5;
                *out = clamp(v, 0.0, 1.0);
            }
            lut_function(lut, lut, lut)
        }
        K::Levels => {
            let master = levels_lut(s, "rgb");
            let rl = chain(&levels_lut(s, "r"), &master);
            let gl = chain(&levels_lut(s, "g"), &master);
            let bl = chain(&levels_lut(s, "b"), &master);
            lut_function(rl, gl, bl)
        }
        K::Curves => {
            let master = curve_lut(s.curves[0].as_deref());
            lut_function(
                chain(&master, &curve_lut(s.curves[1].as_deref())),
                chain(&master, &curve_lut(s.curves[2].as_deref())),
                chain(&master, &curve_lut(s.curves[3].as_deref())),
            )
        }
        K::Exposure => {
            let exposure = 2f32.powf(s.get("exposure", 0.0));
            let offset = s.get("offset", 0.0);
            let gamma = max_nan(0.01, s.get("gamma", 1.0));
            let mut lut = [0f32; 256];
            for (i, out) in lut.iter_mut().enumerate() {
                let mut linear = (i as f32 / 255.0).powf(2.2);
                linear = linear * exposure + offset;
                let v = max_nan(0.0, linear).powf(1.0 / 2.2);
                *out = clamp(clamp(v, 0.0, 1.0).powf(1.0 / gamma), 0.0, 1.0);
            }
            lut_function(lut, lut, lut)
        }
        K::Vibrance => {
            let vibrance = s.get("vibrance", 0.0) / 100.0;
            let saturation = s.get("saturation", 0.0) / 100.0;
            Box::new(move |r, g, b| {
                let max = max_nan(r, max_nan(g, b));
                let min = min_nan(r, min_nan(g, b));
                let sat = max - min;
                let l = cm::luminance(r, g, b);
                // Vibrance boosts less saturated colors more and protects skin-like hues.
                let skin = if r > g && g > b { 0.5 } else { 1.0 };
                let amount = 1.0 + vibrance * (1.0 - sat) * skin + saturation;
                (l + (r - l) * amount, l + (g - l) * amount, l + (b - l) * amount)
            })
        }
        K::HueSaturation => {
            let hue = s.get("hue", 0.0);
            let saturation = s.get("saturation", 0.0) / 100.0;
            let lightness = s.get("lightness", 0.0) / 100.0;
            let colorize = s.get("colorize", 0.0) > 0.0;
            Box::new(move |r, g, b| {
                if !colorize {
                    return shift_hsl(r, g, b, hue, saturation, lightness);
                }
                let (_, _, l) = cm::rgb_to_hsl(r, g, b);
                cm::hsl_to_rgb(if hue < 0.0 { hue + 360.0 } else { hue }, clamp(0.25 + saturation * 0.75, 0.0, 1.0), shift_lightness(l, lightness))
            })
        }
        K::ColorBalance => {
            let get3 = |range: &str| ["cr", "mg", "yb"].map(|c| s.get(&format!("{range}.{c}"), 0.0) / 100.0);
            let (shadows, mid, high) = (get3("shadows"), get3("midtones"), get3("highlights"));
            let preserve = s.get("preserve", 1.0) > 0.0;
            Box::new(move |r, g, b| {
                let l = cm::luminance(r, g, b);
                let ws = clamp(1.0 - l * 3.0, 0.0, 1.0);
                let wh = clamp((l - 0.66) * 3.0, 0.0, 1.0);
                let wm = 1.0 - ws - wh;
                let d = |i: usize| (shadows[i] * ws + mid[i] * wm + high[i] * wh) * 0.4;
                let (mut r, mut g, mut b) = (clamp(r + d(0), 0.0, 1.0), clamp(g + d(1), 0.0, 1.0), clamp(b + d(2), 0.0, 1.0));
                if preserve {
                    let d = l - cm::luminance(r, g, b);
                    r += d;
                    g += d;
                    b += d;
                }
                (r, g, b)
            })
        }
        K::BlackAndWhite => {
            let weights = [
                s.get("reds", 40.0),
                s.get("yellows", 60.0),
                s.get("greens", 40.0),
                s.get("cyans", 60.0),
                s.get("blues", 20.0),
                s.get("magentas", 80.0),
            ];
            let tint = s.get("tint", 0.0) > 0.0;
            let [tr, tg, tb, _] = s.color.to_f32();
            let (th, ts, _) = cm::rgb_to_hsl(tr, tg, tb);
            Box::new(move |r, g, b| {
                let (h, sat, _) = cm::rgb_to_hsl(r, g, b);
                let min = min_nan(r, min_nan(g, b));
                let lum = cm::luminance(r, g, b);
                // Blend the two hue sectors adjacent to this pixel's hue.
                let sector = h / 60.0;
                let i0 = (sector.floor() as i32) % 6;
                let i1 = (i0 + 1) % 6;
                let f = sector - sector.floor();
                let wv = (weights[i0 as usize] * (1.0 - f) + weights[i1 as usize] * f) / 100.0;
                let chroma = max_nan(r, max_nan(g, b)) - min;
                let mut gray = clamp(min + chroma * wv * 1.0 + (lum - min) * 0.0, 0.0, 1.0);
                if sat < 0.001 {
                    gray = lum;
                }
                if tint { cm::hsl_to_rgb(th, ts, gray) } else { (gray, gray, gray) }
            })
        }
        K::PhotoFilter => {
            let density = s.get("density", 25.0) / 100.0;
            let preserve = s.get("preserve", 1.0) > 0.0;
            let [cr, cg, cb, _] = s.color.to_f32();
            Box::new(move |r, g, b| {
                let l = cm::luminance(r, g, b);
                let f = |v: f32, c: f32| v + (v * c * 2.0 - v) * density * 0.5 + (c - v) * density * 0.25;
                let (mut r, mut g, mut b) = (clamp(f(r, cr), 0.0, 1.0), clamp(f(g, cg), 0.0, 1.0), clamp(f(b, cb), 0.0, 1.0));
                if preserve {
                    let d = l - cm::luminance(r, g, b);
                    r += d;
                    g += d;
                    b += d;
                }
                (r, g, b)
            })
        }
        K::ChannelMixer => {
            let mut m = [0f32; 12];
            for (i, key) in ["r.r", "r.g", "r.b", "r.c", "g.r", "g.g", "g.b", "g.c", "b.r", "b.g", "b.b", "b.c"].iter().enumerate() {
                m[i] = s.get(key, 0.0) / 100.0;
            }
            let mono = s.get("monochrome", 0.0) > 0.0;
            Box::new(move |r, g, b| {
                let nr = r * m[0] + g * m[1] + b * m[2] + m[3];
                if mono {
                    return (nr, nr, nr);
                }
                (nr, r * m[4] + g * m[5] + b * m[6] + m[7], r * m[8] + g * m[9] + b * m[10] + m[11])
            })
        }
        K::Invert => Box::new(|r, g, b| (1.0 - r, 1.0 - g, 1.0 - b)),
        K::Posterize => {
            // `(int)` of the float truncates (and saturates); `Math.Clamp` on ints.
            let levels = (s.get("levels", 4.0) as i32).clamp(2, 255);
            let n = (levels - 1) as f32;
            Box::new(move |r, g, b| ((r * n).round_ties_even() / n, (g * n).round_ties_even() / n, (b * n).round_ties_even() / n))
        }
        K::Threshold => {
            let level = s.get("level", 128.0) / 255.0;
            Box::new(move |r, g, b| {
                let v = if cm::luminance(r, g, b) >= level { 1.0 } else { 0.0 };
                (v, v, v)
            })
        }
        K::GradientMap => {
            let default = GradientDefinition::two_color(Color::BLACK, Color::WHITE, FOREGROUND_TO_BACKGROUND);
            let gradient = s.gradient.as_ref().unwrap_or(&default);
            let lut: Vec<[f32; 4]> = (0..256).map(|i| gradient.sample(i as f32 / 255.0).to_f32()).collect();
            Box::new(move |r, g, b| {
                let c = lut[((cm::luminance(r, g, b) * 255.0) as i32).clamp(0, 255) as usize];
                (c[0], c[1], c[2])
            })
        }
        K::SelectiveColor => {
            const GROUPS: [&str; 9] = ["reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks"];
            let mut cmyk = [[0f32; 4]; 9];
            for (i, group) in GROUPS.iter().enumerate() {
                for (c, channel) in ["c", "m", "y", "k"].iter().enumerate() {
                    cmyk[i][c] = s.get(&format!("{group}.{channel}"), 0.0) / 100.0;
                }
            }
            Box::new(move |r, g, b| {
                let max = max_nan(r, max_nan(g, b));
                let min = min_nan(r, min_nan(g, b));
                let chroma = max - min;
                let (h, _, l) = cm::rgb_to_hsl(r, g, b);
                let (mut dr, mut dg, mut db) = (0f32, 0f32, 0f32);
                let mut group = |index: usize, amount: f32| {
                    // As in C#, a NaN amount is not `<= 0` and goes through.
                    if amount <= 0.0 {
                        return;
                    }
                    let k = cmyk[index][3];
                    dr -= (cmyk[index][0] + k) * amount;
                    dg -= (cmyk[index][1] + k) * amount;
                    db -= (cmyk[index][2] + k) * amount;
                };
                // `(int)MathF.Round(h / 60f) % 6`; the hue is 0 to 360 (a NaN hue converts to 0).
                let hue_group = ((h / 60.0).round_ties_even() as i32) % 6;
                group(hue_group as usize, chroma);
                group(6, clamp((min - 0.5) * 2.0, 0.0, 1.0));
                group(7, 1.0 - (l - 0.5).abs() * 2.0 - chroma);
                group(8, clamp((0.5 - max) * 2.0, 0.0, 1.0));
                (clamp(r + dr, 0.0, 1.0), clamp(g + dg, 0.0, 1.0), clamp(b + db, 0.0, 1.0))
            })
        }
        K::Desaturate => Box::new(|r, g, b| {
            let l = cm::luminance(r, g, b);
            (l, l, l)
        }),
        K::ColorLookup => match s.lut.as_ref().and_then(|lut| lut.sampler()) {
            Some(sampler) => Box::new(move |r, g, b| sampler.sample(r, g, b)),
            None => identity(),
        },
        K::ReplaceColor => {
            let hue = s.get("hue", 0.0);
            let saturation = s.get("saturation", 0.0) / 100.0;
            let lightness = s.get("lightness", 0.0) / 100.0;
            let range = max_nan(1.0, s.get("fuzziness", 40.0));
            let samples = s.sample_colors.clone();
            let excluded = s.excluded_colors.clone();
            Box::new(move |r, g, b| {
                let coverage = replace_coverage(r, g, b, &samples, &excluded, range);
                if coverage <= 0.0 {
                    return (r, g, b);
                }
                let (sr, sg, sb) = shift_hsl(r, g, b, hue, saturation, lightness);
                (r + (sr - r) * coverage, g + (sg - g) * coverage, b + (sb - b) * coverage)
            })
        }
        K::MatchColor => color_match::create_function(s),
        K::HdrToning => identity(),
    }
}

fn identity() -> PixelFunction {
    Box::new(|r, g, b| (r, g, b))
}

/// `Adjustments.ShiftHsl`: a colour moved by a hue angle and by saturation and lightness amounts in -1..1.
pub fn shift_hsl(r: f32, g: f32, b: f32, hue: f32, saturation: f32, lightness: f32) -> (f32, f32, f32) {
    let (h, sat, l) = cm::rgb_to_hsl(r, g, b);
    let sat = if saturation >= 0.0 { sat + (1.0 - sat) * saturation * sat * 2.0 } else { sat * (1.0 + saturation) };
    cm::hsl_to_rgb(h + hue, clamp(sat, 0.0, 1.0), shift_lightness(l, lightness))
}

fn shift_lightness(l: f32, amount: f32) -> f32 {
    if amount >= 0.0 { l + (1.0 - l) * amount } else { l * (1.0 + amount) }
}

/// `Adjustments.ReplaceCoverage`: how strongly Replace Color affects a colour, 0..1.
pub fn replace_coverage(r: f32, g: f32, b: f32, samples: &[Color], excluded: &[Color], range: f32) -> f32 {
    let coverage = flood_fill::color_coverage(r, g, b, samples, range);
    if excluded.is_empty() { coverage } else { coverage * (1.0 - flood_fill::color_coverage(r, g, b, excluded, range)) }
}

/// The 0..255 index of a channel in a 256-entry table: `Math.Clamp((int)(v * 255 + 0.5f), 0, 255)`.
#[inline]
fn lut_index(v: f32) -> usize {
    ((v * 255.0 + 0.5) as i32).clamp(0, 255) as usize
}

fn lut_function(rl: [f32; 256], gl: [f32; 256], bl: [f32; 256]) -> PixelFunction {
    Box::new(move |r, g, b| (rl[lut_index(r)], gl[lut_index(g)], bl[lut_index(b)]))
}

/// `Chain`: `second` applied after `first`.
fn chain(first: &[f32; 256], second: &[f32; 256]) -> [f32; 256] {
    std::array::from_fn(|i| second[lut_index(first[i])])
}

/// `Adjustments.LevelsLut`: a channel's Levels as a 256-entry table (`rgb`, `r`, `g` or `b`).
pub fn levels_lut(s: &AdjustmentSettings, channel: &str) -> [f32; 256] {
    let in_black = s.get(&format!("{channel}.inBlack"), 0.0);
    let in_white = s.get(&format!("{channel}.inWhite"), 255.0);
    let gamma = max_nan(0.01, s.get(&format!("{channel}.gamma"), 1.0));
    let out_black = s.get(&format!("{channel}.outBlack"), 0.0);
    let out_white = s.get(&format!("{channel}.outWhite"), 255.0);
    std::array::from_fn(|i| {
        let v = clamp((i as f32 - in_black) / max_nan(1.0, in_white - in_black), 0.0, 1.0);
        let v = v.powf(1.0 / gamma);
        clamp((out_black + v * (out_white - out_black)) / 255.0, 0.0, 1.0)
    })
}

/// `Comparer<float>.Default`, which `OrderBy` uses: NaN before every number.
fn dotnet_cmp(a: f32, b: f32) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
    }
}

/// `Adjustments.CurveLut`: a 256-entry table through the curve's points (0..255 space) by monotone cubic
/// interpolation. Fewer than two points (or none) is the identity.
pub fn curve_lut(points: Option<&[Point]>) -> [f32; 256] {
    let points = match points {
        Some(p) if p.len() >= 2 => p,
        _ => return std::array::from_fn(|i| i as f32 / 255.0),
    };
    let mut p = points.to_vec();
    // `OrderBy` is a stable sort.
    p.sort_by(|a, b| dotnet_cmp(a.x, b.x));
    let n = p.len();
    let mut dx = vec![0f32; n - 1];
    let mut slope = vec![0f32; n - 1];
    let mut m = vec![0f32; n];
    for i in 0..n - 1 {
        dx[i] = max_nan(1e-3, p[i + 1].x - p[i].x);
        slope[i] = (p[i + 1].y - p[i].y) / dx[i];
    }
    m[0] = slope[0];
    m[n - 1] = slope[n - 2];
    for i in 1..n - 1 {
        m[i] = if slope[i - 1] * slope[i] <= 0.0 { 0.0 } else { (slope[i - 1] + slope[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if slope[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let (a, b) = (m[i] / slope[i], m[i + 1] / slope[i]);
        let h = a * a + b * b;
        if h > 9.0 {
            let t = 3.0 / h.sqrt();
            m[i] = t * a * slope[i];
            m[i + 1] = t * b * slope[i];
        }
    }
    std::array::from_fn(|x| {
        let xf = x as f32;
        let y = if xf <= p[0].x {
            p[0].y
        } else if xf >= p[n - 1].x {
            p[n - 1].y
        } else {
            let mut i = 0;
            while i < n - 2 && xf > p[i + 1].x {
                i += 1;
            }
            let h = dx[i];
            let t = (xf - p[i].x) / h;
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * p[i].y + (t3 - 2.0 * t2 + t) * h * m[i] + (-2.0 * t3 + 3.0 * t2) * p[i + 1].y + (t3 - t2) * h * m[i + 1]
        };
        clamp(y / 255.0, 0.0, 1.0)
    })
}

/// `Adjustments.Histogram`: 256-bin histograms of luminosity, red, green and blue, of the pixmap or an area of it.
/// Above a million pixels it samples every `step`th pixel each way.
pub fn histogram(pixmap: &Pixmap, area: Option<RectI>) -> [[i32; 256]; 4] {
    let mut result = [[0i32; 256]; 4];
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let r = RectI::intersection(area.unwrap_or(RectI::new(0, 0, w, h)), RectI::new(0, 0, w, h));
    if r.width() <= 0 || r.height() <= 0 {
        return result;
    }
    let step = (((r.width() as f64 * r.height() as f64 / 1_000_000.0).sqrt() as i32).max(1)) as usize;
    for y in (r.top..r.bottom).step_by(step) {
        for x in (r.left..r.right).step_by(step) {
            let i = (y * w + x) as usize * 4;
            let p = color::load(&pixmap.data()[i..i + 4]);
            if p >> 24 == 0 {
                continue;
            }
            let (cr, cg, cb, _) = cm::unpack(p);
            result[0][(cm::luminance(cr, cg, cb) * 255.0) as usize] += 1;
            result[1][(cr * 255.0) as usize] += 1;
            result[2][(cg * 255.0) as usize] += 1;
            result[3][(cb * 255.0) as usize] += 1;
        }
    }
    result
}

/// `Adjustments.AutoLevels`: Levels settings that clip `clip` of the darkest and brightest pixels, per channel or for
/// red, green and blue together (Auto Tone, Auto Contrast, Auto Color).
pub fn auto_levels(pixmap: &Pixmap, per_channel: bool, clip: f32) -> AdjustmentSettings {
    let mut settings = AdjustmentSettings::new(AdjustmentKind::Levels);
    let histogram = histogram(pixmap, None);
    let find = |h: &[i32; 256]| -> (f32, f32) {
        let total: i64 = h.iter().map(|&v| v as i64).sum();
        if total == 0 {
            return (0.0, 255.0);
        }
        // `(long)(total * clip)`: the long is multiplied as a float.
        let cutoff = (total as f32 * clip) as i64;
        let mut acc = 0i64;
        let mut lo = 0;
        while lo < 255 {
            acc += h[lo] as i64;
            if acc > cutoff {
                break;
            }
            lo += 1;
        }
        acc = 0;
        let mut hi = 255;
        while hi > 0 {
            acc += h[hi] as i64;
            if acc > cutoff {
                break;
            }
            hi -= 1;
        }
        if hi <= lo { (0.0, 255.0) } else { (lo as f32, hi as f32) }
    };
    if per_channel {
        for (i, channel) in ["r", "g", "b"].iter().enumerate() {
            let (lo, hi) = find(&histogram[i + 1]);
            settings.set(&format!("{channel}.inBlack"), lo);
            settings.set(&format!("{channel}.inWhite"), hi);
        }
    } else {
        let combined: [i32; 256] = std::array::from_fn(|i| histogram[1][i] + histogram[2][i] + histogram[3][i]);
        let (lo, hi) = find(&combined);
        settings.set("rgb.inBlack", lo);
        settings.set("rgb.inWhite", hi);
    }
    settings
}

/// `Adjustments.Equalize`: histogram equalization of the luminosity in an area, keeping the hue, blended by the
/// weight. The area is clipped to the pixmap (C# reads past it otherwise).
pub fn equalize(pixmap: &mut Pixmap, area: RectI, weight: Option<Weight>) {
    let histogram = histogram(pixmap, Some(area))[0];
    let total: i64 = histogram.iter().map(|&v| v as i64).sum();
    if total == 0 {
        return;
    }
    let mut cdf = [0f32; 256];
    let mut acc = 0i64;
    for (i, c) in cdf.iter_mut().enumerate() {
        acc += histogram[i] as i64;
        *c = acc as f32 / total as f32;
    }
    let width = pixmap.width() as i32;
    let area = RectI::intersection(area, RectI::new(0, 0, width, pixmap.height() as i32));
    let data = pixmap.data_mut();
    for y in area.top..area.bottom {
        for x in area.left..area.right {
            let i = (y * width + x) as usize * 4;
            let p = color::load(&data[i..i + 4]);
            if p >> 24 == 0 {
                continue;
            }
            let w = weight.map_or(1.0, |f| f(x, y));
            if w <= 0.0 {
                continue;
            }
            let (r, g, b, a) = cm::unpack(p);
            let l = cm::luminance(r, g, b);
            let target = cdf[((l * 255.0) as i32).clamp(0, 255) as usize];
            let d = (target - l) * w;
            color::store(&mut data[i..i + 4], cm::pack_unpremul(r + d, g + d, b + d, a));
        }
    }
}
