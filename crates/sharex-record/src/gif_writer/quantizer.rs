//! Adaptive GIF palette for a whole recording (`AdaptiveGifQuantizer.cs` and `GifPaletteMapper.cs`).
//!
//! [`AdaptiveGifQuantizer::add_frame`] accumulates a 6-bit-per-channel color histogram over every
//! frame, keeps the exact colors while there are at most 256 of them, and tracks large flat UI
//! areas with a bounded frequency sketch. [`AdaptiveGifQuantizer::build`] turns that into one
//! palette (exact colors, else preserved flat colors plus Wu-style variance splits), and
//! [`GifPaletteMapper::quantize`] maps frames to it with Sierra Lite dithering, never dithering a
//! color the palette holds exactly.
//!
//! Screen recordings are always opaque (the writer forces alpha to 255, as `GifWriter.ReadFrame`
//! does), so the transparent palette slot of the C# quantizer is never needed and is not ported.

use anyhow::{Context, Result, bail};
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering as Atomic};

const COLOR_BITS: usize = 6;
const COLOR_SIDE: usize = 1 << COLOR_BITS;
const HIST_SIDE: usize = COLOR_SIDE + 1;
const HIST_LEN: usize = HIST_SIDE * HIST_SIDE * HIST_SIDE;
const MIN_FLAT_RUN: i64 = 8;
const MAX_FLAT_CANDIDATES: usize = 64;
const MAX_PRESERVED_COLORS: usize = 32;
const MAX_PALETTE: usize = 256;

#[inline]
fn hist_index(r: usize, g: usize, b: usize) -> usize {
    (r * HIST_SIDE + g) * HIST_SIDE + b
}

#[inline]
fn bucket(c: u32) -> usize {
    (c as usize >> (8 - COLOR_BITS)) + 1
}

/// A small open-addressed map from 24-bit RGB to a palette index. Holds at most 257 colors, so
/// 1024 slots keep probes short without a general-purpose hasher on the per-pixel path.
struct ColorTable {
    keys: Box<[u32; 1024]>,
    values: Box<[u8; 1024]>,
    len: usize,
}

impl ColorTable {
    const EMPTY: u32 = u32::MAX;

    fn new() -> Self {
        Self {
            keys: Box::new([Self::EMPTY; 1024]),
            values: Box::new([0; 1024]),
            len: 0,
        }
    }

    #[inline]
    fn slot(color: u32) -> usize {
        (color.wrapping_mul(2_654_435_761) >> 22) as usize
    }

    #[inline]
    fn get(&self, color: u32) -> Option<u8> {
        let mut slot = Self::slot(color);
        loop {
            let key = self.keys[slot];
            if key == color {
                return Some(self.values[slot]);
            }
            if key == Self::EMPTY {
                return None;
            }
            slot = (slot + 1) & 1023;
        }
    }

    /// Adds `color` unless present (`TryAdd`). Returns `true` when it was added.
    fn try_add(&mut self, color: u32, value: u8) -> bool {
        debug_assert!(self.len < 512);
        let mut slot = Self::slot(color);
        loop {
            let key = self.keys[slot];
            if key == color {
                return false;
            }
            if key == Self::EMPTY {
                self.keys[slot] = color;
                self.values[slot] = value;
                self.len += 1;
                return true;
            }
            slot = (slot + 1) & 1023;
        }
    }

    fn colors(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.iter().copied().filter(|&k| k != Self::EMPTY)
    }
}

struct FlatFrequency {
    color: u32,
    count: i64,
    error: i64,
}

#[derive(Clone, Copy, Default)]
struct ColorCube {
    r0: usize,
    r1: usize,
    g0: usize,
    g1: usize,
    b0: usize,
    b1: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Red,
    Green,
    Blue,
}

/// Split candidates ordered by gain (highest first), ties to the lower cube index.
struct Split {
    gain: f64,
    index: usize,
    first: ColorCube,
    second: ColorCube,
}

impl PartialEq for Split {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Split {}
impl PartialOrd for Split {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Split {
    fn cmp(&self, other: &Self) -> Ordering {
        self.gain
            .total_cmp(&other.gain)
            .then_with(|| other.index.cmp(&self.index))
    }
}

/// Builds one adaptive palette from every frame of a recording (`AdaptiveGifQuantizer`).
pub(crate) struct AdaptiveGifQuantizer {
    weights: Vec<i64>,
    red: Vec<i64>,
    green: Vec<i64>,
    blue: Vec<i64>,
    exact: Option<ColorTable>,
    flat: Vec<FlatFrequency>,
    flat_by_color: HashMap<u32, usize>,
    flat_heap: BinaryHeap<Reverse<(i64, usize)>>,
    opaque_pixels: i64,
    distinct: usize,
}

impl AdaptiveGifQuantizer {
    pub(crate) fn new() -> Self {
        Self {
            weights: vec![0; HIST_LEN],
            red: vec![0; HIST_LEN],
            green: vec![0; HIST_LEN],
            blue: vec![0; HIST_LEN],
            exact: Some(ColorTable::new()),
            flat: Vec::with_capacity(MAX_FLAT_CANDIDATES),
            flat_by_color: HashMap::with_capacity(MAX_FLAT_CANDIDATES * 2),
            flat_heap: BinaryHeap::with_capacity(MAX_FLAT_CANDIDATES * 2),
            opaque_pixels: 0,
            distinct: 0,
        }
    }

    /// Adds one tightly packed, opaque BGRA frame to the histogram (`ColorMoments.AddPixels`).
    /// The writer always passes a whole frame of its own size, so a mismatch is a bug and an error.
    pub(crate) fn add_frame(&mut self, bgra: &[u8], width: usize, height: usize) -> Result<()> {
        let pixels = frame_pixels(bgra, width, height)?;
        let mut previous_color = u32::MAX;
        for y in 0..height {
            let row = &pixels[y * width..(y + 1) * width];
            let mut run_color = u32::MAX;
            let mut run_length: i64 = 0;
            for p in row {
                let (b, g, r) = (p[0] as u32, p[1] as u32, p[2] as u32);
                let color = (r << 16) | (g << 8) | b;
                if color == run_color {
                    run_length += 1;
                } else {
                    if run_length >= MIN_FLAT_RUN {
                        self.add_flat_run(run_color, run_length);
                    }
                    run_color = color;
                    run_length = 1;
                }
                if color != previous_color
                    && let Some(exact) = &mut self.exact
                {
                    exact.try_add(color, 0);
                    if exact.len > MAX_PALETTE {
                        self.exact = None;
                    }
                    previous_color = color;
                }
                let index = hist_index(bucket(r), bucket(g), bucket(b));
                if self.weights[index] == 0 {
                    self.distinct += 1;
                }
                self.weights[index] += 1;
                self.red[index] += r as i64;
                self.green[index] += g as i64;
                self.blue[index] += b as i64;
            }
            if run_length >= MIN_FLAT_RUN {
                self.add_flat_run(run_color, run_length);
            }
        }
        self.opaque_pixels = self
            .opaque_pixels
            .saturating_add((width as i64).saturating_mul(height as i64));
        Ok(())
    }

    fn add_flat_run(&mut self, color: u32, length: i64) {
        if let Some(&slot) = self.flat_by_color.get(&color) {
            self.flat[slot].count += length;
            return;
        }
        let slot = if self.flat.len() < MAX_FLAT_CANDIDATES {
            self.flat.push(FlatFrequency {
                color,
                count: length,
                error: 0,
            });
            self.flat.len() - 1
        } else {
            // Counts only increase, so refresh stale priorities when they reach the front.
            while let Some(&Reverse((count, slot))) = self.flat_heap.peek() {
                if self.flat[slot].count == count {
                    break;
                }
                self.flat_heap.pop();
                self.flat_heap.push(Reverse((self.flat[slot].count, slot)));
            }
            // Every full slot has at least one heap entry, so the heap cannot be empty here.
            let Some(Reverse((_, slot))) = self.flat_heap.pop() else {
                debug_assert!(false, "flat candidate heap is empty with {MAX_FLAT_CANDIDATES} candidates");
                return;
            };
            let evicted = &mut self.flat[slot];
            self.flat_by_color.remove(&evicted.color);
            let minimum = evicted.count;
            evicted.color = color;
            evicted.count = minimum + length;
            evicted.error = minimum;
            slot
        };
        // A bounded weighted frequency sketch tracks large solid areas without storing a full
        // RGB histogram. count - error is the number of pixels definitely observed.
        self.flat_by_color.insert(color, slot);
        self.flat_heap.push(Reverse((self.flat[slot].count, slot)));
    }

    /// Builds the palette and its mapper (`CreatePalette` + `GifPaletteMapper`).
    pub(crate) fn build(mut self) -> GifPaletteMapper {
        let palette = self.create_palette(MAX_PALETTE);
        // Free the ~8.8 MiB histogram before constructing the mapper.
        drop(self);
        GifPaletteMapper::new(palette)
    }

    fn create_palette(&mut self, max_colors: usize) -> Vec<[u8; 3]> {
        if self.distinct == 0 {
            return vec![[0, 0, 0]];
        }
        let rgb = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
        // Preserve every RGB value when the recording already fits in a GIF palette.
        if let Some(exact) = &self.exact
            && exact.len <= max_colors
        {
            let mut colors: Vec<u32> = exact.colors().collect();
            colors.sort_unstable();
            return colors.into_iter().map(rgb).collect();
        }

        let threshold = MIN_FLAT_RUN.max(self.opaque_pixels / 256);
        let mut preserved: Vec<(u32, i64)> = self
            .flat
            .iter()
            .map(|f| (f.color, f.count - f.error))
            .filter(|&(_, observed)| observed >= threshold)
            .collect();
        preserved.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        preserved.truncate(MAX_PRESERVED_COLORS);
        for &(color, count) in &preserved {
            let (r, g, b) = ((color >> 16) & 255, (color >> 8) & 255, color & 255);
            let index = hist_index(bucket(r), bucket(g), bucket(b));
            // Reserve the exact UI color before splitting the rest of the histogram.
            self.weights[index] -= count;
            self.red[index] -= r as i64 * count;
            self.green[index] -= g as i64 * count;
            self.blue[index] -= b as i64 * count;
            if self.weights[index] == 0 {
                self.distinct -= 1;
            }
        }
        let mut palette: Vec<[u8; 3]> = preserved.iter().map(|&(c, _)| rgb(c)).collect();
        if self.distinct == 0 {
            return palette;
        }

        self.cumulative_moments();
        let target = (max_colors - palette.len()).min(self.distinct);
        let mut cubes = vec![ColorCube {
            r1: COLOR_SIDE,
            g1: COLOR_SIDE,
            b1: COLOR_SIDE,
            ..Default::default()
        }];
        let mut splits = BinaryHeap::new();
        // A cube's best split cannot change until that cube is split, so cache each result.
        if let Some(s) = self.try_split(cubes[0], 0) {
            splits.push(s);
        }
        while cubes.len() < target {
            let Some(split) = splits.pop() else { break };
            cubes[split.index] = split.first;
            let second_index = cubes.len();
            cubes.push(split.second);
            if let Some(s) = self.try_split(cubes[split.index], split.index) {
                splits.push(s);
            }
            if let Some(s) = self.try_split(cubes[second_index], second_index) {
                splits.push(s);
            }
        }
        for cube in &cubes {
            let weight = self.volume(cube, &self.weights).max(1);
            let mean = |m: &[i64]| ((self.volume(cube, m) + weight / 2) / weight).clamp(0, 255) as u8;
            palette.push([mean(&self.red), mean(&self.green), mean(&self.blue)]);
        }
        palette
    }

    fn cumulative_moments(&mut self) {
        let mut area_w = [0i64; HIST_SIDE];
        let mut area_r = [0i64; HIST_SIDE];
        let mut area_g = [0i64; HIST_SIDE];
        let mut area_b = [0i64; HIST_SIDE];
        for r in 1..=COLOR_SIDE {
            area_w.fill(0);
            area_r.fill(0);
            area_g.fill(0);
            area_b.fill(0);
            for g in 1..=COLOR_SIDE {
                let (mut lw, mut lr, mut lg, mut lb) = (0i64, 0i64, 0i64, 0i64);
                for b in 1..=COLOR_SIDE {
                    let index = hist_index(r, g, b);
                    lw += self.weights[index];
                    lr += self.red[index];
                    lg += self.green[index];
                    lb += self.blue[index];
                    area_w[b] += lw;
                    area_r[b] += lr;
                    area_g[b] += lg;
                    area_b[b] += lb;
                    let prev = hist_index(r - 1, g, b);
                    self.weights[index] = self.weights[prev] + area_w[b];
                    self.red[index] = self.red[prev] + area_r[b];
                    self.green[index] = self.green[prev] + area_g[b];
                    self.blue[index] = self.blue[prev] + area_b[b];
                }
            }
        }
    }

    fn volume(&self, c: &ColorCube, m: &[i64]) -> i64 {
        m[hist_index(c.r1, c.g1, c.b1)] - m[hist_index(c.r1, c.g1, c.b0)] - m[hist_index(c.r1, c.g0, c.b1)]
            + m[hist_index(c.r1, c.g0, c.b0)]
            - m[hist_index(c.r0, c.g1, c.b1)]
            + m[hist_index(c.r0, c.g1, c.b0)]
            + m[hist_index(c.r0, c.g0, c.b1)]
            - m[hist_index(c.r0, c.g0, c.b0)]
    }

    fn try_split(&self, cube: ColorCube, index: usize) -> Option<Split> {
        let tw = self.volume(&cube, &self.weights);
        let tr = self.volume(&cube, &self.red);
        let tg = self.volume(&cube, &self.green);
        let tb = self.volume(&cube, &self.blue);
        let original = color_score(tr, tg, tb, tw);
        let mut best = (f64::NEG_INFINITY, None::<Axis>, 0usize);
        for axis in [Axis::Red, Axis::Green, Axis::Blue] {
            let (lo, hi) = match axis {
                Axis::Red => (cube.r0, cube.r1),
                Axis::Green => (cube.g0, cube.g1),
                Axis::Blue => (cube.b0, cube.b1),
            };
            for cut in lo + 1..hi {
                let mut candidate = cube;
                match axis {
                    Axis::Red => candidate.r1 = cut,
                    Axis::Green => candidate.g1 = cut,
                    Axis::Blue => candidate.b1 = cut,
                }
                let fw = self.volume(&candidate, &self.weights);
                let sw = tw - fw;
                if fw == 0 || sw == 0 {
                    continue;
                }
                let fr = self.volume(&candidate, &self.red);
                let fg = self.volume(&candidate, &self.green);
                let fb = self.volume(&candidate, &self.blue);
                let score = color_score(fr, fg, fb, fw) + color_score(tr - fr, tg - fg, tb - fb, sw);
                if score > best.0 {
                    best = (score, Some(axis), cut);
                }
            }
        }
        let (score, axis, cut) = best;
        let axis = axis?;
        let (mut first, mut second) = (cube, cube);
        match axis {
            Axis::Red => (first.r1, second.r0) = (cut, cut),
            Axis::Green => (first.g1, second.g0) = (cut, cut),
            Axis::Blue => (first.b1, second.b0) = (cut, cut),
        }
        let gain = score - original;
        (gain > 0.0).then_some(Split {
            gain,
            index,
            first,
            second,
        })
    }
}

#[inline]
fn color_score(r: i64, g: i64, b: i64, w: i64) -> f64 {
    let (r, g, b) = (r as f64, g as f64, b as f64);
    (2.0 * r * r + 4.0 * g * g + 3.0 * b * b) / w as f64
}

#[derive(Clone, Copy)]
struct ColorNode {
    rgb: [i32; 3],
    index: u8,
    axis: usize,
    left: i32,
    right: i32,
}

const AXIS_WEIGHT: [i32; 3] = [2, 4, 3];

/// The dithering errors of the row being mapped and of the one below, kept from frame to frame for their memory.
#[derive(Default)]
pub(crate) struct DitherRows {
    errors: Vec<i32>,
    below: Vec<i32>,
}

/// Maps frames to a fixed palette with Sierra Lite dithering (`GifPaletteMapper`). Several threads can map a frame each.
pub(crate) struct GifPaletteMapper {
    palette: Vec<[u8; 3]>,
    exact: ColorTable,
    nodes: Vec<ColorNode>,
    root: i32,
    /// Nearest palette index plus one for every 24-bit color already searched, 0 for the others.
    /// The C# mapper caches 2^20 hashed slots; a full table never repeats a search on a busy screen.
    /// Made for the first pixel without an exact color, so exact-palette recordings use no memory for it.
    nearest: OnceLock<Box<[AtomicU16]>>,
}

impl GifPaletteMapper {
    fn new(palette: Vec<[u8; 3]>) -> Self {
        debug_assert!(!palette.is_empty() && palette.len() <= MAX_PALETTE);
        let mut exact = ColorTable::new();
        for (i, c) in palette.iter().enumerate() {
            exact.try_add(((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32, i as u8);
        }
        let mut mapper = Self {
            exact,
            nodes: Vec::with_capacity(palette.len()),
            root: -1,
            nearest: OnceLock::new(),
            palette,
        };
        let mut order: Vec<u8> = (0..mapper.palette.len()).map(|i| i as u8).collect();
        mapper.root = mapper.build_tree(&mut order);
        mapper
    }

    /// The palette as `[r, g, b, ...]`, for the GIF's global color table.
    pub(crate) fn palette_rgb(&self) -> Vec<u8> {
        self.palette.iter().flatten().copied().collect()
    }

    pub(crate) fn palette_len(&self) -> usize {
        self.palette.len()
    }

    fn build_tree(&mut self, order: &mut [u8]) -> i32 {
        if order.is_empty() {
            return -1;
        }
        let (mut min, mut max) = ([255i32; 3], [0i32; 3]);
        for &i in order.iter() {
            for ch in 0..3 {
                let v = self.palette[i as usize][ch] as i32;
                min[ch] = min[ch].min(v);
                max[ch] = max[ch].max(v);
            }
        }
        let score: [i32; 3] = std::array::from_fn(|ch| AXIS_WEIGHT[ch] * (max[ch] - min[ch]).pow(2));
        let mut axis = if score[1] > score[0] { 1 } else { 0 };
        if score[2] > score[0].max(score[1]) {
            axis = 2;
        }
        let palette = &self.palette;
        order.sort_by_key(|&i| palette[i as usize][axis]);
        let middle = order.len() / 2;
        let selected = order[middle];
        let node = self.nodes.len();
        let c = self.palette[selected as usize];
        self.nodes.push(ColorNode {
            rgb: [c[0] as i32, c[1] as i32, c[2] as i32],
            index: selected,
            axis,
            left: -1,
            right: -1,
        });
        let (left, rest) = order.split_at_mut(middle);
        let left = self.build_tree(left);
        let right = self.build_tree(&mut rest[1..]);
        self.nodes[node].left = left;
        self.nodes[node].right = right;
        node as i32
    }

    #[inline]
    fn nearest(&self, r: i32, g: i32, b: i32) -> u8 {
        let table = self.nearest.get_or_init(|| (0..1 << 24).map(|_| AtomicU16::new(0)).collect());
        // Two threads that search the same color at once find the same index, so no order between them matters.
        let slot = &table[((r as usize) << 16) | ((g as usize) << 8) | b as usize];
        let known = slot.load(Atomic::Relaxed);
        if known != 0 {
            return (known - 1) as u8;
        }
        let mut best = (i32::MAX, 0u8);
        self.search(self.root, [r, g, b], &mut best);
        slot.store(best.1 as u16 + 1, Atomic::Relaxed);
        best.1
    }

    fn search(&self, position: i32, c: [i32; 3], best: &mut (i32, u8)) {
        if position < 0 || best.0 == 0 {
            return;
        }
        let node = self.nodes[position as usize];
        let d = [c[0] - node.rgb[0], c[1] - node.rgb[1], c[2] - node.rgb[2]];
        let distance = 2 * d[0] * d[0] + 4 * d[1] * d[1] + 3 * d[2] * d[2];
        if distance < best.0 {
            *best = (distance, node.index);
        }
        let delta = d[node.axis];
        let (near, far) = if delta <= 0 {
            (node.left, node.right)
        } else {
            (node.right, node.left)
        };
        self.search(near, c, best);
        if AXIS_WEIGHT[node.axis] * delta * delta < best.0 {
            self.search(far, c, best);
        }
    }

    /// Maps a tightly packed BGRA frame (alpha ignored) to palette indices in `out`.
    /// A mismatched frame or output size is a bug in the caller and returns an error, so `out`
    /// is never left holding the previous frame's indices.
    pub(crate) fn quantize(&self, bgra: &[u8], width: usize, height: usize, rows: &mut DitherRows, out: &mut [u8]) -> Result<()> {
        let pixels = frame_pixels(bgra, width, height)?;
        if out.len() < pixels.len() {
            bail!("GIF index buffer holds {} pixels, expected {}.", out.len(), pixels.len());
        }
        let len = width
            .checked_add(2)
            .and_then(|n| n.checked_mul(3))
            .context("GIF frame width overflow")?;
        let DitherRows { errors, below } = rows;
        errors.clear();
        errors.resize(len, 0);
        below.clear();
        below.resize(len, 0);
        for y in 0..height {
            let row = y * width;
            // Exact colors repeat in long runs on screen; reuse the last lookup for them.
            let mut last_exact: Option<(u32, u8)> = None;
            for x in 0..width {
                let p = pixels[row + x];
                let (r, g, b) = (p[2] as i32, p[1] as i32, p[0] as i32);
                let original = ((r as u32) << 16) | ((g as u32) << 8) | b as u32;
                // Never dither a color the palette reproduces exactly, such as a flat background.
                let exact = match last_exact {
                    Some((c, i)) if c == original => Some(i),
                    _ => self.exact.get(original),
                };
                if let Some(index) = exact {
                    out[row + x] = index;
                    last_exact = Some((original, index));
                    continue;
                }
                let e = (x + 1) * 3;
                let r = (r + ((errors[e] + 2) >> 2)).clamp(0, 255);
                let g = (g + ((errors[e + 1] + 2) >> 2)).clamp(0, 255);
                let b = (b + ((errors[e + 2] + 2) >> 2)).clamp(0, 255);
                let index = self.nearest(r, g, b);
                out[row + x] = index;
                let c = self.palette[index as usize];
                // Sierra Lite: 1/2 to the right, 1/4 below-left, 1/4 below.
                for (ch, err) in [r - c[0] as i32, g - c[1] as i32, b - c[2] as i32]
                    .into_iter()
                    .enumerate()
                {
                    errors[e + ch + 3] += err * 2;
                    below[e + ch - 3] += err;
                    below[e + ch] += err;
                }
            }
            std::mem::swap(errors, below);
            below.fill(0);
        }
        Ok(())
    }
}

/// The first `width * height` pixels of a tightly packed BGRA frame, or an error when the frame
/// is empty or shorter than its dimensions say.
fn frame_pixels(bgra: &[u8], width: usize, height: usize) -> Result<&[[u8; 4]]> {
    let pixel_count = width
        .checked_mul(height)
        .filter(|&n| n > 0)
        .with_context(|| format!("GIF frame size {width} x {height} is empty or too large."))?;
    let (pixels, _) = bgra.as_chunks::<4>();
    if pixels.len() < pixel_count {
        bail!("GIF frame holds {} pixels, expected {pixel_count}.", pixels.len());
    }
    Ok(&pixels[..pixel_count])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra_from_rgb(colors: &[[u8; 3]]) -> Vec<u8> {
        colors.iter().flat_map(|c| [c[2], c[1], c[0], 255]).collect()
    }

    #[test]
    fn few_colors_get_an_exact_sorted_palette() {
        let colors = [[200, 10, 10], [10, 200, 10], [10, 10, 200], [200, 10, 10]];
        let bgra = bgra_from_rgb(&colors);
        let mut q = AdaptiveGifQuantizer::new();
        q.add_frame(&bgra, 4, 1).unwrap();
        let mapper = q.build();
        assert_eq!(mapper.palette, vec![[10, 10, 200], [10, 200, 10], [200, 10, 10]]);
        let mut out = vec![0u8; 4];
        mapper.quantize(&bgra, 4, 1, &mut DitherRows::default(), &mut out).unwrap();
        assert_eq!(out, vec![2, 1, 0, 2]);
        assert!(
            mapper.nearest.get().is_none(),
            "exact-palette recordings must not allocate the 2^24 nearest-color table"
        );
    }

    #[test]
    fn many_colors_fill_the_palette_and_keep_flat_ui_colors_exact() {
        let (w, h) = (256usize, 64usize);
        let mut colors = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                // Left half: a gradient with thousands of colors. Right half: a flat UI gray.
                colors.push(if x < w / 2 {
                    [x as u8 * 2, (y * 4) as u8, (x + y) as u8]
                } else {
                    [123, 124, 125]
                });
            }
        }
        let bgra = bgra_from_rgb(&colors);
        let mut q = AdaptiveGifQuantizer::new();
        q.add_frame(&bgra, w, h).unwrap();
        let mapper = q.build();
        assert_eq!(mapper.palette_len(), 256);
        assert_eq!(mapper.palette[0], [123, 124, 125], "the flat color is preserved first");
        let mut out = vec![0u8; w * h];
        mapper.quantize(&bgra, w, h, &mut DitherRows::default(), &mut out).unwrap();
        for y in 0..h {
            for x in w / 2..w {
                assert_eq!(out[y * w + x], 0, "flat pixels are never dithered");
            }
        }
        // The dithered gradient stays close to the source on average.
        let mut total = 0i64;
        for (i, c) in colors.iter().enumerate() {
            let p = mapper.palette[out[i] as usize];
            total += (0..3).map(|ch| (p[ch] as i64 - c[ch] as i64).abs()).sum::<i64>();
        }
        assert!(
            total / (w * h) as i64 <= 6,
            "mean channel error {}",
            total / (w * h) as i64
        );
    }

    #[test]
    fn mismatched_frame_sizes_are_errors_not_silent_returns() {
        let bgra = bgra_from_rgb(&[[1, 2, 3], [4, 5, 6]]);
        let mut q = AdaptiveGifQuantizer::new();
        assert!(q.add_frame(&bgra, 0, 1).is_err(), "empty frame");
        assert!(q.add_frame(&bgra, 3, 1).is_err(), "frame shorter than its size");
        assert!(q.add_frame(&bgra, usize::MAX, 2).is_err(), "size overflow");
        q.add_frame(&bgra, 2, 1).unwrap();
        let mapper = q.build();
        let (mut rows, mut out) = (DitherRows::default(), vec![9u8; 2]);
        assert!(mapper.quantize(&bgra, 3, 1, &mut rows, &mut out).is_err(), "frame shorter than its size");
        assert!(mapper.quantize(&bgra, 2, 1, &mut rows, &mut out[..1]).is_err(), "index buffer too small");
        assert_eq!(out, vec![9, 9], "a rejected frame writes no indices");
        mapper.quantize(&bgra, 2, 1, &mut rows, &mut out).unwrap();
        assert_ne!(out, vec![9, 9]);
    }

    #[test]
    fn nearest_matches_a_brute_force_search() {
        let palette: Vec<[u8; 3]> = (0..200u32)
            .map(|i| [(i * 37 % 256) as u8, (i * 91 % 256) as u8, (i * 53 % 256) as u8])
            .collect();
        let mapper = GifPaletteMapper::new(palette.clone());
        for s in 0..5000u32 {
            let c = s.wrapping_mul(2_654_435_761);
            let (r, g, b) = ((c >> 24) as i32, ((c >> 12) & 255) as i32, (c & 255) as i32);
            let got = mapper.nearest(r, g, b);
            let dist = |p: [u8; 3]| {
                let d = [r - p[0] as i32, g - p[1] as i32, b - p[2] as i32];
                2 * d[0] * d[0] + 4 * d[1] * d[1] + 3 * d[2] * d[2]
            };
            let best = palette.iter().map(|&p| dist(p)).min().unwrap();
            assert_eq!(dist(palette[got as usize]), best);
        }
    }
}
