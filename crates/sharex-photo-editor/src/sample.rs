//! Image draws tiny-skia cannot make as Skia does: through a perspective matrix, or moved without scaling (where
//! tiny-skia's bicubic falls back to nearest neighbour). Skia samples with the Mitchell cubic (B = C = 1/3) from the
//! pixel center, clamped at the image's edges, and antialiases the image rectangle's edges.

use tiny_skia::Pixmap;

use crate::color;
use crate::geometry::{Matrix, Point};

/// The Mitchell-Netravali kernel with B = C = 1/3.
fn mitchell(t: f32) -> f32 {
    let (b, c) = (1.0 / 3.0, 1.0 / 3.0);
    let t = t.abs();
    if t < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * t * t * t + (-18.0 + 12.0 * b + 6.0 * c) * t * t + (6.0 - 2.0 * b)) / 6.0
    } else if t < 2.0 {
        ((-b - 6.0 * c) * t * t * t + (6.0 * b + 30.0 * c) * t * t + (-12.0 * b - 48.0 * c) * t + (8.0 * b + 24.0 * c)) / 6.0
    } else {
        0.0
    }
}

/// The premultiplied 0..255 channels at a source position, cubic sampled with clamped edges.
fn sample(source: &Pixmap, x: f32, y: f32) -> [f32; 4] {
    let (w, h) = (source.width() as i32, source.height() as i32);
    let data = source.data();
    let (sx, sy) = (x - 0.5, y - 0.5);
    let (ix, iy) = (sx.floor() as i32, sy.floor() as i32);
    let (fx, fy) = (sx - ix as f32, sy - iy as f32);
    let wx = [mitchell(1.0 + fx), mitchell(fx), mitchell(1.0 - fx), mitchell(2.0 - fx)];
    let wy = [mitchell(1.0 + fy), mitchell(fy), mitchell(1.0 - fy), mitchell(2.0 - fy)];
    let mut out = [0f32; 4];
    for (j, wyj) in wy.iter().enumerate() {
        let py = iy.saturating_add(j as i32 - 1).clamp(0, h - 1);
        for (i, wxi) in wx.iter().enumerate() {
            let px = ix.saturating_add(i as i32 - 1).clamp(0, w - 1);
            let k = (py as usize * w as usize + px as usize) * 4;
            let weight = wyj * wxi;
            for (c, o) in out.iter_mut().enumerate() {
                *o += weight * data[k + c] as f32;
            }
        }
    }
    let a = out[3].clamp(0.0, 255.0);
    [out[0].clamp(0.0, a), out[1].clamp(0.0, a), out[2].clamp(0.0, a), a]
}

/// Skia clips perspective geometry at this distance in front of the horizon (`SkPathPriv`'s `kW0PlaneDistance`).
const W0_PLANE: f32 = Matrix::W0_PLANE;

/// A target point mapped back into the source, or `None` behind the horizon (the inverse's divisor is not positive).
fn map_front(inverse: &Matrix, q: Point) -> Option<Point> {
    let v = &inverse.values;
    let iw = v[6] * q.x + v[7] * q.y + v[8];
    if iw <= 0.0 {
        return None;
    }
    Some(Point::new((v[0] * q.x + v[1] * q.y + v[2]) / iw, (v[3] * q.x + v[4] * q.y + v[5]) / iw))
}

/// Whether a source point is inside the image and in front of Skia's clip plane.
fn visible(matrix: &Matrix, p: Point, w: f32, h: f32) -> bool {
    let v = &matrix.values;
    p.x >= 0.0 && p.x < w && p.y >= 0.0 && p.y < h && v[6] * p.x + v[7] * p.y + v[8] > W0_PLANE
}

/// How much of a target pixel the mapped image rectangle covers: exact for a move, 4 x 4 samples otherwise; without
/// antialiasing, whether the pixel's center is inside.
fn coverage(matrix: &Matrix, inverse: &Matrix, translate_only: bool, anti_alias: bool, (w, h): (f32, f32), (x, y): (i32, i32)) -> f32 {
    if !anti_alias {
        if translate_only {
            // Skia fills an aliased rectangle between its edges rounded half up.
            let v = &inverse.values;
            let round = |e: f32| (e + 0.5).floor() as i32;
            let (left, top) = (-v[2], -v[5]);
            let inside = x >= round(left) && x < round(left + w) && y >= round(top) && y < round(top + h);
            return if inside { 1.0 } else { 0.0 };
        }
        let p = map_front(inverse, Point::new(x as f32 + 0.5, y as f32 + 0.5));
        return if p.is_some_and(|p| visible(matrix, p, w, h)) { 1.0 } else { 0.0 };
    }
    if translate_only {
        let v = &inverse.values;
        // The image rectangle in target space is (-tx .. w - tx) after inverting a pure move.
        let (left, top) = (-v[2], -v[5]);
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
        return overlap(x as f32, x as f32 + 1.0, left, left + w) * overlap(y as f32, y as f32 + 1.0, top, top + h);
    }
    let mut inside = 0;
    for j in 0..4 {
        for i in 0..4 {
            let p = map_front(inverse, Point::new(x as f32 + (i as f32 + 0.5) / 4.0, y as f32 + (j as f32 + 0.5) / 4.0));
            if p.is_some_and(|p| visible(matrix, p, w, h)) {
                inside += 1;
            }
        }
    }
    inside as f32 / 16.0
}

/// Draws `source` through `matrix` (source to target) onto `target` with Source Over, Mitchell-sampled, its edges
/// antialiased or not, optionally through a clip coverage mask of the target's size. A source that crosses the
/// perspective horizon is drawn where it is in front of it.
pub fn draw_image(target: &mut Pixmap, source: &Pixmap, matrix: &Matrix, clip: Option<&tiny_skia::Mask>, anti_alias: bool) {
    let Some(inverse) = invert(matrix) else { return };
    let (w, h) = (source.width() as f32, source.height() as f32);
    let (tw, th) = (target.width() as i32, target.height() as i32);
    let v = &matrix.values;
    let raw = [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)];
    let clipped = |p: &Point| v[6] * p.x + v[7] * p.y + v[8] <= W0_PLANE;
    if raw.iter().all(clipped) {
        return;
    }
    let behind = raw.iter().any(clipped);
    let (x0, x1, y0, y1) = if behind {
        // The corners do not bound the image across the horizon: look at the whole target.
        (0, tw, 0, th)
    } else {
        let corners = raw.map(|p| matrix.map_point(p));
        (
            (corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor() as i32).max(0),
            (corners.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil() as i32).min(tw),
            (corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor() as i32).max(0),
            (corners.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil() as i32).min(th),
        )
    };
    let v = &matrix.values;
    let translate_only = v[0] == 1.0 && v[1] == 0.0 && v[3] == 0.0 && v[4] == 1.0 && v[6] == 0.0 && v[7] == 0.0 && v[8] == 1.0;
    let data = target.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let mut cov = coverage(matrix, &inverse, translate_only, anti_alias, (w, h), (x, y));
            if let Some(mask) = clip {
                cov *= mask.data()[(y * tw + x) as usize] as f32 / 255.0;
            }
            if cov <= 0.0 {
                continue;
            }
            let Some(p) = map_front(&inverse, Point::new(x as f32 + 0.5, y as f32 + 0.5)) else { continue };
            let s = sample(source, p.x, p.y);
            let i = (y as usize * tw as usize + x as usize) * 4;
            let d = color::load(&data[i..i + 4]);
            let sa = s[3] * cov / 255.0;
            let mut out = [0u8; 4];
            for c in 0..4 {
                let dc = ((d >> [16, 8, 0, 24][c]) & 0xFF) as f32;
                out[c] = (s[c] * cov + dc * (1.0 - sa)).round().clamp(0.0, 255.0) as u8;
            }
            data[i..i + 4].copy_from_slice(&out);
        }
    }
}

/// The inverse of a 3 x 3 matrix, or `None` when it is singular.
pub fn invert(m: &Matrix) -> Option<Matrix> {
    let v = m.values.map(|x| x as f64);
    let det = v[0] * (v[4] * v[8] - v[5] * v[7]) - v[1] * (v[3] * v[8] - v[5] * v[6]) + v[2] * (v[3] * v[7] - v[4] * v[6]);
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let inv = [
        v[4] * v[8] - v[5] * v[7],
        v[2] * v[7] - v[1] * v[8],
        v[1] * v[5] - v[2] * v[4],
        v[5] * v[6] - v[3] * v[8],
        v[0] * v[8] - v[2] * v[6],
        v[2] * v[3] - v[0] * v[5],
        v[3] * v[7] - v[4] * v[6],
        v[1] * v[6] - v[0] * v[7],
        v[0] * v[4] - v[1] * v[3],
    ];
    Some(Matrix::new(inv.map(|x| (x / det) as f32)))
}
