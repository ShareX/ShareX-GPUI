//! Operations on 8-bit masks: selections, layer masks and channels (`Imaging/MaskOps.cs`).
//!
//! Masks are [`Mask`]s (shared until written, like the C# copy-on-write surfaces). `MaskOps.Get`, `Invert`,
//! `IsEmpty` and `GetBounds` are [`Mask::get`], [`MaskData::invert`], [`Mask::is_empty`] and [`Mask::bounds`];
//! `MaskOps.Transform` is [`transform`], re-exported from the core.

use std::collections::HashMap;

use tiny_skia::Path;

pub use crate::transforms::transform_mask as transform;

use crate::geometry::{Point, RectI};
use crate::imaging::{par_chunks_mut, par_map, store_columns};
use crate::surface::{Mask, MaskData};
use crate::vector::{FillType, VectorPath};

/// How a new shape combines with the selection (`SelectionMode`), in the C# order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SelectionMode {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

impl SelectionMode {
    pub const ALL: [SelectionMode; 4] = [SelectionMode::Replace, SelectionMode::Add, SelectionMode::Subtract, SelectionMode::Intersect];

    /// The C# enum member name.
    pub fn id(self) -> &'static str {
        match self {
            SelectionMode::Replace => "Replace",
            SelectionMode::Add => "Add",
            SelectionMode::Subtract => "Subtract",
            SelectionMode::Intersect => "Intersect",
        }
    }
}

/// `MaskOps.FromPath`: a path filled white into a new mask of the given size, antialiased or not. `None` (an empty
/// `SKPath`) fills nothing, or everything for an inverse fill type.
///
/// The path goes through the port of Skia's scan converters (`sharex_render::scan`), which matches SkiaSharp exactly.
pub fn from_path(path: Option<&Path>, fill: FillType, width: i32, height: i32, anti_alias: bool) -> Mask {
    let (w, h) = (width.max(1) as u32, height.max(1) as u32);
    let Some(path) = path else {
        return Mask::new(w as i32, h as i32, if fill.is_inverse() { 255 } else { 0 });
    };
    if !fill.is_inverse() && w <= 8191 && h <= 8191 {
        let b = path.bounds();
        let l = (b.left().floor() as i64).saturating_sub(1).max(0);
        let t = (b.top().floor() as i64).saturating_sub(1).max(0);
        let r = (b.right().ceil() as i64).saturating_add(1).min(w as i64);
        let bt = (b.bottom().ceil() as i64).saturating_add(1).min(h as i64);
        if l >= r || t >= bt {
            return Mask::new(w as i32, h as i32, 0);
        }
        let cov_area = (r - l) as u64 * (bt - t) as u64;
        let doc_area = w as u64 * h as u64;
        if cov_area < doc_area / 2 {
            let mut result = Mask::new(w as i32, h as i32, 0);
            if let Some(cov) = sharex_render::scan::fill_path_coverage(path, fill.rule(), anti_alias, w, h) {
                let dst = result.make_mut().data_mut();
                let stride = w as usize;
                let cw = cov.width as usize;
                for row in 0..cov.height as usize {
                    let dst_start = (cov.top as usize + row) * stride + cov.left as usize;
                    let src_start = row * cw;
                    dst[dst_start..dst_start + cw].copy_from_slice(&cov.alpha[src_start..src_start + cw]);
                }
            }
            return result;
        }
    }
    // Skia's own scan converters, inverse fills and >8191 px tiled devices included (`SKCanvas.DrawPath`).
    let data = sharex_render::scan::fill_path_mask(Some(path), fill.rule(), fill.is_inverse(), anti_alias, w, h);
    Mask::from_data(w as i32, h as i32, data)
}

/// `MaskOps.Transform` by a whole-pixel translation: the values moved by `(dx, dy)` into a mask of the given size,
/// 0 where nothing lands. At whole pixels Skia copies the values unchanged, filtered or not.
pub fn translate(mask: &Mask, dx: i32, dy: i32, width: i32, height: i32) -> Mask {
    reframe(mask, width, height, dx, dy, 0)
}

/// `MaskOps.FromRect`: 255 inside the rectangle (clipped to the mask) and 0 outside.
pub fn from_rect(rect: RectI, width: i32, height: i32) -> Mask {
    let mut mask = Mask::new(width, height, 0);
    let rect = RectI::intersection(rect, RectI::new(0, 0, width, height));
    if rect.width() > 0 && rect.height() > 0 {
        let w = mask.width() as usize;
        let data = mask.make_mut().data_mut();
        for y in rect.top..rect.bottom {
            let start = y as usize * w + rect.left as usize;
            data[start..start + rect.width() as usize].fill(255);
        }
    }
    mask
}

/// `MaskOps.Combine`: a selection combined with a new shape. `current` is `None` when nothing is selected, and so is
/// the result of subtracting from or intersecting with no selection. Replace, and Add to no selection, return the
/// shape itself.
///
/// The result has the shape's size, which is the document's. `current` may have another size (Reselect after a crop
/// restores an older mask); outside it counts as unselected.
pub fn combine(current: Option<&Mask>, shape: &Mask, mode: SelectionMode) -> Option<Mask> {
    let current = match (mode, current) {
        (SelectionMode::Replace, _) | (SelectionMode::Add, None) => return Some(shape.clone()),
        (_, None) => return None,
        (_, Some(current)) => current,
    };
    let (width, height) = (shape.width(), shape.height());
    let mut result = Mask::new(width, height, 0);
    let data = result.make_mut().data_mut();
    for y in 0..height {
        for x in 0..width {
            let a = current.get(x, y) as i32;
            let b = shape.get(x, y) as i32;
            data[(y * width + x) as usize] = match mode {
                SelectionMode::Add => a.max(b),
                SelectionMode::Subtract => a * (255 - b) / 255,
                SelectionMode::Intersect => a * b / 255,
                SelectionMode::Replace => b,
            } as u8;
        }
    }
    Some(result)
}

/// `MaskOps.Blur`: a Gaussian-like feather of three box blurs, each across then down. Nothing for a radius of 0 or
/// less.
pub fn blur(mask: &mut MaskData, radius: f32) {
    if radius <= 0.0 {
        return;
    }
    let (width, height) = (mask.width() as usize, mask.height() as usize);
    let sigma = radius / 2.0;
    let mut temp = vec![0u8; width * height];
    for b in boxes_for_gauss(sigma, 3) {
        let r = (b - 1) / 2;
        box_blur_h(mask.data(), &mut temp, width, height, r);
        box_blur_v(&temp, mask.data_mut(), width, height, r);
    }
}

/// `MaskOps.BoxesForGauss`: the widths of `n` box blurs that together approximate a Gaussian of `sigma`.
pub fn boxes_for_gauss(sigma: f32, n: i32) -> Vec<i32> {
    let w_ideal = (12.0 * sigma * sigma / n as f32 + 1.0).sqrt();
    // .NET's float to int conversion saturates, as `as` does, and its integer arithmetic wraps.
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl = wl.wrapping_sub(1);
    }
    let wu = wl.wrapping_add(2);
    // The integer terms are each converted to float on their own, as C# does.
    let m_ideal = (12.0 * sigma * sigma
        - n.wrapping_mul(wl).wrapping_mul(wl) as f32
        - 4i32.wrapping_mul(n).wrapping_mul(wl) as f32
        - 3i32.wrapping_mul(n) as f32)
        / (-4i32).wrapping_mul(wl).wrapping_sub(4) as f32;
    let m = m_ideal.round_ties_even() as i32;
    (0..n).map(|i| (if i < m { wl } else { wu }).max(1)).collect()
}

fn box_blur_h(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: i32) {
    if r <= 0 {
        dst.copy_from_slice(src);
        return;
    }
    let w = width as i32;
    let rows = (height / 64).max(1);
    par_chunks_mut(dst, rows * width, |start, chunk| {
        let y0 = start / width;
        for (k, d) in chunk.chunks_exact_mut(width).enumerate() {
            let s = &src[(y0 + k) * width..(y0 + k + 1) * width];
            let window = r * 2 + 1;
            let mut sum = 0i32;
            for x in -r - 1..r {
                sum += s[x.clamp(0, w - 1) as usize] as i32;
            }
            for x in 0..w {
                sum += s[(x + r).min(w - 1) as usize] as i32 - s[(x - r - 1).max(0) as usize] as i32;
                d[x as usize] = ((sum + window / 2) / window) as u8;
            }
        }
    });
}

fn box_blur_v(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: i32) {
    if r <= 0 {
        dst.copy_from_slice(src);
        return;
    }
    let h = height as i32;
    let columns = par_map(width, height, |x| {
        let window = r * 2 + 1;
        let mut sum = 0i32;
        for y in -r - 1..r {
            sum += src[y.clamp(0, h - 1) as usize * width + x] as i32;
        }
        let mut column = vec![0u8; height];
        for y in 0..h {
            sum += src[(y + r).min(h - 1) as usize * width + x] as i32 - src[(y - r - 1).max(0) as usize * width + x] as i32;
            column[y as usize] = ((sum + window / 2) / window) as u8;
        }
        column
    });
    store_columns(dst, columns);
}

/// `MaskOps.DistanceTransform`: the exact squared Euclidean distance (Felzenszwalb and Huttenlocher) from every
/// pixel to the nearest selected pixel (`to_selected`) or the nearest unselected one. A pixel is selected at
/// `threshold` or above.
pub fn distance_transform(mask: &MaskData, to_selected: bool, threshold: u8) -> Vec<f32> {
    let (width, height) = (mask.width() as usize, mask.height() as usize);
    const INF: f32 = 1e20;
    let mut grid: Vec<f32> =
        mask.data().iter().map(|&v| if (v >= threshold) == to_selected { 0.0 } else { INF }).collect();
    // Down each column, then across each row.
    let columns = par_map(width, height, |x| {
        let f: Vec<f32> = (0..height).map(|y| grid[y * width + x]).collect();
        transform_1d(&f)
    });
    store_columns(&mut grid, columns);
    par_chunks_mut(&mut grid, width * (height / 64).max(1), |_, chunk| {
        for row in chunk.chunks_exact_mut(width) {
            let d = transform_1d(row);
            row.copy_from_slice(&d);
        }
    });
    grid
}

/// `Transform1D`: the lower envelope of parabolas over one line.
fn transform_1d(f: &[f32]) -> Vec<f32> {
    let n = f.len();
    let mut d = vec![0f32; n];
    if n == 0 {
        return d;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0f32; n + 1];
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    // `q * q` is an integer product converted to float, as in C#, whose `int` overflows from 46,341 on.
    let sq = |q: usize| (q * q) as f32;
    for q in 1..n {
        let mut s;
        loop {
            let vk = v[k];
            s = ((f[q] + sq(q)) - (f[vk] + sq(vk))) / (2.0 * q as f32 - 2.0 * vk as f32);
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                break;
            }
        }
        if s <= z[k] {
            v[k] = q;
            z[k + 1] = f32::INFINITY;
            continue;
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (q, dq) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let diff = q as f32 - v[k] as f32;
        *dq = diff * diff + f[v[k]];
    }
    d
}

/// `MaskOps.Morph`: the selection grown (positive radius) or shrunk (negative) by a pixel radius, hardened to 0 and
/// 255. A radius under half a pixel returns a copy.
pub fn morph(mask: &Mask, radius: f32) -> Mask {
    if radius.abs() < 0.5 {
        return mask.deep_clone();
    }
    let grow = radius > 0.0;
    let r2 = radius * radius;
    let distance = distance_transform(mask.as_data(), grow, 128);
    // `d <= r2` to grow and `d > r2` to shrink, so a NaN radius selects nothing, as in C#.
    let data = distance.iter().map(|&d| if (grow && d <= r2) || (!grow && d > r2) { 255 } else { 0 }).collect();
    Mask::from_data(mask.width(), mask.height(), data)
}

/// `MaskOps.Border` (Select > Modify > Border): a band `width` wide centred on the selection's edge, feathered by a
/// pixel.
pub fn border(mask: &Mask, width: f32) -> Mask {
    let outer = morph(mask, width / 2.0);
    let inner = morph(mask, -width / 2.0);
    let mut result = combine(Some(&outer), &inner, SelectionMode::Subtract).expect("a selection to subtract from");
    blur(result.make_mut(), 1.0);
    result
}

/// `MaskOps.Smooth` (Select > Modify > Smooth): the selection blurred by twice the radius and hardened at 50%.
pub fn smooth(mask: &Mask, radius: f32) -> Mask {
    let mut result = mask.deep_clone();
    let data = result.make_mut();
    blur(data, radius * 2.0);
    threshold(data, 128);
    result
}

/// `MaskOps.Threshold`: every value at `level` or above becomes 255, the rest 0.
pub fn threshold(mask: &mut MaskData, level: u8) {
    for v in mask.data_mut() {
        *v = if *v >= level { 255 } else { 0 };
    }
}

/// `MaskOps.TraceOutline`: the edges of the 50% selection boundary, for the marching ants, as runs between pixel
/// corners: the horizontal edges row by row, then the vertical ones column by column. Stops after the row or column
/// that takes it past `max_segments` (the C# default is 400,000).
pub fn trace_outline(mask: &MaskData, max_segments: usize) -> Vec<(Point, Point)> {
    let (width, height) = (mask.width(), mask.height());
    let sel = |x: i32, y: i32| mask.get(x, y) >= 128;
    let mut segments = Vec::new();
    for y in 0..=height {
        let mut run_start = -1;
        for x in 0..=width {
            let edge = x < width && sel(x, y - 1) != sel(x, y);
            if edge && run_start < 0 {
                run_start = x;
            } else if !edge && run_start >= 0 {
                segments.push((Point::new(run_start as f32, y as f32), Point::new(x as f32, y as f32)));
                run_start = -1;
            }
        }
        if segments.len() > max_segments {
            return segments;
        }
    }
    for x in 0..=width {
        let mut run_start = -1;
        for y in 0..=height {
            let edge = y < height && sel(x - 1, y) != sel(x, y);
            if edge && run_start < 0 {
                run_start = y;
            } else if !edge && run_start >= 0 {
                segments.push((Point::new(x as f32, run_start as f32), Point::new(x as f32, y as f32)));
                run_start = -1;
            }
        }
        if segments.len() > max_segments {
            return segments;
        }
    }
    segments
}

/// `MaskOps.TraceContours`: the closed outlines of the 50% selection as polygons through pixel corners, with the
/// selected pixels on the right and collinear points removed (for Make Work Path).
pub fn trace_contours(mask: &MaskData) -> Vec<Vec<Point>> {
    let (width, height) = (mask.width(), mask.height());
    let sel = |x: i32, y: i32| mask.get(x, y) >= 128;
    // The C# `Dictionary` hands out its keys in the order they were first added (nothing is added once removing
    // starts), so the edges are kept in that order too.
    let mut index: HashMap<(i32, i32), usize> = HashMap::new();
    type Corner = (i32, i32);
    let mut outgoing: Vec<(Corner, Vec<Corner>)> = Vec::new();
    let mut add_edge = |x0: i32, y0: i32, x1: i32, y1: i32| {
        let i = *index.entry((x0, y0)).or_insert_with(|| {
            outgoing.push(((x0, y0), Vec::new()));
            outgoing.len() - 1
        });
        outgoing[i].1.push((x1, y1));
    };
    for y in 0..height {
        for x in 0..width {
            if !sel(x, y) {
                continue;
            }
            if !sel(x, y - 1) {
                add_edge(x, y, x + 1, y);
            }
            if !sel(x + 1, y) {
                add_edge(x + 1, y, x + 1, y + 1);
            }
            if !sel(x, y + 1) {
                add_edge(x + 1, y + 1, x, y + 1);
            }
            if !sel(x - 1, y) {
                add_edge(x, y + 1, x, y);
            }
        }
    }

    let mut contours = Vec::new();
    let mut first = 0;
    loop {
        while first < outgoing.len() && outgoing[first].1.is_empty() {
            first += 1;
        }
        if first == outgoing.len() {
            break;
        }
        let (sx, sy) = outgoing[first].0;
        let mut contour = Vec::new();
        let (mut cx, mut cy) = (sx, sy);
        let mut guard = 0;
        while guard < 10_000_000 {
            guard += 1;
            let Some(&i) = index.get(&(cx, cy)) else { break };
            let Some(next) = outgoing[i].1.pop() else { break };
            contour.push(Point::new(cx as f32, cy as f32));
            (cx, cy) = next;
            if cx == sx && cy == sy {
                break;
            }
        }
        if contour.len() >= 3 {
            let n = contour.len();
            let reduced: Vec<Point> = (0..n)
                .filter(|&i| {
                    let (prev, cur, next) = (contour[(i + n - 1) % n], contour[i], contour[(i + 1) % n]);
                    (cur.x - prev.x) * (next.y - cur.y) - (cur.y - prev.y) * (next.x - cur.x) != 0.0
                })
                .map(|i| contour[i])
                .collect();
            if reduced.len() >= 3 {
                contours.push(reduced);
            }
        }
    }
    contours
}

/// `MaskOps.ToPath`'s polygons: each contour closed and simplified within `tolerance` (the C# default is 0.75).
/// Each polygon ends with its first point again, as the C# path's points do before `Close`.
pub fn to_polygons(mask: &MaskData, tolerance: f32) -> Vec<Vec<Point>> {
    trace_contours(mask)
        .into_iter()
        .filter_map(|mut contour| {
            contour.push(contour[0]);
            let simplified = VectorPath::simplify(&contour, tolerance);
            (simplified.len() >= 3).then_some(simplified)
        })
        .collect()
}

/// `MaskOps.ToPath` as Make Work Path reads it (`VectorPath.FromSKPath`): the selection's outline as an editable
/// path filled even-odd, empty when nothing is selected.
pub fn to_path(mask: &MaskData, tolerance: f32) -> VectorPath {
    let mut pb = tiny_skia::PathBuilder::new();
    for polygon in to_polygons(mask, tolerance) {
        pb.move_to(polygon[0].x, polygon[0].y);
        for p in &polygon[1..] {
            pb.line_to(p.x, p.y);
        }
        pb.close();
    }
    match pb.finish() {
        Some(path) => VectorPath::from_path(&path, FillType::EvenOdd),
        None => VectorPath { fill_type: FillType::EvenOdd, ..VectorPath::default() },
    }
}

/// `MaskOps.Reframe`: the mask on a canvas of a new size, placed at an offset, with `fill` where it does not reach.
pub fn reframe(mask: &Mask, width: i32, height: i32, offset_x: i32, offset_y: i32, fill: u8) -> Mask {
    let mut result = Mask::new(width, height, fill);
    let (rw, rh) = (result.width(), result.height());
    let (mw, mh) = (mask.width(), mask.height());
    let x0 = offset_x.max(0);
    let x1 = (offset_x + mw).min(rw);
    if x0 < x1 {
        let data = result.make_mut().data_mut();
        for y in offset_y.max(0)..(offset_y + mh).min(rh) {
            let src = ((y - offset_y) * mw + (x0 - offset_x)) as usize;
            let dst = (y * rw + x0) as usize;
            let n = (x1 - x0) as usize;
            data[dst..dst + n].copy_from_slice(&mask.data()[src..src + n]);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_are_right_along_a_line_longer_than_46340_pixels() {
        let mut line = vec![1e20f32; 50_000];
        line[49_000] = 0.0;
        let d = transform_1d(&line);
        assert_eq!((d[48_990], d[49_000], d[49_010]), (100.0, 0.0, 100.0));
    }

    #[test]
    fn combine_follows_the_csharp_rules_for_no_selection() {
        let shape = from_rect(RectI::new(1, 1, 3, 3), 4, 4);
        assert!(combine(None, &shape, SelectionMode::Replace).unwrap().ptr_eq(&shape));
        assert!(combine(None, &shape, SelectionMode::Add).unwrap().ptr_eq(&shape));
        assert!(combine(None, &shape, SelectionMode::Subtract).is_none());
        assert!(combine(None, &shape, SelectionMode::Intersect).is_none());
    }

    #[test]
    fn square_traces_to_one_square() {
        let mask = from_rect(RectI::new(1, 1, 4, 3), 6, 5);
        let contours = trace_contours(mask.as_data());
        assert_eq!(contours.len(), 1);
        assert_eq!(contours[0].len(), 4);
        assert_eq!(trace_outline(mask.as_data(), 400_000).len(), 4);
    }

    #[test]
    fn boxes_match_the_csharp_values() {
        assert_eq!(boxes_for_gauss(0.5, 3), vec![1, 1, 1]);
        assert_eq!(boxes_for_gauss(5.0, 3), vec![9, 9, 11]);
    }
}
