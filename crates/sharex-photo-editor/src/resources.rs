//! Gradients and patterns (`Core/Resources.cs`). The pattern presets (`PatternDefinition.CreateDefaults`) and brush
//! presets are made by the window and tools (PE-02, PE-03).

use sharex_l10n::photo_editor as s;
use tiny_skia::{GradientStop as SkStop, LinearGradient, Paint, Pixmap, RadialGradient, Shader, SpreadMode, Transform};

use crate::color::{self, Color};
use crate::geometry::{Matrix, Point, Rect};

/// How a gradient spreads (`GradientType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GradientType {
    #[default]
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

impl GradientType {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [GradientType; 5] = [GradientType::Linear, GradientType::Radial, GradientType::Angle, GradientType::Reflected, GradientType::Diamond];

    pub fn id(self) -> &'static str {
        match self {
            GradientType::Linear => "Linear",
            GradientType::Radial => "Radial",
            GradientType::Angle => "Angle",
            GradientType::Reflected => "Reflected",
            GradientType::Diamond => "Diamond",
        }
    }

    pub fn from_id(id: &str) -> Option<GradientType> {
        [GradientType::Linear, GradientType::Radial, GradientType::Angle, GradientType::Reflected, GradientType::Diamond].into_iter().find(|t| t.id() == id)
    }
}

/// A color at a position along a gradient (`GradientStop`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    pub position: f32,
    pub color: Color,
}

impl GradientStop {
    pub const fn new(position: f32, color: Color) -> Self {
        Self { position, color }
    }
}

/// A gradient (`GradientDefinition`).
#[derive(Clone, Debug, PartialEq)]
pub struct GradientDefinition {
    pub name: String,
    pub stops: Vec<GradientStop>,
    pub gradient_type: GradientType,
    pub angle: f32,
    pub reverse: bool,
    pub dither: bool,
}

/// The built-in preset that follows the foreground and background colors; its English name identifies it in files.
pub const FOREGROUND_TO_BACKGROUND: &str = "Foreground to Background";
pub const FOREGROUND_TO_TRANSPARENT: &str = "Foreground to Transparent";

impl Default for GradientDefinition {
    fn default() -> Self {
        Self {
            name: sharex_l10n::tr(s::GradientEditorDialog_Custom).to_string(),
            stops: Vec::new(),
            gradient_type: GradientType::Linear,
            angle: 90.0,
            reverse: false,
            dither: true,
        }
    }
}

impl GradientDefinition {
    /// Two stops from `start` to `end` (`CreateDefault`).
    pub fn two_color(start: Color, end: Color, name: &str) -> Self {
        Self { name: name.into(), stops: vec![GradientStop::new(0.0, start), GradientStop::new(1.0, end)], ..Self::default() }
    }

    /// The name to show: the built-in presets are translated (`DisplayName`).
    pub fn display_name(&self) -> &str {
        let key = match self.name.as_str() {
            FOREGROUND_TO_BACKGROUND => s::Resources_ForegroundToBackground,
            FOREGROUND_TO_TRANSPARENT => s::Resources_ForegroundToTransparent,
            "Black, White" => s::Resources_BlackWhite,
            "Spectrum" => s::Resources_Spectrum,
            "Sunset" => s::Resources_Sunset,
            "Ocean" => s::Resources_Ocean,
            "Copper" => s::Resources_Copper,
            "Chrome" => s::Resources_Chrome,
            "Transparent Stripes" => s::Resources_TransparentStripes,
            _ => return &self.name,
        };
        sharex_l10n::tr(key)
    }

    /// The presets that follow the current colors (`IsDynamic`).
    pub fn is_dynamic(&self) -> bool {
        self.name == FOREGROUND_TO_BACKGROUND || self.name == FOREGROUND_TO_TRANSPARENT
    }

    /// This gradient, with the foreground presets' stops refreshed from the current colors (`ResolveColors`).
    pub fn resolve_colors(&self, foreground: Color, background: Color) -> GradientDefinition {
        if !self.is_dynamic() {
            return self.clone();
        }
        let end = if self.name == FOREGROUND_TO_BACKGROUND { background } else { foreground.with_alpha(0) };
        GradientDefinition { stops: vec![GradientStop::new(0.0, foreground), GradientStop::new(1.0, end)], ..self.clone() }
    }

    /// The gradient presets (`CreatePresets`).
    pub fn presets(foreground: Color, background: Color) -> Vec<GradientDefinition> {
        let g = |name: &str, stops: &[(f32, Color)]| GradientDefinition {
            name: name.into(),
            stops: stops.iter().map(|&(p, c)| GradientStop::new(p, c)).collect(),
            ..GradientDefinition::default()
        };
        let (red, yellow, lime, cyan, blue, magenta) =
            (Color::rgb(255, 0, 0), Color::rgb(255, 255, 0), Color::rgb(0, 255, 0), Color::rgb(0, 255, 255), Color::rgb(0, 0, 255), Color::rgb(255, 0, 255));
        vec![
            Self::two_color(foreground, background, FOREGROUND_TO_BACKGROUND),
            Self::two_color(foreground, foreground.with_alpha(0), FOREGROUND_TO_TRANSPARENT),
            Self::two_color(Color::BLACK, Color::WHITE, "Black, White"),
            g("Spectrum", &[(0.0, red), (0.17, yellow), (0.33, lime), (0.5, cyan), (0.67, blue), (0.83, magenta), (1.0, red)]),
            g("Sunset", &[(0.0, Color::rgb(0x2B, 0x1B, 0x4F)), (0.5, Color::rgb(0xE2, 0x4A, 0x6A)), (1.0, Color::rgb(0xFF, 0xC8, 0x57))]),
            g("Ocean", &[(0.0, Color::rgb(0x02, 0x1B, 0x3A)), (0.6, Color::rgb(0x1E, 0x88, 0xE5)), (1.0, Color::rgb(0xB3, 0xE5, 0xFC))]),
            g("Copper", &[(0.0, Color::rgb(0x3B, 0x1E, 0x0A)), (0.5, Color::rgb(0xC8, 0x77, 0x3A)), (1.0, Color::rgb(0xFF, 0xE0, 0xB2))]),
            g("Chrome", &[(0.0, Color::rgb(0x30, 0x30, 0x30)), (0.45, Color::WHITE), (0.5, Color::rgb(0x60, 0x60, 0x60)), (1.0, Color::rgb(0xE0, 0xE0, 0xE0))]),
            g(
                "Transparent Stripes",
                &[(0.0, Color::BLACK), (0.2, Color::TRANSPARENT), (0.4, Color::BLACK), (0.6, Color::TRANSPARENT), (0.8, Color::BLACK), (1.0, Color::TRANSPARENT)],
            ),
        ]
    }

    fn sorted_stops(&self) -> Vec<GradientStop> {
        // `OrderBy` is a stable sort.
        let mut stops = self.stops.clone();
        stops.sort_by(|a, b| a.position.partial_cmp(&b.position).unwrap_or(std::cmp::Ordering::Equal));
        stops
    }

    /// The color at `t` in 0..1 (`Sample`).
    pub fn sample(&self, t: f32) -> Color {
        let t = if self.reverse { 1.0 - t } else { t }.clamp(0.0, 1.0);
        let stops = self.sorted_stops();
        let Some(first) = stops.first() else { return Color::TRANSPARENT };
        if t <= first.position {
            return first.color;
        }
        for pair in stops.windows(2) {
            if t <= pair[1].position {
                let range = pair[1].position - pair[0].position;
                let local = if range <= 0.0 { 0.0 } else { (t - pair[0].position) / range };
                return Color::lerp(pair[0].color, pair[1].color, local);
            }
        }
        stops[stops.len() - 1].color
    }

    /// 256 premultiplied `0xAARRGGBB` pixels along the gradient (`BuildLut`).
    pub fn build_lut(&self) -> Vec<u32> {
        (0..256).map(|i| color::from_color(self.sample(i as f32 / 255.0))).collect()
    }

    /// The linear endpoints spanning an area at the gradient's angle (`CreateShader(SKRect)`).
    pub fn endpoints(&self, area: Rect) -> (Point, Point) {
        let radians = self.angle * std::f32::consts::PI / 180.0;
        let center = Point::new(area.mid_x(), area.mid_y());
        let half = (radians.cos().abs() * area.width() + radians.sin().abs() * area.height()) / 2.0;
        let direction = Point::new(radians.cos(), -radians.sin());
        (center - Point::new(direction.x * half, direction.y * half), center + Point::new(direction.x * half, direction.y * half))
    }

    /// The stops with Reverse applied: colors and positions as Skia gets them.
    fn shader_stops(&self) -> (Vec<Color>, Vec<f32>) {
        let stops = self.sorted_stops();
        let mut colors: Vec<Color> = stops.iter().map(|s| s.color).collect();
        let mut positions: Vec<f32> = stops.iter().map(|s| s.position).collect();
        if self.reverse {
            colors.reverse();
            positions = positions.iter().rev().map(|p| 1.0 - p).collect();
        }
        (colors, positions)
    }

    /// Fills `rect` of `target` (in the target's coordinates moved by `offset`) with the gradient between `start` and
    /// `end` (`CreateShader(start, end)`): linear, radial around `start`, angle (sweep) around `start`, reflected
    /// about `start`; Diamond is drawn linear here, as C#'s shader does. Dithered when the gradient's Dither is on.
    pub fn fill(&self, target: &mut Pixmap, rect: Rect, start: Point, end: Point, offset: Transform) {
        self.fill_with_dither(target, rect, start, end, offset, self.dither);
    }

    /// Draws the gradient dithered over `rect` of an unmoved `target`, in the given shape ([`fill_dithered`]).
    pub(crate) fn fill_shape_dithered(&self, target: &mut Pixmap, rect: Rect, shape: &GradientShape) {
        let (colors, positions) = self.shader_stops();
        fill_dithered(target, rect, Transform::identity(), shape, &colors, &positions);
    }

    /// [`Self::fill`] with dithering chosen by the caller (the Gradient tool has its own Dither option).
    pub fn fill_with_dither(&self, target: &mut Pixmap, rect: Rect, start: Point, end: Point, offset: Transform, dither: bool) {
        let (colors, positions) = self.shader_stops();
        if colors.is_empty() {
            return;
        }
        if dither {
            let shape = GradientShape::new(self.gradient_type, false, start, end, offset);
            fill_dithered(target, rect, offset, &shape, &colors, &positions);
            return;
        }
        let length = Point::distance(start, end);
        let sk_stops = |colors: &[Color], positions: &[f32]| -> Vec<SkStop> {
            colors.iter().zip(positions).map(|(c, &p)| SkStop::new(p, tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a))).collect()
        };
        let p = |q: Point| tiny_skia::Point::from_xy(q.x, q.y);
        let shader = match self.gradient_type {
            GradientType::Radial => RadialGradient::new(p(start), 0.0, p(start), length.max(0.5), sk_stops(&colors, &positions), SpreadMode::Pad, Transform::identity()),
            GradientType::Angle => {
                let angle = (end.y - start.y).atan2(end.x - start.x) * 180.0 / std::f32::consts::PI;
                sweep_fill(target, rect, start, angle, &colors, &positions, offset);
                return;
            }
            GradientType::Reflected => {
                let mirrored = start - (end - start);
                let c: Vec<Color> = colors.iter().rev().chain(colors.iter().skip(1)).copied().collect();
                let ps: Vec<f32> = positions.iter().rev().map(|x| (1.0 - x) / 2.0).chain(positions.iter().skip(1).map(|x| 0.5 + x / 2.0)).collect();
                LinearGradient::new(p(mirrored), p(end), sk_stops(&c, &ps), SpreadMode::Pad, Transform::identity())
            }
            _ => LinearGradient::new(p(start), p(end), sk_stops(&colors, &positions), SpreadMode::Pad, Transform::identity()),
        };
        let shader = shader.unwrap_or_else(|| {
            let c = colors[colors.len() - 1];
            Shader::SolidColor(tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a))
        });
        let paint = Paint { shader, anti_alias: false, ..Paint::default() };
        if let Some(r) = tiny_skia::Rect::from_ltrb(rect.left, rect.top, rect.right, rect.bottom) {
            target.fill_rect(r, &paint, offset, None);
        }
    }
}

/// Skia's `SkMatrix::invert` of an affine matrix: the determinant and products in doubles.
fn skia_invert(m: &Matrix) -> Option<Matrix> {
    let v = m.values.map(|x| x as f64);
    let det = v[0] * v[4] - v[1] * v[3];
    if det.abs() <= (1.0f64 / 4096.0).powi(3) {
        return None;
    }
    let inv = 1.0 / det;
    Some(Matrix::new([
        (v[4] * inv) as f32,
        (-v[1] * inv) as f32,
        ((v[1] * v[5] - v[4] * v[2]) * inv) as f32,
        (-v[3] * inv) as f32,
        (v[0] * inv) as f32,
        ((v[3] * v[2] - v[0] * v[5]) * inv) as f32,
        0.0,
        0.0,
        1.0,
    ]))
}

/// Skia's `xy_to_unit_angle` stage: the angle of (x, y) in turns, from a 7th degree polynomial for atan.
// The coefficients are Skia's literals, kept as written.
#[allow(clippy::excessive_precision)]
fn unit_angle(x: f32, y: f32) -> f32 {
    let (xabs, yabs) = (x.abs(), y.abs());
    let slope = xabs.min(yabs) / xabs.max(yabs);
    let s = slope * slope;
    let mut phi = slope
        * (0.159_121_170_639_991_76
            + s * (-5.185_396_969_318_389_9e-2 + s * (2.476_101_927_459_24e-2 + s * (-7.054_738_234_728_574_8e-3))));
    if xabs < yabs {
        phi = 0.25 - phi;
    }
    if x < 0.0 {
        phi = 0.5 - phi;
    }
    if y < 0.0 {
        phi = 1.0 - phi;
    }
    if phi.is_nan() { 0.0 } else { phi }
}

/// Skia's sweep gradient from 0 to 360 degrees with the local matrix `CreateRotationDegrees(angle, center)`
/// (tiny-skia has none), with Skia's arithmetic so pixels on a stop's ray fall on the same side: the inverse of the
/// canvas move and the local matrix, each pixel center mapped with fused multiply-adds, `xy_to_unit_angle`, then the
/// stops interpolated unpremultiplied, premultiplied and drawn with Source Over.
fn sweep_fill(target: &mut Pixmap, rect: Rect, center: Point, angle: f32, colors: &[Color], positions: &[f32], offset: Transform) {
    let local = Matrix::rotation_degrees_about(angle, center.x, center.y);
    let total = Matrix::concat(&Matrix::translation(offset.tx, offset.ty), &local);
    let Some(inverse) = skia_invert(&total) else { return };
    // The sweep's own points-to-unit matrix (centered on `center`) composed after the inverse, as Skia does.
    let m = Matrix::concat(&Matrix::translation(-center.x, -center.y), &inverse).values;
    let (w, h) = (target.width() as i32, target.height() as i32);
    let (ox, oy) = (offset.tx, offset.ty);
    let x0 = ((rect.left + ox).floor() as i32).max(0);
    let x1 = ((rect.right + ox).ceil() as i32).min(w);
    let y0 = ((rect.top + oy).floor() as i32).max(0);
    let y1 = ((rect.bottom + oy).ceil() as i32).min(h);
    let data = target.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let lx = px.mul_add(m[0], py.mul_add(m[1], m[2]));
            let ly = px.mul_add(m[3], py.mul_add(m[4], m[5]));
            let c = gradient_at(colors, positions, unit_angle(lx, ly));
            let i = (y as usize * w as usize + x as usize) * 4;
            let d = color::load(&data[i..i + 4]);
            color::store(&mut data[i..i + 4], crate::blend::composite_pixel(d, c[0], c[1], c[2], c[3], crate::LayerBlendMode::Normal, false));
        }
    }
}

/// Where a pixel center falls along a gradient, by its shape (`t` from 0 at the start to 1 at the end).
pub(crate) enum GradientShape {
    /// Along `start` to `start + d`; `inv_len2` is `1 / |d|^2`, 0 when the points meet (the last color everywhere,
    /// as Skia draws a gradient of no length).
    Linear { start: Point, d: Point, inv_len2: f32 },
    /// Linear in both directions from the start (Reflected).
    Reflected { start: Point, d: Point, inv_len2: f32 },
    Radial { center: Point, radius: f32 },
    /// The Angle gradient: Skia's sweep through the matrix [`sweep_fill`] uses.
    Sweep { m: [f32; 9] },
    /// The Gradient tool's Diamond: the distance along and across the drag, added (`RenderGradient`).
    Diamond { start: Point, u: Point, v: Point, length: f32 },
}

impl GradientShape {
    /// The shape of a `gradient_type` gradient from `start` to `end`, for pixels of a target moved by `offset`.
    /// `diamond` draws Diamond as a diamond (the Gradient tool); otherwise it is linear, as C#'s shader draws it.
    pub(crate) fn new(gradient_type: GradientType, diamond: bool, start: Point, end: Point, offset: Transform) -> Self {
        let d = end - start;
        let len2 = d.x * d.x + d.y * d.y;
        let inv_len2 = if len2 > f32::EPSILON { 1.0 / len2 } else { 0.0 };
        match gradient_type {
            GradientType::Diamond if diamond => {
                let length = crate::imaging::color_math::max_nan(0.5, len2.sqrt());
                let u = Point::new(d.x / length, d.y / length);
                Self::Diamond { start, u, v: Point::new(-u.y, u.x), length }
            }
            GradientType::Radial => Self::Radial { center: start, radius: Point::distance(start, end).max(0.5) },
            GradientType::Reflected => Self::Reflected { start, d, inv_len2 },
            GradientType::Angle => {
                let angle = d.y.atan2(d.x) * 180.0 / std::f32::consts::PI;
                let local = Matrix::rotation_degrees_about(angle, start.x, start.y);
                let total = Matrix::concat(&Matrix::translation(offset.tx, offset.ty), &local);
                // A matrix that cannot be inverted draws nothing in `sweep_fill`; the first color is as good here.
                let m = skia_invert(&total).map_or([0.0; 9], |inverse| Matrix::concat(&Matrix::translation(-start.x, -start.y), &inverse).values);
                Self::Sweep { m }
            }
            _ => Self::Linear { start, d, inv_len2 },
        }
    }

    /// `t` at the target pixel center (`px`, `py`); `p` is that center in document coordinates.
    fn t(&self, px: f32, py: f32, p: Point) -> f32 {
        let along = |start: Point, d: Point, inv_len2: f32| {
            if inv_len2 == 0.0 { 1.0 } else { ((p.x - start.x) * d.x + (p.y - start.y) * d.y) * inv_len2 }
        };
        match *self {
            Self::Linear { start, d, inv_len2 } => along(start, d, inv_len2),
            Self::Reflected { start, d, inv_len2 } => along(start, d, inv_len2).abs(),
            Self::Radial { center, radius } => Point::distance(p, center) / radius,
            Self::Sweep { m } => unit_angle(px.mul_add(m[0], py.mul_add(m[1], m[2])), px.mul_add(m[3], py.mul_add(m[4], m[5]))),
            Self::Diamond { start, u, v, length } => {
                let (dx, dy) = (p.x - start.x, p.y - start.y);
                ((dx * u.x + dy * u.y).abs() + (dx * v.x + dy * v.y).abs()) / length
            }
        }
    }
}

/// The 8 x 8 ordered dither matrix Skia's dither stage uses (a Bayer matrix).
const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// The dither offset of pixel (`x`, `y`) in levels: under half a level either way, so a flat color stays flat and
/// only values between two levels spread over both, which breaks a smooth gradient's banding up.
fn dither_offset(x: i32, y: i32) -> f32 {
    (BAYER_8X8[(y & 7) as usize][(x & 7) as usize] as f32 + 0.5) / 64.0 - 0.5
}

/// Draws the gradient over `rect` (document coordinates, the target moved by `offset`) with Source Over, computing each
/// pixel's color in floating point and adding [`dither_offset`] to the premultiplied color channels before rounding
/// to 8 bits (`SKPaint.IsDither`). Alpha is not dithered, and a channel never exceeds alpha.
pub(crate) fn fill_dithered(target: &mut Pixmap, rect: Rect, offset: Transform, shape: &GradientShape, colors: &[Color], positions: &[f32]) {
    if colors.is_empty() {
        return;
    }
    let (w, h) = (target.width() as i32, target.height() as i32);
    let (ox, oy) = (offset.tx, offset.ty);
    let x0 = ((rect.left + ox).floor() as i32).max(0);
    let x1 = ((rect.right + ox).ceil() as i32).min(w);
    let y0 = ((rect.top + oy).floor() as i32).max(0);
    let y1 = ((rect.bottom + oy).ceil() as i32).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = w as usize * 4;
    crate::imaging::par_chunks_mut(target.data_mut(), stride, |start_byte, row| {
        let y = (start_byte / stride) as i32;
        if y < y0 || y >= y1 {
            return;
        }
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let t = shape.t(px, py, Point::new(px - ox, py - oy)).clamp(0.0, 1.0);
            let c = gradient_at(colors, positions, t);
            let alpha = (c[3] * 255.0).round().clamp(0.0, 255.0);
            if alpha <= 0.0 {
                continue;
            }
            let dither = dither_offset(x, y);
            let channel = |v: f32| (v * c[3] * 255.0 + dither).round().clamp(0.0, alpha) as u32;
            let (sa, sr, sg, sb) = (alpha as u32, channel(c[0]), channel(c[1]), channel(c[2]));
            let i = x as usize * 4;
            let d = color::load(&row[i..i + 4]);
            let keep = 255 - sa;
            let over = |s: u32, shift: u32| s + (((d >> shift) & 0xFF) * keep + 127) / 255;
            let p = (over(sa, 24) << 24) | (over(sr, 16) << 16) | (over(sg, 8) << 8) | over(sb, 0);
            color::store(&mut row[i..i + 4], p);
        }
    });
}

/// The unpremultiplied color at `t` with clamped ends, as Skia interpolates gradient stops: `t` falls in the last
/// interval starting at or before it, so at stops sharing a position the later one wins.
fn gradient_at(colors: &[Color], positions: &[f32], t: f32) -> [f32; 4] {
    let f = |c: Color| [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a as f32 / 255.0];
    if t < positions[0] {
        return f(colors[0]);
    }
    let i = positions.iter().rposition(|&p| p <= t).unwrap_or(0);
    if i + 1 >= colors.len() {
        return f(colors[colors.len() - 1]);
    }
    let k = (t - positions[i]) / (positions[i + 1] - positions[i]);
    let (a, b) = (f(colors[i]), f(colors[i + 1]));
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k)
}

/// A pattern tile (`PatternDefinition`); copies share the tile, as C#'s history does.
#[derive(Clone, Debug)]
pub struct PatternDefinition {
    pub name: String,
    pub tile: std::sync::Arc<Pixmap>,
}

impl PatternDefinition {
    /// `PatternDefinition.CreateDefaults`: the editor's built-in patterns, drawn as the C# canvas draws them.
    pub fn create_defaults() -> Vec<PatternDefinition> {
        use tiny_skia::{FillRule, PathBuilder, Stroke};
        let fill = |pixmap: &mut Pixmap, c: Color| pixmap.fill(tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a));
        let paint = |c: Color, anti_alias: bool| {
            let mut p = Paint::default();
            p.set_color_rgba8(c.r, c.g, c.b, c.a);
            p.anti_alias = anti_alias;
            p
        };
        let line = |pixmap: &mut Pixmap, (x0, y0): (f32, f32), (x1, y1): (f32, f32), p: &Paint, width: f32| {
            let mut b = PathBuilder::new();
            b.move_to(x0, y0);
            b.line_to(x1, y1);
            if let Some(path) = b.finish() {
                pixmap.stroke_path(&path, p, &Stroke { width, ..Stroke::default() }, Transform::identity(), None);
            }
        };
        // `DrawPoint` with the default paint: the one pixel, opaque.
        let point = |pixmap: &mut Pixmap, x: i32, y: i32, c: Color| {
            let w = pixmap.width() as i32;
            let i = (y as usize * w as usize + x as usize) * 4;
            pixmap.data_mut()[i..i + 4].copy_from_slice(&[c.r, c.g, c.b, 255]);
        };
        let create = |name: sharex_l10n::Key, size: u32, draw: &dyn Fn(&mut Pixmap, f32)| {
            let mut tile = Pixmap::new(size, size).expect("pattern tile");
            draw(&mut tile, size as f32);
            PatternDefinition { name: sharex_l10n::tr(name).to_string(), tile: std::sync::Arc::new(tile) }
        };
        vec![
            create(s::Resources_Checkerboard, 16, &|t, size| {
                fill(t, Color::WHITE);
                let p = paint(Color::rgb(0xCC, 0xCC, 0xCC), false);
                for (x, y) in [(0.0, 0.0), (size / 2.0, size / 2.0)] {
                    if let Some(r) = tiny_skia::Rect::from_xywh(x, y, size / 2.0, size / 2.0) {
                        t.fill_rect(r, &p, Transform::identity(), None);
                    }
                }
            }),
            create(s::Resources_DiagonalLines, 12, &|t, size| {
                fill(t, Color::WHITE);
                let p = paint(Color::BLACK, true);
                line(t, (0.0, size), (size, 0.0), &p, 2.0);
                line(t, (-size / 2.0, size / 2.0), (size / 2.0, -size / 2.0), &p, 2.0);
                line(t, (size / 2.0, size * 1.5), (size * 1.5, size / 2.0), &p, 2.0);
            }),
            create(s::Resources_Dots, 14, &|t, size| {
                fill(t, Color::WHITE);
                if let Some(circle) = PathBuilder::from_circle(size / 2.0, size / 2.0, size / 5.0) {
                    t.fill_path(&circle, &paint(Color::BLACK, true), FillRule::Winding, Transform::identity(), None);
                }
            }),
            create(s::EditorCommands_Grid, 20, &|t, size| {
                fill(t, Color::WHITE);
                let p = paint(Color::rgb(0x80, 0x80, 0x80), false);
                line(t, (0.0, 0.5), (size, 0.5), &p, 1.0);
                line(t, (0.5, 0.0), (0.5, size), &p, 1.0);
            }),
            create(s::Resources_Bricks, 32, &|t, size| {
                fill(t, Color::rgb(0xB5, 0x4A, 0x32));
                let p = paint(Color::rgb(0xD8, 0xD0, 0xC0), false);
                line(t, (0.0, 1.0), (size, 1.0), &p, 2.0);
                line(t, (0.0, size / 2.0 + 1.0), (size, size / 2.0 + 1.0), &p, 2.0);
                line(t, (size / 2.0, 0.0), (size / 2.0, size / 2.0), &p, 2.0);
                line(t, (1.0, size / 2.0), (1.0, size), &p, 2.0);
            }),
            create(s::Filters_CategoryNoise, 64, &|t, size| {
                let mut random = crate::imaging::dotnet_random::DotnetRandom::new(7);
                for y in 0..size as i32 {
                    for x in 0..size as i32 {
                        let v = random.next_range(96, 224) as u8;
                        point(t, x, y, Color::rgb(v, v, v));
                    }
                }
            }),
            create(s::Resources_WoodGrain, 64, &|t, size| {
                for y in 0..size as i32 {
                    for x in 0..size as i32 {
                        let v = 0.5 + 0.5 * ((x as f32 + 6.0 * (y as f32 * 0.2).sin()) * 0.6).sin();
                        point(t, x, y, Color::lerp(Color::rgb(0x8B, 0x5A, 0x2B), Color::rgb(0xC8, 0x92, 0x5A), v));
                    }
                }
            }),
            create(s::Resources_Hexagons, 28, &|t, size| {
                fill(t, Color::rgb(0xF0, 0xF0, 0xF0));
                let mut b = PathBuilder::new();
                for i in 0..6 {
                    let a = std::f32::consts::PI / 3.0 * i as f32;
                    let (x, y) = (size / 2.0 + a.cos() * size / 2.3, size / 2.0 + a.sin() * size / 2.3);
                    if i == 0 { b.move_to(x, y) } else { b.line_to(x, y) }
                }
                b.close();
                if let Some(path) = b.finish() {
                    t.stroke_path(&path, &paint(Color::rgb(0x40, 0x40, 0x40), true), &Stroke { width: 1.5, ..Stroke::default() }, Transform::identity(), None);
                }
            }),
        ]
    }

    /// The tile pixel for a document position, wrapping around the tile (`Sample`).
    pub fn sample(&self, x: i32, y: i32) -> u32 {
        let (w, h) = (self.tile.width() as i32, self.tile.height() as i32);
        let (tx, ty) = (((x % w) + w) % w, ((y % h) + h) % h);
        let i = (ty as usize * w as usize + tx as usize) * 4;
        color::load(&self.tile.data()[i..i + 4])
    }
}

/// A brush tip's shape (`BrushTipShape`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BrushTipShape {
    #[default]
    Round,
    Square,
    Sampled,
}

/// A brush preset: the tip's shape and its dynamics (`BrushPreset`).
#[derive(Clone, Debug, PartialEq)]
pub struct BrushPreset {
    pub name: String,
    pub size: f32,
    /// 0..1, where 1 is a hard edge.
    pub hardness: f32,
    /// The distance between dabs as a fraction of the brush diameter.
    pub spacing: f32,
    /// Tip roundness from 0.05 to 1.
    pub roundness: f32,
    /// Tip angle in degrees.
    pub angle: f32,
    pub shape: BrushTipShape,
    /// A sampled tip (white paints nothing, black paints fully, by its alpha) for custom brushes.
    pub sampled_tip: Option<std::sync::Arc<Pixmap>>,
    pub pressure_size: bool,
    pub pressure_opacity: bool,
    /// Random size jitter, 0..1.
    pub size_jitter: f32,
    /// Random scatter as a fraction of the diameter.
    pub scatter: f32,
}

impl Default for BrushPreset {
    fn default() -> Self {
        Self {
            name: sharex_l10n::tr(s::Resources_SoftRound).to_string(),
            size: 30.0,
            hardness: 0.0,
            spacing: 0.1,
            roundness: 1.0,
            angle: 0.0,
            shape: BrushTipShape::Round,
            sampled_tip: None,
            pressure_size: false,
            pressure_opacity: true,
            size_jitter: 0.0,
            scatter: 0.0,
        }
    }
}

impl BrushPreset {
    /// The built-in brushes (`CreateDefaults`).
    pub fn defaults() -> Vec<BrushPreset> {
        let named = |key: sharex_l10n::Key, size: f32, hardness: f32| BrushPreset { name: sharex_l10n::tr(key).to_string(), size, hardness, ..BrushPreset::default() };
        vec![
            named(s::Resources_SoftRound, 30.0, 0.0),
            named(s::Resources_HardRound, 30.0, 1.0),
            BrushPreset { pressure_size: true, ..named(s::Resources_SoftRoundPressure, 45.0, 0.0) },
            BrushPreset { pressure_size: true, ..named(s::Resources_HardRoundPressure, 19.0, 1.0) },
            BrushPreset { spacing: 0.05, ..named(s::Resources_AirbrushSoft, 100.0, 0.0) },
            BrushPreset { roundness: 0.25, angle: 45.0, ..named(s::Resources_CalligraphicFlat, 25.0, 1.0) },
            BrushPreset { shape: BrushTipShape::Square, ..named(s::Resources_SquareHard, 20.0, 1.0) },
            BrushPreset { spacing: 0.5, size_jitter: 0.8, scatter: 1.2, ..named(s::Resources_Spatter, 40.0, 0.6) },
            BrushPreset { spacing: 0.15, size_jitter: 0.3, scatter: 0.15, roundness: 0.7, ..named(s::Resources_Chalk, 36.0, 0.8) },
            BrushPreset { shape: BrushTipShape::Square, spacing: 0.05, ..named(s::Resources_HardPixel, 1.0, 1.0) },
        ]
    }
}
