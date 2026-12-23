//! HDR Toning (`Imaging/HdrToning.cs`): separates tone from detail so the tonal range and the local contrast can be
//! changed on their own. Its default method smooths the log luminance with an edge-preserving guided filter on a
//! coarse grid.

use sharex_l10n::{Key, photo_editor as s};
use tiny_skia::Pixmap;

use crate::adjustment::{AdjustmentKind, AdjustmentSettings};
use crate::color;
use crate::geometry::{Point, RectI};
use crate::imaging::adjustments::{self, Weight, rows_per_chunk};
use crate::imaging::color_math::{self as cm, clamp, max_nan};
use crate::imaging::{par_chunks_mut, par_chunks_mut_with_work, par_map, store_columns};

/// HDR Toning's methods (`HdrMethod`), by their number in the settings (`method`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HdrMethod {
    LocalAdaptation,
    EqualizeHistogram,
    ExposureAndGamma,
    HighlightCompression,
}

impl HdrMethod {
    /// The method a settings value names: `(HdrMethod)(int)value`, anything unknown is Local Adaptation (the C#
    /// `switch` default).
    pub fn from_value(value: f32) -> HdrMethod {
        match value as i32 {
            1 => HdrMethod::EqualizeHistogram,
            2 => HdrMethod::ExposureAndGamma,
            3 => HdrMethod::HighlightCompression,
            _ => HdrMethod::LocalAdaptation,
        }
    }
}

/// Above this many pixels the tone is measured on a smaller grid (`MaxGridPixels`).
const MAX_GRID_PIXELS: f64 = 2_000_000.0;
/// Added to the luminance before its logarithm so black stays finite (`LuminanceFloor`).
const LUMINANCE_FLOOR: f32 = 1.0 / 1024.0;
const SHADOW_HIGHLIGHT_STOPS: f32 = 2.0;
const SHADOW_HIGHLIGHT_RANGE: f32 = 3.0;

/// A preset of the HDR Toning dialog (`HdrToning.Presets`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrPreset {
    pub name_key: Key,
    pub radius: f32,
    pub strength: f32,
    pub smooth_edges: bool,
    pub gamma: f32,
    pub exposure: f32,
    pub detail: f32,
    pub shadow: f32,
    pub highlight: f32,
    pub vibrance: f32,
    pub saturation: f32,
}

impl HdrPreset {
    pub fn name(&self) -> &'static str {
        sharex_l10n::tr(self.name_key)
    }
}

/// `HdrToning.Presets`, in the dialog's order.
pub const PRESETS: [HdrPreset; 6] = [
    HdrPreset { name_key: s::HdrToning_PresetDefault, radius: 300.0, strength: 0.52, smooth_edges: false, gamma: 1.0, exposure: 0.0, detail: 30.0, shadow: 0.0, highlight: 0.0, vibrance: 0.0, saturation: 20.0 },
    HdrPreset { name_key: s::HdrToning_PresetFlat, radius: 300.0, strength: 0.52, smooth_edges: true, gamma: 1.4, exposure: 0.0, detail: 0.0, shadow: 20.0, highlight: -20.0, vibrance: 0.0, saturation: 0.0 },
    HdrPreset { name_key: s::HdrToning_PresetMonochromatic, radius: 300.0, strength: 0.52, smooth_edges: false, gamma: 1.0, exposure: 0.0, detail: 30.0, shadow: 0.0, highlight: 0.0, vibrance: 0.0, saturation: -100.0 },
    HdrPreset { name_key: s::HdrToning_PresetPhotorealistic, radius: 300.0, strength: 0.8, smooth_edges: true, gamma: 1.1, exposure: 0.0, detail: 30.0, shadow: 10.0, highlight: -10.0, vibrance: 10.0, saturation: 10.0 },
    HdrPreset { name_key: s::HdrToning_PresetSaturated, radius: 300.0, strength: 0.52, smooth_edges: false, gamma: 1.0, exposure: 0.0, detail: 30.0, shadow: 0.0, highlight: 0.0, vibrance: 40.0, saturation: 40.0 },
    HdrPreset { name_key: s::HdrToning_PresetSurrealistic, radius: 40.0, strength: 2.0, smooth_edges: false, gamma: 1.0, exposure: 0.0, detail: 120.0, shadow: 30.0, highlight: -30.0, vibrance: 20.0, saturation: 40.0 },
];

/// `HdrToning.ApplyPreset`: sets a preset's sliders and resets the toning curve; the method is left as it is.
/// Panics on an index past the presets, as C# throws.
pub fn apply_preset(settings: &mut AdjustmentSettings, index: usize) {
    let p = PRESETS[index];
    settings.set("radius", p.radius);
    settings.set("strength", p.strength);
    settings.set("smoothEdges", if p.smooth_edges { 1.0 } else { 0.0 });
    settings.set("gamma", p.gamma);
    settings.set("exposure", p.exposure);
    settings.set("detail", p.detail);
    settings.set("shadow", p.shadow);
    settings.set("highlight", p.highlight);
    settings.set("vibrance", p.vibrance);
    settings.set("saturation", p.saturation);
    settings.curves[0] = Some(vec![Point::new(0.0, 0.0), Point::new(255.0, 255.0)]);
}

/// `HdrToning.Apply`: HDR Toning over an area (inside the pixmap), by its method.
pub fn apply(s: &AdjustmentSettings, pixmap: &mut Pixmap, area: RectI, weight: Option<Weight>) {
    match HdrMethod::from_value(s.get("method", 0.0)) {
        HdrMethod::EqualizeHistogram => adjustments::equalize(pixmap, area, weight),
        HdrMethod::ExposureAndGamma => {
            let mut exposure = AdjustmentSettings::new(AdjustmentKind::Exposure);
            exposure.set("exposure", s.get("globalExposure", 0.0));
            exposure.set("gamma", s.get("globalGamma", 1.0));
            adjustments::apply_function(&adjustments::create_function(&exposure), pixmap, area, weight);
        }
        HdrMethod::HighlightCompression => adjustments::apply_function(&compress_highlights, pixmap, area, weight),
        HdrMethod::LocalAdaptation => apply_local_adaptation(s, pixmap, area, weight),
    }
}

/// `CompressHighlights`: maps white to white while rolling the highlights off and lifting the midtones.
fn compress_highlights(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (lr, lg, lb) = (cm::to_linear(r), cm::to_linear(g), cm::to_linear(b));
    let luminance = linear_luminance(lr, lg, lb);
    if luminance <= 0.0 {
        return (r, g, b);
    }
    let scaled = luminance * 2.0;
    let ratio = scaled * (1.0 + scaled / 4.0) / (1.0 + scaled) / luminance;
    (cm::from_linear(lr * ratio), cm::from_linear(lg * ratio), cm::from_linear(lb * ratio))
}

fn linear_luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn log_luminance(r: f32, g: f32, b: f32) -> f32 {
    (linear_luminance(cm::to_linear(r), cm::to_linear(g), cm::to_linear(b)) + LUMINANCE_FLOOR).log2()
}

fn apply_local_adaptation(s: &AdjustmentSettings, pixmap: &mut Pixmap, area: RectI, weight: Option<Weight>) {
    let (width, height) = (area.width().max(0) as usize, area.height().max(0) as usize);
    let (left, top) = (area.left, area.top);
    let pw = pixmap.width() as usize;
    if width == 0 || height == 0 {
        return;
    }
    let mut log = vec![0f32; width * height];
    let mut sum = 0f64;
    let mut count = 0i64;
    for y in 0..height {
        for x in 0..width {
            let i = ((y + top as usize) * pw + x + left as usize) * 4;
            let p = color::load(&pixmap.data()[i..i + 4]);
            if p >> 24 == 0 {
                log[y * width + x] = f32::NAN;
                continue;
            }
            let (r, g, b, _) = cm::unpack(p);
            let value = log_luminance(r, g, b);
            log[y * width + x] = value;
            sum += value as f64;
            count += 1;
        }
    }
    if count == 0 {
        return;
    }
    let pivot = (sum / count as f64) as f32;
    // Transparent pixels take the average tone so they do not darken the tone of their neighbours.
    for v in &mut log {
        if v.is_nan() {
            *v = pivot;
        }
    }

    let strength = s.get("strength", 0.52);
    let epsilon = strength * strength * if s.get("smoothEdges", 0.0) > 0.0 { 1.0 } else { 16.0 };
    let grid = ToneGrid::new(&log, width, height, (s.get("radius", 300.0) as i32).max(1), epsilon);

    let gamma = max_nan(0.01, s.get("gamma", 1.0));
    let exposure = s.get("exposure", 0.0);
    let detail_gain = 1.0 + s.get("detail", 0.0) / 100.0;
    let shadow = s.get("shadow", 0.0) / 100.0 * SHADOW_HIGHLIGHT_STOPS;
    let highlight = s.get("highlight", 0.0) / 100.0 * SHADOW_HIGHLIGHT_STOPS;
    let curve = adjustments::curve_lut(s.curves[0].as_deref());
    let mut saturation = AdjustmentSettings::new(AdjustmentKind::Vibrance);
    saturation.set("vibrance", s.get("vibrance", 0.0));
    saturation.set("saturation", s.get("saturation", 0.0));
    let saturate = adjustments::create_function(&saturation);

    let stride = pw * 4;
    let rows = &mut pixmap.data_mut()[top as usize * stride..(top as usize + height) * stride];
    let per_chunk = rows_per_chunk(height as i32);
    par_chunks_mut_with_work(rows, stride * per_chunk, width * height, |start, chunk| {
        for (k, row) in chunk.chunks_exact_mut(stride).enumerate() {
            let y = start / stride + k;
            for x in 0..width {
                let px = &mut row[(x + left as usize) * 4..(x + left as usize) * 4 + 4];
                let p = color::load(px);
                if p >> 24 == 0 {
                    continue;
                }
                let w = weight.map_or(1.0, |f| f(x as i32 + left, y as i32 + top));
                if w <= 0.0 {
                    continue;
                }
                let (r0, g0, b0, alpha) = cm::unpack(p);
                let value = log[y * width + x];
                let tone = grid.smooth(x as i32, y as i32, value);
                let adjusted = pivot + (tone - pivot) / gamma + exposure
                    + shadow * clamp((pivot - tone) / SHADOW_HIGHLIGHT_RANGE, 0.0, 1.0)
                    + highlight * clamp((tone - pivot) / SHADOW_HIGHLIGHT_RANGE, 0.0, 1.0);
                let ratio = 2f32.powf(adjusted + (value - tone) * detail_gain - value);
                let r = cm::from_linear(cm::to_linear(r0) * ratio);
                let g = cm::from_linear(cm::to_linear(g0) * ratio);
                let b = cm::from_linear(cm::to_linear(b0) * ratio);
                // `curve[(int)(v * 255 + 0.5f)]`: the values are 0..1 here.
                let at = |v: f32| curve[((v * 255.0 + 0.5) as i32).clamp(0, 255) as usize];
                let (r, g, b) = saturate(at(r), at(g), at(b));
                color::store(px, cm::pack_unpremul(r0 + (r - r0) * w, g0 + (g - g0) * w, b0 + (b - b0) * w, alpha));
            }
        }
    });
}

/// Edge-preserving smoothing of the tone (a guided filter), stored as coefficients on a coarse grid (`ToneGrid`).
struct ToneGrid {
    scale: Vec<f32>,
    offset: Vec<f32>,
    width: usize,
    height: usize,
    step: usize,
}

impl ToneGrid {
    fn new(log: &[f32], width: usize, height: usize, radius: i32, epsilon: f32) -> ToneGrid {
        let step = ((width as f64 * height as f64 / MAX_GRID_PIXELS).sqrt().ceil() as i32).max(1) as usize;
        let mut grid = ToneGrid { scale: Vec::new(), offset: Vec::new(), width: width.div_ceil(step), height: height.div_ceil(step), step };
        let guide = grid.downsample(log, width, height);
        let grid_radius = (radius / step as i32).max(1) as usize;
        let mean = grid.box_blur(&guide, grid_radius);
        let squares: Vec<f32> = guide.iter().map(|g| g * g).collect();
        let mean_squares = grid.box_blur(&squares, grid_radius);
        let mut scale = vec![0f32; guide.len()];
        let mut offset = vec![0f32; guide.len()];
        for i in 0..guide.len() {
            let variance = max_nan(0.0, mean_squares[i] - mean[i] * mean[i]);
            scale[i] = variance / (variance + epsilon);
            offset[i] = mean[i] * (1.0 - scale[i]);
        }
        grid.scale = grid.box_blur(&scale, grid_radius);
        grid.offset = grid.box_blur(&offset, grid_radius);
        grid
    }

    /// The smoothed tone of an image pixel with the given value (`Smooth`).
    fn smooth(&self, x: i32, y: i32, value: f32) -> f32 {
        let step = self.step as f32;
        let gx = clamp((x as f32 + 0.5) / step - 0.5, 0.0, (self.width - 1) as f32);
        let gy = clamp((y as f32 + 0.5) / step - 0.5, 0.0, (self.height - 1) as f32);
        let (x0, y0) = (gx as usize, gy as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (gx - x0 as f32, gy - y0 as f32);
        let w = self.width;
        let interpolate = |grid: &[f32]| {
            let top = grid[y0 * w + x0] + (grid[y0 * w + x1] - grid[y0 * w + x0]) * fx;
            let bottom = grid[y1 * w + x0] + (grid[y1 * w + x1] - grid[y1 * w + x0]) * fx;
            top + (bottom - top) * fy
        };
        interpolate(&self.scale) * value + interpolate(&self.offset)
    }

    fn downsample(&self, source: &[f32], width: usize, height: usize) -> Vec<f32> {
        if self.step == 1 {
            return source.to_vec();
        }
        let mut result = vec![0f32; self.width * self.height];
        let mut counts = vec![0i32; result.len()];
        for y in 0..height {
            for x in 0..width {
                let cell = y / self.step * self.width + x / self.step;
                result[cell] += source[y * width + x];
                counts[cell] += 1;
            }
        }
        for (v, &c) in result.iter_mut().zip(&counts) {
            *v /= c as f32;
        }
        result
    }

    /// A box blur whose cost does not depend on the radius; the window shrinks at the edges (`Box`).
    fn box_blur(&self, source: &[f32], radius: usize) -> Vec<f32> {
        let (width, height) = (self.width, self.height);
        let mut rows = vec![0f32; source.len()];
        par_chunks_mut(&mut rows, width * (height / 64).max(1), |start, chunk| {
            for (k, row) in chunk.chunks_exact_mut(width).enumerate() {
                let y = start / width + k;
                box_line(&source[y * width..(y + 1) * width], 1, width, radius, |i, v| row[i] = v);
            }
        });
        let columns = par_map(width, height, |x| {
            let mut column = vec![0f32; height];
            box_line(&rows[x..], width, height, radius, |i, v| column[i] = v);
            column
        });
        let mut result = vec![0f32; source.len()];
        store_columns(&mut result, columns);
        result
    }
}

/// `BoxLine`: one row or column of the box blur, read from `source` every `stride` values. The running sum is a
/// double, as in C#.
fn box_line(source: &[f32], stride: usize, length: usize, radius: usize, mut write: impl FnMut(usize, f32)) {
    let mut sum = 0f64;
    let mut count = 0i32;
    for i in 0..=radius.min(length - 1) {
        sum += source[i * stride] as f64;
        count += 1;
    }
    for i in 0..length {
        write(i, (sum / count as f64) as f32);
        let entering = i + radius + 1;
        if entering < length {
            sum += source[entering * stride] as f64;
            count += 1;
        }
        if i >= radius {
            sum -= source[(i - radius) * stride] as f64;
            count -= 1;
        }
    }
}
