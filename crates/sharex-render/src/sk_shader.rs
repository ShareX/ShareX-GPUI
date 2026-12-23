//! Gradient shaders as SkiaSharp's Skia (m119) evaluates them, so effects that draw gradients with
//! [`crate::sk_canvas::Canvas`] match the C# editor's pixel for pixel.
//!
//! `SKShader.CreateLinearGradient` and `CreateRadialGradient` with `SKColor`s build an `SkLinearGradient` or
//! `SkRadialGradient` (`SkGradientShader::MakeLinear`, `MakeRadial`): the colours as floats (`SkColorConverter`, each
//! byte times `1 / 255`), interpolated unpremultiplied in the destination's colour space (an `SKBitmap` has none, so
//! no conversion), the stops fixed up by `SkGradientBaseShader`'s constructor (an implicit first and last stop where the
//! positions don't start at 0 or end at 1, positions pinned to be monotonic and within 0 to 1, and positions that are
//! evenly spaced dropped) after `ColorStopOptimizer`.
//!
//! A shader always draws through the raster pipeline (`SkRasterPipelineBlitter`), built by
//! `SkGradientBaseShader::appendStages`: `seed_shader` (the pixel centre), the matrix from device to the gradient's
//! unit space (`pts_to_unit_matrix` or `rad_to_unit_matrix`, as `SkRasterPipeline::append_matrix` picks a stage for it
//! by its type), `xy_to_radius` for a radial gradient, the tile mode (`clamp_x_1` only when the stops are evenly
//! spaced), then `evenly_spaced_2_stop_gradient`, `evenly_spaced_gradient` or `gradient` with each interval's factor
//! and bias as `AppendGradientFillStages` works them out, and `premul` unless every colour is opaque.
//!
//! On a premultiplied 8-bit bitmap every one of those stages has a 16-bit version, so the pipeline runs in `lowp`: the
//! coordinates and the colour in floats, rounded to 0 to 255 by `round_F_to_U16`, then `premul` with
//! `div255_accurate`. On an unpremultiplied bitmap it runs in `highp` floats throughout.
//!
//! Skia's `mad` in `lowp` is `f * m + a`, which the compiler may or may not fuse; [`LOWP_FMA`] records which matches
//! SkiaSharp (it doesn't fuse). In `highp` its AVX2 build calls `_mm256_fmadd_ps` (fused).
//!
//! Not covered: sweep and two-point conical gradients, the decal tile mode, local matrices, and drawing under a
//! canvas matrix (no effect draws a gradient that way).

/// Whether `lowp`'s multiply-adds (`mad`, and `x * 255 + 0.5` in `round_F_to_U16`, `x * x + y * y` in
/// `xy_to_radius`) are fused. Measured against SkiaSharp on x64 (the AVX2 `HSW` stages): they are not. Fused, Glare
/// at its defaults has two pixels a level off; unfused, it matches exactly.
pub const LOWP_FMA: bool = false;

/// `SkTileMode` (`SKShaderTileMode`) without `kDecal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileMode {
    Clamp,
    Repeat,
    Mirror,
}

/// An affine `SkMatrix`: `x' = x * sx + y * kx + tx`, `y' = x * ky + y * sy + ty`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub sx: f32,
    pub kx: f32,
    pub tx: f32,
    pub ky: f32,
    pub sy: f32,
    pub ty: f32,
}

const TRANSLATE_MASK: u8 = 1;
const SCALE_MASK: u8 = 2;
const AFFINE_MASK: u8 = 4;

impl Matrix {
    pub const IDENTITY: Matrix = Matrix { sx: 1.0, kx: 0.0, tx: 0.0, ky: 0.0, sy: 1.0, ty: 0.0 };

    /// `SkMatrix::computeTypeMask` without perspective (and without `kRectStaysRect`).
    fn type_mask(&self) -> u8 {
        let mut mask = 0;
        if self.tx != 0.0 || self.ty != 0.0 {
            mask |= TRANSLATE_MASK;
        }
        if self.kx != 0.0 || self.ky != 0.0 {
            mask |= AFFINE_MASK | SCALE_MASK;
        } else if self.sx != 1.0 || self.sy != 1.0 {
            mask |= SCALE_MASK;
        }
        mask
    }

    /// `SkMatrix::setConcat(a, b)`: `a * b`, the general case's sums of two products in doubles (`muladdmul`).
    pub fn concat(a: &Matrix, b: &Matrix) -> Matrix {
        let (at, bt) = (a.type_mask(), b.type_mask());
        if at == 0 {
            return *b;
        }
        if bt == 0 {
            return *a;
        }
        if (at | bt) & AFFINE_MASK == 0 {
            return Matrix { sx: a.sx * b.sx, kx: 0.0, tx: a.sx * b.tx + a.tx, ky: 0.0, sy: a.sy * b.sy, ty: a.sy * b.ty + a.ty };
        }
        let mam = |p: f32, q: f32, r: f32, s: f32| (p as f64 * q as f64 + r as f64 * s as f64) as f32;
        Matrix {
            sx: mam(a.sx, b.sx, a.kx, b.ky),
            kx: mam(a.sx, b.kx, a.kx, b.sy),
            tx: mam(a.sx, b.tx, a.kx, b.ty) + a.tx,
            ky: mam(a.ky, b.sx, a.sy, b.ky),
            sy: mam(a.ky, b.kx, a.sy, b.sy),
            ty: mam(a.ky, b.tx, a.sy, b.ty) + a.ty,
        }
    }

    /// `SkMatrix::invert`: none when the matrix is singular or its inverse isn't finite.
    pub fn invert(&self) -> Option<Matrix> {
        let mask = self.type_mask();
        if mask == 0 {
            return Some(Matrix::IDENTITY);
        }
        if mask & AFFINE_MASK == 0 {
            if mask & SCALE_MASK == 0 {
                return Some(Matrix { tx: -self.tx, ty: -self.ty, ..Matrix::IDENTITY });
            }
            let (ix, iy) = (1.0 / self.sx, 1.0 / self.sy);
            if !ix.is_finite() || !iy.is_finite() {
                return None;
            }
            return Some(Matrix { sx: ix, kx: 0.0, tx: -self.tx * ix, ky: 0.0, sy: iy, ty: -self.ty * iy });
        }
        // `sk_inv_determinant`: nothing when the determinant, as a float, is within the cube of
        // `SK_ScalarNearlyZero` of 0.
        let det = self.sx as f64 * self.sy as f64 - self.kx as f64 * self.ky as f64;
        let tol = 1.0f32 / 4096.0;
        if (det as f32).abs() <= tol * tol * tol {
            return None;
        }
        let inv = 1.0 / det;
        let (sx, kx, tx, ky, sy, ty) = (self.sx as f64, self.kx as f64, self.tx as f64, self.ky as f64, self.sy as f64, self.ty as f64);
        let m = Matrix {
            sx: (sy * inv) as f32,
            kx: (-(self.kx) as f64 * inv) as f32,
            tx: ((kx * ty - sy * tx) * inv) as f32,
            ky: (-(self.ky) as f64 * inv) as f32,
            sy: (sx * inv) as f32,
            ty: ((ky * tx - sx * ty) * inv) as f32,
        };
        [m.sx, m.kx, m.tx, m.ky, m.sy, m.ty].iter().all(|v| v.is_finite()).then_some(m)
    }

    /// `SkMatrix::postScale(s, s)`: the scale matrix concatenated in front; every entry is scaled alike.
    fn post_scale(&mut self, s: f32) {
        if s == 1.0 {
            return;
        }
        *self = Matrix::concat(&Matrix { sx: s, sy: s, ..Matrix::IDENTITY }, self);
    }
}

/// `pts_to_unit_matrix` (`SkLinearGradient.cpp`): maps `p0` to (0, 0) and `p1` to (1, 0).
fn pts_to_unit(p0: (f32, f32), p1: (f32, f32)) -> Matrix {
    let (vx, vy) = (p1.0 - p0.0, p1.1 - p0.1);
    let mag = point_length(vx, vy);
    let inv = if mag != 0.0 { 1.0 / mag } else { 0.0 };
    let (vx, vy) = (vx * inv, vy * inv);
    // `setSinCos(-vec.fY, vec.fX, pts[0].fX, pts[0].fY)`, its translation by `sdot` in floats.
    let (sin, cos, px, py) = (-vy, vx, p0.0, p0.1);
    let one_minus_cos = 1.0 - cos;
    let mut m = Matrix { sx: cos, kx: -sin, tx: sin * py + one_minus_cos * px, ky: sin, sy: cos, ty: -sin * px + one_minus_cos * py };
    // `postTranslate(-pts[0].fX, -pts[0].fY)`.
    m.tx += -px;
    m.ty += -py;
    m.post_scale(inv);
    m
}

/// `rad_to_unit_matrix` (`SkRadialGradient.cpp`): maps the centre to (0, 0) and the radius to 1.
fn rad_to_unit(center: (f32, f32), radius: f32) -> Matrix {
    let mut m = Matrix { tx: -center.0, ty: -center.1, ..Matrix::IDENTITY };
    m.post_scale(1.0 / radius);
    m
}

/// `SkPoint::Length`: in floats, or doubles when the square overflows.
fn point_length(dx: f32, dy: f32) -> f32 {
    let mag2 = dx * dx + dy * dy;
    if mag2.is_finite() {
        mag2.sqrt()
    } else {
        ((dx as f64 * dx as f64 + dy as f64 * dy as f64).sqrt()) as f32
    }
}

/// `SkScalarNearlyEqual` with the default tolerance.
fn nearly_equal(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0 / 4096.0
}

type Rgba = [f32; 4];

/// `SkColorConverter`: a straight `SKColor` as floats.
fn color4f(c: [u8; 4]) -> Rgba {
    const ONE_OVER_255: f32 = 1.0 / 255.0;
    c.map(|v| v as f32 * ONE_OVER_255)
}

/// The colour stage `AppendGradientFillStages` picks, with each interval's factor and bias.
#[derive(Clone, Debug)]
enum Fill {
    /// `evenly_spaced_2_stop_gradient`: `t * f + b`.
    TwoStop { f: Rgba, b: Rgba },
    /// `evenly_spaced_gradient`: interval `trunc(t * (n - 1))`, the last a constant.
    Even { fs: Vec<Rgba>, bs: Vec<Rgba> },
    /// `gradient`: interval the count of `ts[1..]` at or below `t`, the first and last constants.
    Stops { ts: Vec<f32>, fs: Vec<Rgba>, bs: Vec<Rgba> },
}

/// Which matrix stage `SkRasterPipeline::append_matrix` appends.
#[derive(Clone, Copy, Debug)]
enum MatrixStage {
    Identity,
    Translate(f32, f32),
    ScaleTranslate(f32, f32, f32, f32),
    Affine(Matrix),
}

#[derive(Clone, Debug)]
struct Gradient {
    radial: bool,
    matrix: MatrixStage,
    tile: TileMode,
    /// `clamp_x_1`: clamp mode with evenly spaced stops.
    clamp_t: bool,
    fill: Fill,
    /// Every colour opaque (`fColorsAreOpaque`): no `premul` stage, and the shader is opaque.
    opaque: bool,
}

/// A shader for [`crate::sk_canvas::Canvas`]'s shader draws: a gradient, or the solid colour Skia falls back to for a
/// gradient with one colour or a degenerate shape (`SkShaders::Color`).
#[derive(Clone, Debug)]
pub struct Shader(Inner);

#[derive(Clone, Debug)]
enum Inner {
    Gradient(Gradient),
    /// A straight colour.
    Color(Rgba),
}

/// `kDegenerateThreshold`.
const DEGENERATE: f32 = 1.0 / (1 << 15) as f32;

impl Shader {
    /// `SKShader.CreateLinearGradient(p0, p1, colors, positions, tile)`: none where Skia returns no shader (no
    /// colours, mismatched positions, or a length that isn't finite).
    pub fn linear(p0: (f32, f32), p1: (f32, f32), colors: &[[u8; 4]], positions: Option<&[f32]>, tile: TileMode) -> Option<Shader> {
        let len = point_length(p1.0 - p0.0, p1.1 - p0.1);
        if !len.is_finite() {
            return None;
        }
        Self::make(colors, positions, tile, len.abs() <= DEGENERATE, false, || pts_to_unit(p0, p1))
    }

    /// `SKShader.CreateRadialGradient(center, radius, colors, positions, tile)`: none for a negative radius.
    pub fn radial(center: (f32, f32), radius: f32, colors: &[[u8; 4]], positions: Option<&[f32]>, tile: TileMode) -> Option<Shader> {
        if radius < 0.0 {
            return None;
        }
        Self::make(colors, positions, tile, radius.abs() <= DEGENERATE, true, || rad_to_unit(center, radius))
    }

    fn make(colors: &[[u8; 4]], positions: Option<&[f32]>, tile: TileMode, degenerate: bool, radial: bool, to_unit: impl FnOnce() -> Matrix) -> Option<Shader> {
        if colors.is_empty() || positions.is_some_and(|p| p.len() != colors.len()) {
            return None;
        }
        let colors: Vec<Rgba> = colors.iter().map(|&c| color4f(c)).collect();
        if colors.len() == 1 {
            return Some(Shader(Inner::Color(colors[0])));
        }
        if degenerate {
            // `MakeDegenerateGradient`: the last colour when clamped, else the average.
            return Some(Shader(Inner::Color(match tile {
                TileMode::Clamp => colors[colors.len() - 1],
                _ => average_color(&colors, positions),
            })));
        }
        // `ColorStopOptimizer`: three stops at 0, 0, 1 or 0, 1, 1 that are really two.
        let (mut colors, mut positions) = (colors.as_slice(), positions);
        if let Some(p) = positions.filter(|p| p.len() == 3) {
            let wraps = tile != TileMode::Clamp;
            if nearly_equal(p[0], 0.0) && nearly_equal(p[1], 0.0) && nearly_equal(p[2], 1.0) {
                if wraps || colors[0] == colors[1] {
                    colors = &colors[1..];
                    positions = Some(&p[1..]);
                }
            } else if nearly_equal(p[0], 0.0) && nearly_equal(p[1], 1.0) && nearly_equal(p[2], 1.0) && (wraps || colors[1] == colors[2]) {
                colors = &colors[..2];
                positions = Some(&p[..2]);
            }
        }
        let (colors, positions) = fix_stops(colors, positions);
        let opaque = colors.iter().all(|c| c[3] == 1.0);
        let fill = fill_stages(&colors, positions.as_deref());
        let total = to_unit();
        let matrix = match total.type_mask() {
            0 => MatrixStage::Identity,
            TRANSLATE_MASK => MatrixStage::Translate(total.tx, total.ty),
            m if m & AFFINE_MASK == 0 => MatrixStage::ScaleTranslate(total.sx, total.sy, total.tx, total.ty),
            _ => MatrixStage::Affine(total),
        };
        Some(Shader(Inner::Gradient(Gradient { radial, matrix, tile, clamp_t: tile == TileMode::Clamp && positions.is_none(), fill, opaque })))
    }

    /// `SkShaderBase::isOpaque`: every colour opaque.
    pub fn is_opaque(&self) -> bool {
        match &self.0 {
            Inner::Gradient(g) => g.opaque,
            Inner::Color(c) => c[3] == 1.0,
        }
    }

    /// The premultiplied colour at device pixel (`x`, `y`) as the 16-bit pipeline makes it, 0 to 255 per channel,
    /// with the paint's `alpha` applied (`scale_1_float`) and `clamp_01`.
    pub(crate) fn lowp(&self, x: i32, y: i32, alpha: u8) -> [u16; 4] {
        let div255 = |v: u32| ((v + 255) >> 8) as u16;
        let c = match &self.0 {
            Inner::Gradient(g) => g.lowp(x, y),
            // A constant colour is folded into a `uniform_color` (`SkRasterPipeline::append_constant_color`), after
            // the paint's alpha and the clamp, in floats.
            Inner::Color(_) => return self.constant(alpha).map(|v| (v * 255.0 + 0.5) as u16),
        };
        if alpha == 255 {
            return c;
        }
        // `from_float(alpha / 255)` gives back `alpha`.
        c.map(|v| div255(v as u32 * alpha as u32))
    }

    /// The premultiplied colour at device pixel (`x`, `y`) as the float pipeline makes it, with the paint's `alpha`
    /// applied and `clamp_01`.
    pub(crate) fn highp(&self, x: i32, y: i32, alpha: u8) -> [f32; 4] {
        let c = match &self.0 {
            Inner::Gradient(g) => g.highp(x, y),
            Inner::Color(_) => return self.constant(alpha),
        };
        let paint = alpha as f32 * (1.0 / 255.0);
        let c = if alpha == 255 { c } else { c.map(|v| v * paint) };
        c.map(|v| v.clamp(0.0, 1.0))
    }

    /// A solid colour's premultiplied floats with the paint's `alpha`, clamped.
    fn constant(&self, alpha: u8) -> [f32; 4] {
        let Inner::Color(c) = &self.0 else { unreachable!("a solid colour") };
        let paint = alpha as f32 * (1.0 / 255.0);
        let pm = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        let pm = if alpha == 255 { pm } else { pm.map(|v| v * paint) };
        pm.map(|v| v.clamp(0.0, 1.0))
    }
}

/// `average_gradient_color`, for a degenerate gradient that repeats or mirrors.
fn average_color(colors: &[Rgba], pos: Option<&[f32]>) -> Rgba {
    let n = colors.len();
    let mut blend = [0.0f32; 4];
    let add = |blend: &mut Rgba, w: f32, c: &Rgba| {
        for k in 0..4 {
            blend[k] += w * c[k];
        }
    };
    for i in 0..n - 1 {
        let (c0, c1) = (colors[i], colors[i + 1]);
        let w = match pos {
            Some(pos) => {
                let p0 = pos[i].clamp(0.0, 1.0);
                let p1 = pos[i + 1].max(p0).min(1.0);
                if i == 0 && p0 > 0.0 {
                    add(&mut blend, p0, &colors[0]);
                }
                if i == n - 2 && p1 < 1.0 {
                    add(&mut blend, 1.0 - p1, &colors[n - 1]);
                }
                p1 - p0
            }
            None => 1.0 / (n - 1) as f32,
        };
        let sum = [c1[0] + c0[0], c1[1] + c0[1], c1[2] + c0[2], c1[3] + c0[3]];
        add(&mut blend, 0.5 * w, &sum);
    }
    blend
}

/// `SkGradientBaseShader`'s constructor: implicit first and last stops where the positions don't start at 0 or end
/// at 1, the positions forced to start at 0, pinned to be monotonic within 0 to 1, and dropped when evenly spaced.
#[allow(clippy::needless_range_loop)]
fn fix_stops(colors: &[Rgba], positions: Option<&[f32]>) -> (Vec<Rgba>, Option<Vec<f32>>) {
    let Some(pos) = positions else { return (colors.to_vec(), None) };
    let count = colors.len();
    let first_implicit = pos[0] != 0.0;
    let last_implicit = pos[count - 1] != 1.0;
    let mut out = Vec::with_capacity(count + 2);
    if first_implicit {
        out.push(colors[0]);
    }
    out.extend_from_slice(colors);
    if last_implicit {
        out.push(colors[count - 1]);
    }
    let mut ps = Vec::with_capacity(out.len());
    let mut prev = 0.0f32;
    ps.push(prev);
    let start = if first_implicit { 0 } else { 1 };
    let end = count + last_implicit as usize;
    let mut uniform = true;
    let step = pos[start] - prev;
    for i in start..end {
        // `SkTPin(pos, prev, 1)`; the last implicit stop is at 1.
        let curr = if i == count { 1.0 } else { pin(pos[i], prev, 1.0) };
        uniform &= nearly_equal(step, curr - prev);
        prev = curr;
        ps.push(curr);
    }
    (out, (!uniform).then_some(ps))
}

/// `SkTPin(x, lo, hi)`: `max(lo, min(x, hi))` as `std::max(lo, std::min(x, hi))` evaluates it.
fn pin(x: f32, lo: f32, hi: f32) -> f32 {
    let m = if hi < x { hi } else { x };
    if lo < m {
        m
    } else {
        lo
    }
}

/// `AppendGradientFillStages`.
fn fill_stages(colors: &[Rgba], positions: Option<&[f32]>) -> Fill {
    let count = colors.len();
    let sub = |a: Rgba, b: Rgba| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    let Some(pos) = positions else {
        if count == 2 {
            return Fill::TwoStop { f: sub(colors[1], colors[0]), b: colors[0] };
        }
        // `init_stop_evenly`.
        let gap = (count - 1) as f32;
        let (mut fs, mut bs) = (Vec::with_capacity(count), Vec::with_capacity(count));
        for i in 0..count - 1 {
            let (l, r) = (colors[i], colors[i + 1]);
            let f = sub(r, l).map(|v| v * gap);
            let at = i as f32 / gap;
            fs.push(f);
            bs.push([l[0] - f[0] * at, l[1] - f[1] * at, l[2] - f[2] * at, l[3] - f[3] * at]);
        }
        fs.push([0.0; 4]);
        bs.push(colors[count - 1]);
        return Fill::Even { fs, bs };
    };
    // The implicit stops are dropped again where the search handles them.
    let (first, last) = if count > 2 {
        (if colors[0] != colors[1] { 0 } else { 1 }, if colors[count - 2] != colors[count - 1] { count - 1 } else { count - 2 })
    } else {
        (0, 1)
    };
    let (mut ts, mut fs, mut bs) = (vec![0.0f32], vec![[0.0f32; 4]], vec![colors[first]]);
    let (mut t_l, mut c_l) = (pos[first], colors[first]);
    for i in first..last {
        let (t_r, c_r) = (pos[i + 1], colors[i + 1]);
        if t_l < t_r {
            // `init_stop_pos`.
            let d = t_r - t_l;
            let f = sub(c_r, c_l).map(|v| v / d);
            ts.push(t_l);
            fs.push(f);
            bs.push([c_l[0] - f[0] * t_l, c_l[1] - f[1] * t_l, c_l[2] - f[2] * t_l, c_l[3] - f[3] * t_l]);
        }
        t_l = t_r;
        c_l = c_r;
    }
    ts.push(t_l);
    fs.push([0.0; 4]);
    bs.push(c_l);
    Fill::Stops { ts, fs, bs }
}

/// `mad` as the pipeline computes it: fused, or a product rounded before the sum.
fn mad(fused: bool, f: f32, m: f32, a: f32) -> f32 {
    if fused {
        f.mul_add(m, a)
    } else {
        f * m + a
    }
}

/// `min(max(0, v), 1)` as the pipeline's `if_then_else` selects evaluate it (a NaN goes to 0).
fn clamp01(v: f32) -> f32 {
    let m = if 0.0 < v { v } else { 0.0 };
    if m < 1.0 {
        m
    } else {
        1.0
    }
}

impl Gradient {
    /// The coordinate the colour stage reads: the pixel centre mapped to unit space, made a radius for a radial
    /// gradient, and tiled.
    fn t(&self, x: i32, y: i32, fused: bool, radius_fused: bool) -> f32 {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (x, y) = match self.matrix {
            MatrixStage::Identity => (x, y),
            MatrixStage::Translate(tx, ty) => (x + tx, y + ty),
            MatrixStage::ScaleTranslate(sx, sy, tx, ty) => (mad(fused, x, sx, tx), mad(fused, y, sy, ty)),
            MatrixStage::Affine(m) => (mad(fused, x, m.sx, mad(fused, y, m.kx, m.tx)), mad(fused, x, m.ky, mad(fused, y, m.sy, m.ty))),
        };
        let t = if self.radial { mad(radius_fused, x, x, y * y).sqrt() } else { x };
        match self.tile {
            TileMode::Clamp if self.clamp_t => clamp01(t),
            TileMode::Clamp => t,
            TileMode::Repeat => clamp01(t - t.floor()),
            TileMode::Mirror => clamp01(((t - 1.0) - 2.0 * ((t - 1.0) * 0.5).floor() - 1.0).abs()),
        }
    }

    /// The colour stage's factor and bias for `t`.
    fn interval(&self, t: f32) -> (Rgba, Rgba) {
        match &self.fill {
            Fill::TwoStop { f, b } => (*f, *b),
            Fill::Even { fs, bs } => {
                let i = ((t * (fs.len() - 1) as f32) as i32 as u32 as usize).min(fs.len() - 1);
                (fs[i], bs[i])
            }
            Fill::Stops { ts, fs, bs } => {
                let i = ts[1..].iter().filter(|&&s| t >= s).count();
                (fs[i], bs[i])
            }
        }
    }

    fn lowp(&self, x: i32, y: i32) -> [u16; 4] {
        let t = self.t(x, y, LOWP_FMA, LOWP_FMA);
        let (f, b) = self.interval(t);
        let c: Rgba = std::array::from_fn(|k| mad(LOWP_FMA, t, f[k], b[k]));
        // `round_F_to_U16`: colours clamped, alpha assumed in range.
        let round = |v: f32| mad(LOWP_FMA, v, 255.0, 0.5) as u16;
        let mut out = [round(clamp01(c[0])), round(clamp01(c[1])), round(clamp01(c[2])), round(c[3])];
        if !self.opaque {
            // `premul`: `div255_accurate`.
            let a = out[3] as u32;
            for v in &mut out[..3] {
                let p = *v as u32 * a + 128;
                *v = ((p + (p >> 8)) >> 8) as u16;
            }
        }
        out
    }

    fn highp(&self, x: i32, y: i32) -> [f32; 4] {
        // `xy_to_radius` squares into two values before summing them: nothing to fuse.
        let t = self.t(x, y, true, false);
        let (f, b) = self.interval(t);
        let c: Rgba = std::array::from_fn(|k| t.mul_add(f[k], b[k]));
        if self.opaque {
            c
        } else {
            [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(s: &Shader) -> &Fill {
        let Inner::Gradient(g) = &s.0 else { panic!("a gradient") };
        &g.fill
    }

    #[test]
    fn a_two_stop_linear_gradient_runs_from_one_colour_to_the_other() {
        let s = Shader::linear((0.0, 0.0), (10.0, 0.0), &[[255, 0, 0, 255], [0, 0, 255, 255]], None, TileMode::Clamp).unwrap();
        assert!(s.is_opaque());
        assert!(matches!(stops(&s), Fill::TwoStop { .. }));
        // Pixel 0's centre is at t = 0.05: 255 * 0.95 + 0.5 = 242.75.
        assert_eq!(s.lowp(0, 0, 255), [242, 0, 13, 255]);
        assert_eq!(s.lowp(4, 3, 255), [140, 0, 115, 255]);
        // Clamped either side.
        assert_eq!(s.lowp(-5, 0, 255), [255, 0, 0, 255]);
        assert_eq!(s.lowp(30, 0, 255), [0, 0, 255, 255]);
        // The paint's alpha scales the premultiplied colour.
        assert_eq!(s.lowp(-5, 0, 128), [128, 0, 0, 128]);
    }

    #[test]
    fn translucent_stops_interpolate_unpremultiplied_then_premultiply() {
        // White at full alpha to transparent black: halfway is mid grey at half alpha, premultiplied.
        let s = Shader::linear((0.0, 0.0), (0.0, 2.0), &[[255, 255, 255, 255], [0, 0, 0, 0]], None, TileMode::Clamp).unwrap();
        assert!(!s.is_opaque());
        // t = 0.25: 191.75 + 0.5 -> 191 for every channel, premultiplied by 191.
        let c = s.lowp(0, 0, 255);
        assert_eq!(c, [143, 143, 143, 191]);
        let f = s.highp(0, 0, 255);
        assert!((f[3] - 0.75).abs() < 1e-6 && (f[0] - 0.5625).abs() < 1e-6);
    }

    #[test]
    fn stop_positions_are_fixed_up_as_skia_does() {
        let (a, b, c) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
        // Evenly spaced positions are dropped.
        let s = Shader::linear((0.0, 0.0), (10.0, 0.0), &[a, b, c], Some(&[0.0, 0.5, 1.0]), TileMode::Clamp).unwrap();
        assert!(matches!(stops(&s), Fill::Even { fs, .. } if fs.len() == 3));
        // Positions from 0.5 add an implicit first stop at 0: evenly spaced too.
        let s = Shader::radial((0.0, 0.0), 10.0, &[a, b], Some(&[0.5, 1.0]), TileMode::Clamp).unwrap();
        assert!(matches!(stops(&s), Fill::Even { fs, .. } if fs.len() == 3));
        assert_eq!(s.lowp(2, 0, 255), [255, 0, 0, 255]);
        // Uneven positions take the general stage, out-of-order ones pinned to their predecessor.
        let s = Shader::linear((0.0, 0.0), (10.0, 0.0), &[a, b, c], Some(&[0.0, 0.4, 1.0]), TileMode::Clamp).unwrap();
        let Fill::Stops { ts, .. } = stops(&s) else { panic!("general stops") };
        assert_eq!(ts, &[0.0, 0.0, 0.4, 1.0]);
        let (_, p) = fix_stops(&[color4f(a), color4f(b), color4f(c)], Some(&[0.0, 0.7, 0.3]));
        assert_eq!(p, Some(vec![0.0, 0.7, 0.7, 1.0]));
        // A hard stop at 0, 0, 1 with matching first colours is two stops.
        let s = Shader::linear((0.0, 0.0), (10.0, 0.0), &[a, a, c], Some(&[0.0, 0.0, 1.0]), TileMode::Clamp).unwrap();
        assert!(matches!(stops(&s), Fill::TwoStop { .. }));
    }

    #[test]
    fn degenerate_gradients_are_solid_colours() {
        let s = Shader::radial((5.0, 5.0), 0.0, &[[255, 0, 0, 255], [0, 0, 255, 255]], None, TileMode::Clamp).unwrap();
        assert_eq!(s.lowp(3, 3, 255), [0, 0, 255, 255]);
        assert!(Shader::radial((5.0, 5.0), -1.0, &[[0; 4], [0; 4]], None, TileMode::Clamp).is_none());
    }

    #[test]
    fn the_unit_matrix_of_a_diagonal_gradient_is_affine() {
        let m = pts_to_unit((2.0, 3.0), (12.0, 13.0));
        assert_eq!(m.type_mask(), TRANSLATE_MASK | SCALE_MASK | AFFINE_MASK);
        // The end points map to 0 and 1 along x.
        let map = |x: f32, y: f32| (x * m.sx + y * m.kx + m.tx, x * m.ky + y * m.sy + m.ty);
        let (a, b) = (map(2.0, 3.0), map(12.0, 13.0));
        assert!(a.0.abs() < 1e-6 && (b.0 - 1.0).abs() < 1e-6 && b.1.abs() < 1e-6);
        // A vertical one rotates too; a horizontal one only scales and translates.
        assert_ne!(pts_to_unit((0.0, 0.0), (0.0, 4.0)).type_mask() & AFFINE_MASK, 0);
        assert_eq!(pts_to_unit((1.0, 0.0), (5.0, 0.0)).type_mask(), TRANSLATE_MASK | SCALE_MASK);
        let inv = m.invert().unwrap();
        let back = Matrix::concat(&m, &inv);
        assert!((back.sx - 1.0).abs() < 1e-6 && back.kx.abs() < 1e-6 && back.tx.abs() < 1e-5);
    }
}
