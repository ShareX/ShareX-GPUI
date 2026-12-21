//! Content-Aware Fill (`Imaging/Inpainting.cs`): multi-scale PatchMatch with expectation-maximisation voting, on
//! premultiplied pixels. It is serial and seeded, as in C#, so a fill is the same every time.

use tiny_skia::Pixmap;

use crate::color;
use crate::geometry::RectI;
use crate::imaging::color_math as cm;
use crate::imaging::dotnet_random::DotnetRandom;
use crate::surface::Mask;

/// Why a fill could not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillError {
    /// No pixel around the hole may serve as a source (C# fails with a null reference here, which the window shows
    /// as the operation having failed). The image is left as it was.
    NoSource,
}

impl FillError {
    /// What C#'s window shows after "failed:" for it: the null reference's message.
    pub fn message(self) -> &'static str {
        match self {
            FillError::NoSource => "Object reference not set to an instance of an object.",
        }
    }
}

/// One level of the pyramid (`Inpainting.Level`).
struct Level {
    w: i32,
    h: i32,
    /// Four floats a pixel: a, r, g, b (premultiplied, 0..255).
    img: Vec<f32>,
    hole: Vec<bool>,
    /// A patch centred here lies wholly in known pixels.
    valid: Vec<bool>,
    source_allowed: Vec<bool>,
}

/// Fills the pixels of `bitmap` where `mask` is 128 or more (`Inpainting.Fill`). The mask is in the bitmap's
/// coordinates. `source_filter` says which known pixels may be copied from (`None`: all), and `progress` hears
/// 0..1 as the levels finish. C#'s default patch radius is 3.
pub fn fill(
    bitmap: &mut Pixmap,
    mask: &Mask,
    patch_radius: i32,
    source_filter: Option<&dyn Fn(i32, i32) -> bool>,
    mut progress: Option<&mut dyn FnMut(f32)>,
) -> Result<(), FillError> {
    let (bw, bh) = (bitmap.width() as i32, bitmap.height() as i32);
    let mut hole_bounds = mask.bounds();
    hole_bounds.intersect(RectI::new(0, 0, bw, bh));
    if hole_bounds.is_empty() {
        return Ok(());
    }

    let margin = 48.max(hole_bounds.width().max(hole_bounds.height()));
    let mut roi = hole_bounds;
    roi.inflate(margin, margin);
    roi.intersect(RectI::new(0, 0, bw, bh));

    let (w, h) = (roi.width(), roi.height());
    let n = (w * h) as usize;
    let mut level = Level { w, h, img: vec![0.0; n * 4], hole: vec![false; n], valid: Vec::new(), source_allowed: vec![false; n] };
    let mut hole_count = 0;
    for y in 0..h {
        for x in 0..w {
            let (bx, by) = (x + roi.left, y + roi.top);
            let i = (y * w + x) as usize;
            let p = pixel(bitmap, bx, by);
            level.img[i * 4] = (p >> 24) as f32;
            level.img[i * 4 + 1] = ((p >> 16) & 0xFF) as f32;
            level.img[i * 4 + 2] = ((p >> 8) & 0xFF) as f32;
            level.img[i * 4 + 3] = (p & 0xFF) as f32;
            let hole = mask.get(bx, by) >= 128;
            level.hole[i] = hole;
            level.source_allowed[i] = !hole && source_filter.is_none_or(|f| f(bx, by));
            if hole {
                hole_count += 1;
            }
        }
    }
    if hole_count == 0 {
        return Ok(());
    }

    // Build the pyramid.
    let mut pyramid = vec![level];
    loop {
        let last = pyramid.last().unwrap();
        if last.w < 24 || last.h < 24 || pyramid.len() > 8 {
            break;
        }
        if count_hole_extent(last) <= patch_radius * 2 + 1 {
            break;
        }
        let coarse = downsample(last);
        pyramid.push(coarse);
    }

    let levels = pyramid.len();
    let mut nn: Option<(Vec<i32>, Vec<i32>)> = None;
    for li in (0..levels).rev() {
        let (finer, rest) = pyramid.split_at_mut(li + 1);
        let current = &mut finer[li];
        compute_valid(current, patch_radius);
        if li == levels - 1 {
            diffuse_fill(current);
        } else {
            let coarse = &rest[0];
            upsample_into(coarse, current);
            if let Some((nn_x, nn_y)) = &mut nn {
                upsample_nnf(coarse, current, nn_x, nn_y);
            }
        }

        let em_iterations = if li == 0 { 3 } else { 5 };
        for em in 0..em_iterations {
            let distances = run_patch_match(current, patch_radius, &mut nn, if li == 0 { 3 } else { 4 }, (li * 1000 + em) as i32);
            // C# dereferences the field here and fails when no level has had a source yet.
            let Some((nn_x, nn_y)) = &nn else { return Err(FillError::NoSource) };
            vote(current, patch_radius, nn_x, nn_y, &distances);
        }
        if let Some(report) = progress.as_mut() {
            report(1.0 - li as f32 / levels as f32);
        }
    }

    // Write back.
    let level = &pyramid[0];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if !level.hole[i] {
                continue;
            }
            let (bx, by) = (x + roi.left, y + roi.top);
            let coverage = mask.get(bx, by) as f32 / 255.0;
            let filled = pack_premul(&level.img, i);
            let v = if coverage >= 1.0 { filled } else { cm::lerp_premul(pixel(bitmap, bx, by), filled, coverage) };
            let at = (by as usize * bw as usize + bx as usize) * 4;
            color::store(&mut bitmap.data_mut()[at..at + 4], v);
        }
    }
    Ok(())
}

#[inline]
fn pixel(p: &Pixmap, x: i32, y: i32) -> u32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::load(&p.data()[i..i + 4])
}

fn pack_premul(img: &[f32], i: usize) -> u32 {
    let a = ((img[i * 4] + 0.5) as i32).clamp(0, 255);
    let ch = |c: usize| ((img[i * 4 + c] + 0.5) as i32).clamp(0, a) as u32;
    ((a as u32) << 24) | (ch(1) << 16) | (ch(2) << 8) | ch(3)
}

fn count_hole_extent(level: &Level) -> i32 {
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, -1, -1);
    for y in 0..level.h {
        for x in 0..level.w {
            if level.hole[(y * level.w + x) as usize] {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if max_x < 0 { 0 } else { (max_x - min_x).max(max_y - min_y) + 1 }
}

fn downsample(fine: &Level) -> Level {
    let (w, h) = ((fine.w + 1) / 2, (fine.h + 1) / 2);
    let n = (w * h) as usize;
    let mut coarse = Level { w, h, img: vec![0.0; n * 4], hole: vec![false; n], valid: Vec::new(), source_allowed: vec![false; n] };
    for y in 0..h {
        for x in 0..w {
            let ci = (y * w + x) as usize;
            let (mut a, mut r, mut g, mut b) = (0f32, 0f32, 0f32, 0f32);
            let mut known = 0;
            let (mut any_hole, mut all_allowed) = (false, true);
            for dy in 0..2 {
                for dx in 0..2 {
                    let (fx, fy) = ((x * 2 + dx).min(fine.w - 1), (y * 2 + dy).min(fine.h - 1));
                    let fi = (fy * fine.w + fx) as usize;
                    if fine.hole[fi] {
                        any_hole = true;
                        continue;
                    }
                    if !fine.source_allowed[fi] {
                        all_allowed = false;
                    }
                    a += fine.img[fi * 4];
                    r += fine.img[fi * 4 + 1];
                    g += fine.img[fi * 4 + 2];
                    b += fine.img[fi * 4 + 3];
                    known += 1;
                }
            }
            coarse.hole[ci] = any_hole;
            coarse.source_allowed[ci] = !any_hole && all_allowed;
            if known > 0 {
                let k = known as f32;
                coarse.img[ci * 4] = a / k;
                coarse.img[ci * 4 + 1] = r / k;
                coarse.img[ci * 4 + 2] = g / k;
                coarse.img[ci * 4 + 3] = b / k;
            }
        }
    }
    coarse
}

fn compute_valid(level: &mut Level, r: i32) {
    let (w, h) = (level.w, level.h);
    level.valid = vec![false; (w * h) as usize];
    // A source patch is valid when every pixel in its window is an allowed known pixel.
    let stride = (w + 1) as usize;
    let mut integral = vec![0i32; stride * (h + 1) as usize];
    for y in 0..h as usize {
        let mut row_sum = 0;
        for x in 0..w as usize {
            row_sum += !level.source_allowed[y * w as usize + x] as i32;
            integral[(y + 1) * stride + x + 1] = integral[y * stride + x + 1] + row_sum;
        }
    }
    for y in r..h - r {
        for x in r..w - r {
            let (x0, y0, x1, y1) = ((x - r) as usize, (y - r) as usize, (x + r + 1) as usize, (y + r + 1) as usize);
            let bad = integral[y1 * stride + x1] - integral[y0 * stride + x1] - integral[y1 * stride + x0] + integral[y0 * stride + x0];
            level.valid[(y * w + x) as usize] = bad == 0;
        }
    }
    if !level.valid.iter().any(|&v| v) {
        // Too little context for whole patches: any known pixel may be a centre.
        level.valid.clone_from(&level.source_allowed);
    }
}

/// Onion-peel diffusion, which starts the coarsest level (`DiffuseFill`).
fn diffuse_fill(level: &mut Level) {
    let (w, h) = (level.w, level.h);
    let mut known: Vec<bool> = level.hole.iter().map(|&x| !x).collect();
    let mut changed = true;
    let mut updates = Vec::new();
    while changed {
        changed = false;
        updates.clear();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if known[i] {
                    continue;
                }
                let (mut a, mut r, mut g, mut b) = (0f32, 0f32, 0f32, 0f32);
                let mut count = 0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let ni = (ny * w + nx) as usize;
                        if !known[ni] {
                            continue;
                        }
                        a += level.img[ni * 4];
                        r += level.img[ni * 4 + 1];
                        g += level.img[ni * 4 + 2];
                        b += level.img[ni * 4 + 3];
                        count += 1;
                    }
                }
                if count > 0 {
                    let c = count as f32;
                    updates.push((i, [a / c, r / c, g / c, b / c]));
                }
            }
        }
        for &(i, v) in &updates {
            level.img[i * 4..i * 4 + 4].copy_from_slice(&v);
            known[i] = true;
            changed = true;
        }
    }
}

fn upsample_into(coarse: &Level, fine: &mut Level) {
    for y in 0..fine.h {
        for x in 0..fine.w {
            let fi = (y * fine.w + x) as usize;
            if !fine.hole[fi] {
                continue;
            }
            let ci = ((y / 2).min(coarse.h - 1) * coarse.w + (x / 2).min(coarse.w - 1)) as usize;
            fine.img[fi * 4..fi * 4 + 4].copy_from_slice(&coarse.img[ci * 4..ci * 4 + 4]);
        }
    }
}

fn upsample_nnf(coarse: &Level, fine: &Level, nn_x: &mut Vec<i32>, nn_y: &mut Vec<i32>) {
    let n = (fine.w * fine.h) as usize;
    let (mut fx, mut fy) = (vec![0i32; n], vec![0i32; n]);
    for y in 0..fine.h {
        for x in 0..fine.w {
            let ci = ((y / 2).min(coarse.h - 1) * coarse.w + (x / 2).min(coarse.w - 1)) as usize;
            let i = (y * fine.w + x) as usize;
            fx[i] = (nn_x[ci] * 2 + (x & 1)).clamp(0, fine.w - 1);
            fy[i] = (nn_y[ci] * 2 + (y & 1)).clamp(0, fine.h - 1);
        }
    }
    *nn_x = fx;
    *nn_y = fy;
}

fn needs_patch(level: &Level, x: i32, y: i32, r: i32) -> bool {
    for dy in -r..=r {
        let yy = y + dy;
        if yy < 0 || yy >= level.h {
            continue;
        }
        for dx in -r..=r {
            let xx = x + dx;
            if xx < 0 || xx >= level.w {
                continue;
            }
            if level.hole[(yy * level.w + xx) as usize] {
                return true;
            }
        }
    }
    false
}

/// The mean squared difference between the patches at `(px, py)` and `(sx, sy)`, or `f32::MAX` once a row takes it
/// past `limit`.
#[allow(clippy::too_many_arguments)]
fn distance(level: &Level, px: i32, py: i32, sx: i32, sy: i32, r: i32, limit: f32) -> f32 {
    let (mut sum, mut count) = (0f32, 0);
    let (img, w, h) = (&level.img, level.w, level.h);
    for dy in -r..=r {
        let (ty, uy) = (py + dy, sy + dy);
        if ty < 0 || ty >= h || uy < 0 || uy >= h {
            continue;
        }
        for dx in -r..=r {
            let (tx, ux) = (px + dx, sx + dx);
            if tx < 0 || tx >= w || ux < 0 || ux >= w {
                continue;
            }
            let (ti, ui) = ((ty as usize * w as usize + tx as usize) * 4, (uy as usize * w as usize + ux as usize) * 4);
            let (d0, d1, d2, d3) = (img[ti] - img[ui], img[ti + 1] - img[ui + 1], img[ti + 2] - img[ui + 2], img[ti + 3] - img[ui + 3]);
            sum += d0 * d0 + d1 * d1 + d2 * d2 + d3 * d3;
            count += 1;
        }
        if count > 0 && sum / count as f32 > limit {
            return f32::MAX;
        }
    }
    if count == 0 { f32::MAX } else { sum / count as f32 }
}

fn run_patch_match(level: &Level, r: i32, nn: &mut Option<(Vec<i32>, Vec<i32>)>, iterations: i32, seed: i32) -> Vec<f32> {
    let (w, h) = (level.w, level.h);
    let n = (w * h) as usize;
    let mut random = DotnetRandom::new(seed);
    let valid_list: Vec<i32> = (0..n as i32).filter(|&i| level.valid[i as usize]).collect();
    if valid_list.is_empty() {
        return vec![0.0; n];
    }
    let count = valid_list.len() as i32;

    if nn.as_ref().is_none_or(|(x, _)| x.len() != n) {
        let (mut nn_x, mut nn_y) = (vec![0i32; n], vec![0i32; n]);
        for i in 0..n {
            let s = valid_list[random.next_below(count) as usize];
            nn_x[i] = s % w;
            nn_y[i] = s / w;
        }
        *nn = Some((nn_x, nn_y));
    }
    let (bx, by) = nn.as_mut().unwrap();

    let mut targets = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if needs_patch(level, x, y, r) {
                targets.push((y * w + x) as usize);
            }
        }
    }

    let mut dist = vec![0f32; n];
    for &i in &targets {
        let (x, y) = (i as i32 % w, i as i32 / w);
        if !level.valid[(by[i] * w + bx[i]) as usize] {
            let s = valid_list[random.next_below(count) as usize];
            bx[i] = s % w;
            by[i] = s / w;
        }
        dist[i] = distance(level, x, y, bx[i], by[i], r, f32::MAX);
    }

    let mut is_target = vec![false; n];
    for &t in &targets {
        is_target[t] = true;
    }

    for iteration in 0..iterations {
        let reverse = iteration % 2 == 1;
        let step = if reverse { -1 } else { 1 };
        for k in 0..targets.len() {
            let i = targets[if reverse { targets.len() - 1 - k } else { k }];
            let (x, y) = (i as i32 % w, i as i32 / w);

            let mut try_candidate = |cx: i32, cy: i32, bx: &mut [i32], by: &mut [i32]| {
                if cx < 0 || cy < 0 || cx >= w || cy >= h {
                    return;
                }
                if !level.valid[(cy * w + cx) as usize] {
                    return;
                }
                if cx == bx[i] && cy == by[i] {
                    return;
                }
                let d = distance(level, x, y, cx, cy, r, dist[i]);
                if d < dist[i] {
                    dist[i] = d;
                    bx[i] = cx;
                    by[i] = cy;
                }
            };

            // Propagation.
            let nx = x - step;
            if nx >= 0 && nx < w && is_target[(y * w + nx) as usize] {
                let j = (y * w + nx) as usize;
                let (cx, cy) = (bx[j] + step, by[j]);
                try_candidate(cx, cy, bx, by);
            }
            let ny = y - step;
            if ny >= 0 && ny < h && is_target[(ny * w + x) as usize] {
                let j = (ny * w + x) as usize;
                let (cx, cy) = (bx[j], by[j] + step);
                try_candidate(cx, cy, bx, by);
            }

            // Random search with a radius halving each time.
            let mut radius = w.max(h);
            while radius >= 1 {
                let cx = bx[i] + random.next_range(-radius, radius + 1);
                let cy = by[i] + random.next_range(-radius, radius + 1);
                try_candidate(cx, cy, bx, by);
                radius /= 2;
            }
        }
    }
    dist
}

fn vote(level: &mut Level, r: i32, nn_x: &[i32], nn_y: &[i32], dist: &[f32]) {
    let (w, h) = (level.w, level.h);
    // Patches that matched well count for more.
    let mut sample: Vec<f32> = dist.iter().step_by(7).copied().filter(|&d| d > 0.0 && d < f32::MAX).collect();
    sample.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let sigma = if sample.is_empty() { 100.0 } else { cm::max_nan(1.0, sample[(sample.len() as f32 * 0.75) as usize]) };

    let n = (w * h) as usize;
    let mut acc = vec![0f32; n * 4];
    let mut weight = vec![0f32; n];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if !needs_patch(level, x, y, r) {
                continue;
            }
            let mut wv = (-dist[i] / (2.0 * sigma)).exp();
            if wv.is_nan() || wv <= 0.0 {
                wv = 1e-4;
            }
            let (sx, sy) = (nn_x[i], nn_y[i]);
            for dy in -r..=r {
                let (ty, uy) = (y + dy, sy + dy);
                if ty < 0 || ty >= h || uy < 0 || uy >= h {
                    continue;
                }
                for dx in -r..=r {
                    let (tx, ux) = (x + dx, sx + dx);
                    if tx < 0 || tx >= w || ux < 0 || ux >= w {
                        continue;
                    }
                    let ti = (ty * w + tx) as usize;
                    if !level.hole[ti] {
                        continue;
                    }
                    let ui = (uy as usize * w as usize + ux as usize) * 4;
                    for c in 0..4 {
                        acc[ti * 4 + c] += level.img[ui + c] * wv;
                    }
                    weight[ti] += wv;
                }
            }
        }
    }
    for i in 0..n {
        if !level.hole[i] || weight[i] <= 0.0 {
            continue;
        }
        for c in 0..4 {
            level.img[i * 4 + c] = acc[i * 4 + c] / weight[i];
        }
    }
}
