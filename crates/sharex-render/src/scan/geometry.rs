//! The curve chopping the scan converters use, as Skia m119 has it (`SkGeometry.cpp`), in plain f32 without fused
//! multiply-adds (SkiaSharp's x64 build has none here).

use tiny_skia::Point;

pub fn pt(x: f32, y: f32) -> Point {
    Point::from_xy(x, y)
}

/// `set_point_length` (`SkPoint::setLength`, `setNormalize`): the vector scaled to `length` in doubles, or `None`
/// (Skia sets it to zero) when the result isn't finite or is zero.
pub(crate) fn set_length(x: f32, y: f32, length: f32) -> Option<Point> {
    let (xx, yy) = (x as f64, y as f64);
    let dmag = (xx * xx + yy * yy).sqrt();
    let dscale = length as f64 / dmag;
    let (x, y) = ((x as f64 * dscale) as f32, (y as f64 * dscale) as f32);
    if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
        return None;
    }
    Some(pt(x, y))
}

fn is_not_monotonic(a: f32, b: f32, c: f32) -> bool {
    let ab = a - b;
    let mut bc = b - c;
    if ab < 0.0 {
        bc = -bc;
    }
    ab == 0.0 || bc < 0.0
}

/// `valid_unit_divide`: `numer / denom` when it lies strictly between 0 and 1.
pub fn valid_unit_divide(mut numer: f32, mut denom: f32) -> Option<f32> {
    if numer < 0.0 {
        numer = -numer;
        denom = -denom;
    }
    if denom == 0.0 || numer == 0.0 || numer >= denom {
        return None;
    }
    let r = numer / denom;
    if r.is_nan() || r == 0.0 {
        return None;
    }
    Some(r)
}

/// `SkFindUnitQuadRoots`: the roots of `A t^2 + B t + C` strictly inside 0..1, sorted.
pub fn find_unit_quad_roots(a: f32, b: f32, c: f32, roots: &mut [f32; 2]) -> usize {
    if a == 0.0 {
        return match valid_unit_divide(-c, b) {
            Some(r) => {
                roots[0] = r;
                1
            }
            None => 0,
        };
    }
    let mut dr = b as f64 * b as f64 - 4.0 * a as f64 * c as f64;
    if dr < 0.0 {
        return 0;
    }
    dr = dr.sqrt();
    let r = dr as f32;
    if !r.is_finite() {
        return 0;
    }
    let q = if b < 0.0 { -(b - r) / 2.0 } else { -(b + r) / 2.0 };
    let mut n = 0;
    if let Some(t) = valid_unit_divide(q, a) {
        roots[n] = t;
        n += 1;
    }
    if let Some(t) = valid_unit_divide(c, q) {
        roots[n] = t;
        n += 1;
    }
    if n == 2 {
        if roots[0] > roots[1] {
            roots.swap(0, 1);
        } else if roots[0] == roots[1] {
            n -= 1;
        }
    }
    n
}

/// [`find_unit_quad_roots`] as a list.
pub(crate) fn unit_quad_roots(a: f32, b: f32, c: f32) -> Vec<f32> {
    let mut roots = [0.0; 2];
    let n = find_unit_quad_roots(a, b, c, &mut roots);
    roots[..n].to_vec()
}

/// `SkTPin(x, lo, hi)`: `std::max(lo, std::min(x, hi))` as C++ orders them.
fn pin(x: f32, lo: f32, hi: f32) -> f32 {
    let x = if hi < x { hi } else { x };
    if lo < x { x } else { lo }
}

/// `solve_cubic_poly`: the roots of `coeff[0] t³ + ... + coeff[3]`, pinned to [0, 1], sorted and without repeats.
fn solve_cubic_poly(coeff: [f32; 4]) -> Vec<f32> {
    if coeff[0].abs() <= 1.0 / 4096.0 {
        return unit_quad_roots(coeff[1], coeff[2], coeff[3]);
    }
    let inva = 1.0 / coeff[0];
    let a = coeff[1] * inva;
    let b = coeff[2] * inva;
    let c = coeff[3] * inva;
    let q = (a * a - b * 3.0) / 9.0;
    let r = (2.0 * a * a * a - 9.0 * a * b + 27.0 * c) / 54.0;
    let q3 = q * q * q;
    let r2_minus_q3 = r * r - q3;
    let adiv3 = a / 3.0;
    // `SK_ScalarPI`, 3.14159265f.
    const PI: f32 = std::f32::consts::PI;
    if r2_minus_q3 < 0.0 {
        let theta = pin(r / q3.sqrt(), -1.0, 1.0).acos();
        let neg2_root_q = -2.0 * q.sqrt();
        let mut t = [
            pin(neg2_root_q * (theta / 3.0).cos() - adiv3, 0.0, 1.0),
            pin(neg2_root_q * ((theta + 2.0 * PI) / 3.0).cos() - adiv3, 0.0, 1.0),
            pin(neg2_root_q * ((theta - 2.0 * PI) / 3.0).cos() - adiv3, 0.0, 1.0),
        ];
        // `bubble_sort` and `collaps_duplicates`.
        for i in (1..3).rev() {
            for j in (1..=i).rev() {
                if t[j] < t[j - 1] {
                    t.swap(j, j - 1);
                }
            }
        }
        let mut out = t.to_vec();
        out.dedup_by(|b, a| a == b);
        out
    } else {
        let mut a_ = r.abs() + r2_minus_q3.sqrt();
        a_ = a_.powf(0.3333333);
        if r > 0.0 {
            a_ = -a_;
        }
        if a_ != 0.0 {
            a_ += q / a_;
        }
        vec![pin(a_ - adiv3, 0.0, 1.0)]
    }
}

/// `formulate_F1DotF2` for one coordinate.
fn f1_dot_f2(p0: f32, p1: f32, p2: f32, p3: f32) -> [f32; 4] {
    let a = p1 - p0;
    let b = p2 - 2.0 * p1 + p0;
    let c = p3 + 3.0 * (p1 - p2) - p0;
    [c * c, 3.0 * b * c, 2.0 * b * b + c * a, a * b]
}

/// `SkFindCubicMaxCurvature`.
pub(crate) fn find_cubic_max_curvature(src: &[Point; 4]) -> Vec<f32> {
    let mut cx = f1_dot_f2(src[0].x, src[1].x, src[2].x, src[3].x);
    let cy = f1_dot_f2(src[0].y, src[1].y, src[2].y, src[3].y);
    for i in 0..4 {
        cx[i] += cy[i];
    }
    solve_cubic_poly(cx)
}

fn interp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `SkChopQuadAt`.
pub fn chop_quad_at(src: &[Point; 3], t: f32) -> [Point; 5] {
    let p01 = pt(interp(src[0].x, src[1].x, t), interp(src[0].y, src[1].y, t));
    let p12 = pt(interp(src[1].x, src[2].x, t), interp(src[1].y, src[2].y, t));
    [src[0], p01, pt(interp(p01.x, p12.x, t), interp(p01.y, p12.y, t)), p12, src[2]]
}

/// `SkChopQuadAtYExtrema`: one or two quads monotonic in y in `dst`, returning 0 or 1.
pub fn chop_quad_at_y_extrema(src: &[Point; 3], dst: &mut [Point; 5]) -> usize {
    let (a, mut b, c) = (src[0].y, src[1].y, src[2].y);
    if is_not_monotonic(a, b, c) {
        if let Some(t) = valid_unit_divide(a - b, a - b - b + c) {
            *dst = chop_quad_at(src, t);
            dst[1].y = dst[2].y;
            dst[3].y = dst[2].y;
            return 1;
        }
        b = if (a - b).abs() < (b - c).abs() { a } else { c };
    }
    dst[0] = pt(src[0].x, a);
    dst[1] = pt(src[1].x, b);
    dst[2] = pt(src[2].x, c);
    0
}

/// `SkChopQuadAtXExtrema`.
pub fn chop_quad_at_x_extrema(src: &[Point; 3], dst: &mut [Point; 5]) -> usize {
    let (a, mut b, c) = (src[0].x, src[1].x, src[2].x);
    if is_not_monotonic(a, b, c) {
        if let Some(t) = valid_unit_divide(a - b, a - b - b + c) {
            *dst = chop_quad_at(src, t);
            dst[1].x = dst[2].x;
            dst[3].x = dst[2].x;
            return 1;
        }
        b = if (a - b).abs() < (b - c).abs() { a } else { c };
    }
    dst[0] = pt(a, src[0].y);
    dst[1] = pt(b, src[1].y);
    dst[2] = pt(c, src[2].y);
    0
}

/// `SkFindCubicExtrema`.
fn find_cubic_extrema(a: f32, b: f32, c: f32, d: f32, t: &mut [f32; 2]) -> usize {
    let na = d - a + 3.0 * (b - c);
    let nb = 2.0 * (a - b - b + c);
    let nc = b - a;
    find_unit_quad_roots(na, nb, nc, t)
}

/// `unchecked_mix`: `(b - a) * t + a`.
fn mix(a: f32, b: f32, t: f32) -> f32 {
    (b - a) * t + a
}

fn mix_pt(a: Point, b: Point, t: f32) -> Point {
    pt(mix(a.x, b.x, t), mix(a.y, b.y, t))
}

/// `SkChopCubicAt(src, dst[7], t)`.
pub fn chop_cubic_at(src: &[Point; 4], t: f32) -> [Point; 7] {
    if t == 1.0 {
        return [src[0], src[1], src[2], src[3], src[3], src[3], src[3]];
    }
    let ab = mix_pt(src[0], src[1], t);
    let bc = mix_pt(src[1], src[2], t);
    let cd = mix_pt(src[2], src[3], t);
    let abc = mix_pt(ab, bc, t);
    let bcd = mix_pt(bc, cd, t);
    let abcd = mix_pt(abc, bcd, t);
    [src[0], ab, abc, abcd, bcd, cd, src[3]]
}

/// `SkChopCubicAt(src, dst[10], t0, t1)`: both chops of the original cubic at once, then the middle piece between them.
fn chop_cubic_at2(src: &[Point; 4], t0: f32, t1: f32) -> [Point; 10] {
    if t1 == 1.0 {
        let a = chop_cubic_at(src, t0);
        return [a[0], a[1], a[2], a[3], a[4], a[5], a[6], src[3], src[3], src[3]];
    }
    let lanes = |t: f32| {
        let ab = mix_pt(src[0], src[1], t);
        let bc = mix_pt(src[1], src[2], t);
        let cd = mix_pt(src[2], src[3], t);
        let abc = mix_pt(ab, bc, t);
        let bcd = mix_pt(bc, cd, t);
        (ab, bc, cd, abc, bcd, mix_pt(abc, bcd, t))
    };
    let (ab0, _, _, abc0, bcd0, abcd0) = lanes(t0);
    let (_, _, cd1, abc1, bcd1, abcd1) = lanes(t1);
    // `middle = unchecked_mix(abc, bcd, shuffle<2,3,0,1>(T))`: lane 0 mixes t0's abc/bcd at t1, lane 1 t1's at t0.
    let middle0 = mix_pt(abc0, bcd0, t1);
    let middle1 = mix_pt(abc1, bcd1, t0);
    [src[0], ab0, abc0, abcd0, middle0, middle1, abcd1, bcd1, cd1, src[3]]
}

/// `SkChopCubicAt(src, dst, tValues, count)`, for up to two sorted t values.
fn chop_cubic_at_values(src: &[Point; 4], t: &[f32]) -> [Point; 10] {
    let mut dst = [Point::zero(); 10];
    match t.len() {
        0 => dst[..4].copy_from_slice(src),
        1 => dst[..7].copy_from_slice(&chop_cubic_at(src, t[0])),
        _ => dst = chop_cubic_at2(src, t[0], t[1]),
    }
    dst
}

/// `SkChopCubicAt(src, dst, tValues, count)` for any number of sorted t values: two chops at a time, each pair after
/// the first rescaled to the cubic that's left. The cubics share their ends: `3 * count + 4` points.
pub fn chop_cubic_at_many(src: &[Point; 4], t: &[f32]) -> Vec<Point> {
    let mut dst = vec![Point::zero(); 3 * t.len() + 4];
    if t.is_empty() {
        dst.copy_from_slice(src);
        return dst;
    }
    // `skvx::pin`.
    let pin = |v: f32| pin(v, 0.0, 1.0);
    let mut cur = *src;
    let mut at = 0;
    let mut i = 0;
    while i + 1 < t.len() {
        let (mut t0, mut t1) = (t[i], t[i + 1]);
        if i != 0 {
            let last = t[i - 1];
            (t0, t1) = (pin((t0 - last) / (1.0 - last)), pin((t1 - last) / (1.0 - last)));
        }
        let piece = chop_cubic_at2(&cur, t0, t1);
        dst[at..at + 10].copy_from_slice(&piece);
        cur = [piece[6], piece[7], piece[8], piece[9]];
        at += 6;
        i += 2;
    }
    if i < t.len() {
        let mut t0 = t[i];
        if i != 0 {
            let last = t[i - 1];
            t0 = pin((t0 - last) / (1.0 - last));
        }
        dst[at..at + 7].copy_from_slice(&chop_cubic_at(&cur, t0));
    }
    dst
}

/// `SkChopCubicAtYExtrema`.
pub fn chop_cubic_at_y_extrema(src: &[Point; 4], dst: &mut [Point; 10]) -> usize {
    let mut t = [0.0; 2];
    let n = find_cubic_extrema(src[0].y, src[1].y, src[2].y, src[3].y, &mut t);
    *dst = chop_cubic_at_values(src, &t[..n]);
    if n > 0 {
        dst[2].y = dst[3].y;
        dst[4].y = dst[3].y;
        if n == 2 {
            dst[5].y = dst[6].y;
            dst[7].y = dst[6].y;
        }
    }
    n
}

/// `SkChopCubicAtXExtrema`.
pub fn chop_cubic_at_x_extrema(src: &[Point; 4], dst: &mut [Point; 10]) -> usize {
    let mut t = [0.0; 2];
    let n = find_cubic_extrema(src[0].x, src[1].x, src[2].x, src[3].x, &mut t);
    *dst = chop_cubic_at_values(src, &t[..n]);
    if n > 0 {
        dst[2].x = dst[3].x;
        dst[4].x = dst[3].x;
        if n == 2 {
            dst[5].x = dst[6].x;
            dst[7].x = dst[6].x;
        }
    }
    n
}
