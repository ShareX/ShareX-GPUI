//! The Rectangle, Ellipse, Triangle, Polygon, Line and Custom Shape tools (`Tools/ShapeTools.cs`).

use std::sync::Mutex;

use sharex_l10n::photo_editor as s;
use sharex_l10n::{Key, tr};

use super::path_edit::{PathOp, path_op};
use super::{EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, constrain_45, dotnet_fixed, drag_rect, format_args, push_history, require_editable_layer};
use crate::blend::LayerBlendMode;
use crate::color::{self, Color};
use crate::document::ActivePath;
use crate::geometry::{Matrix, Point, Rect};
use crate::layer::{Layer, LayerContent};
use crate::layer_ops;
use crate::shape::{ShapeContent, StrokePosition};
use crate::sk_path::SkPath;
use crate::vector::{FillType, VectorPath};

/// What a drag makes (`ShapeToolMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShapeToolMode {
    #[default]
    Shape,
    Path,
    Pixels,
}

impl ShapeToolMode {
    pub const ALL: [ShapeToolMode; 3] = [ShapeToolMode::Shape, ShapeToolMode::Path, ShapeToolMode::Pixels];
    fn key(self) -> Key {
        match self {
            ShapeToolMode::Shape => s::Enum_ShapeToolMode_Shape,
            ShapeToolMode::Path => s::Enum_ShapeToolMode_Path,
            ShapeToolMode::Pixels => s::Enum_ShapeToolMode_Pixels,
        }
    }
}

/// The geometry a shape tool draws (`ShapeKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Ellipse,
    Triangle,
    Polygon,
    Line,
    Custom,
}

impl ShapeKind {
    /// `EnumNames.Get(kind)`: the history entry and the new layer's name.
    fn name(self) -> &'static str {
        tr(match self {
            ShapeKind::Rectangle => s::Enum_ShapeKind_Rectangle,
            ShapeKind::Ellipse => s::Enum_ShapeKind_Ellipse,
            ShapeKind::Triangle => s::Enum_ShapeKind_Triangle,
            ShapeKind::Polygon => s::Enum_ShapeKind_Polygon,
            ShapeKind::Line => s::Enum_ShapeKind_Line,
            ShapeKind::Custom => s::Enum_ShapeKind_Custom,
        })
    }
}

/// How a new shape joins the active shape layer (`PathCombine`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathCombine {
    #[default]
    NewLayer,
    Combine,
    Subtract,
    Intersect,
    Exclude,
}

impl PathCombine {
    pub const ALL: [PathCombine; 5] = [PathCombine::NewLayer, PathCombine::Combine, PathCombine::Subtract, PathCombine::Intersect, PathCombine::Exclude];
    fn key(self) -> Key {
        match self {
            PathCombine::NewLayer => s::Enum_PathCombine_NewLayer,
            PathCombine::Combine => s::Enum_PathCombine_Combine,
            PathCombine::Subtract => s::Enum_PathCombine_Subtract,
            PathCombine::Intersect => s::Enum_PathCombine_Intersect,
            PathCombine::Exclude => s::Enum_PathCombine_Exclude,
        }
    }
}

fn stroke_position_key(p: StrokePosition) -> Key {
    match p {
        StrokePosition::Outside => s::Enum_StrokePosition_Outside,
        StrokePosition::Inside => s::Enum_StrokePosition_Inside,
        StrokePosition::Center => s::Enum_StrokePosition_Center,
    }
}

/// A named custom shape in a 100 x 100 box (`CustomShape`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustomShape {
    pub name: Key,
    pub svg: &'static str,
}

/// `CustomShape.Defaults`.
pub const CUSTOM_SHAPES: [CustomShape; 12] = [
    CustomShape { name: s::ShapeTools_Heart, svg: "M50 88 C20 66 4 48 4 30 C4 16 15 6 28 6 C38 6 46 12 50 20 C54 12 62 6 72 6 C85 6 96 16 96 30 C96 48 80 66 50 88 Z" },
    CustomShape { name: s::ShapeTools_Star, svg: "M50 4 L61 37 L96 37 L68 58 L79 92 L50 71 L21 92 L32 58 L4 37 L39 37 Z" },
    CustomShape { name: s::ShapeTools_Arrow, svg: "M4 36 L58 36 L58 14 L96 50 L58 86 L58 64 L4 64 Z" },
    CustomShape { name: s::ShapeTools_CheckMark, svg: "M8 54 L22 40 L40 58 L80 14 L94 28 L40 86 Z" },
    CustomShape {
        name: s::ShapeTools_SpeechBubble,
        svg: "M12 10 L88 10 Q96 10 96 18 L96 62 Q96 70 88 70 L44 70 L24 90 L28 70 L12 70 Q4 70 4 62 L4 18 Q4 10 12 10 Z",
    },
    CustomShape { name: s::ShapeTools_Lightning, svg: "M58 4 L18 56 L44 56 L36 96 L82 38 L54 38 Z" },
    CustomShape {
        name: s::ShapeTools_Cloud,
        svg: "M26 80 C12 80 4 70 4 60 C4 48 14 40 26 42 C28 26 40 16 56 16 C72 16 84 28 84 44 C92 46 96 54 96 62 C96 72 88 80 78 80 Z",
    },
    CustomShape { name: s::ShapeTools_Cross, svg: "M36 4 L64 4 L64 36 L96 36 L96 64 L64 64 L64 96 L36 96 L36 64 L4 64 L4 36 L36 36 Z" },
    CustomShape {
        name: s::ShapeTools_Gear,
        svg: "M44 4 L56 4 L58 16 Q64 18 68 21 L78 14 L86 22 L79 32 Q82 36 84 42 L96 44 L96 56 L84 58 Q82 64 79 68 L86 78 L78 86 L68 79 Q64 82 58 84 L56 96 L44 96 L42 84 Q36 82 32 79 L22 86 L14 78 L21 68 Q18 64 16 58 L4 56 L4 44 L16 42 Q18 36 21 32 L14 22 L22 14 L32 21 Q36 18 42 16 Z M50 34 A16 16 0 1 0 50.1 34 Z",
    },
    CustomShape { name: s::ShapeTools_Crown, svg: "M6 80 L12 26 L34 50 L50 14 L66 50 L88 26 L94 80 Z" },
    CustomShape { name: s::ShapeTools_Droplet, svg: "M50 4 C50 4 16 46 16 64 C16 82 31 96 50 96 C69 96 84 82 84 64 C84 46 50 4 50 4 Z" },
    CustomShape {
        name: s::ShapeTools_Puzzle,
        svg: "M8 30 L36 30 C32 22 34 10 46 10 C58 10 60 22 56 30 L84 30 L84 54 C92 50 96 56 96 64 C96 72 92 78 84 74 L84 96 L8 96 Z",
    },
];

/// The shapes Edit > Define Custom Shape added this run, after [`CUSTOM_SHAPES`] (`CustomShape.Defaults.Add`), each
/// in its 100 x 100 box.
static DEFINED: Mutex<Vec<(String, SkPath)>> = Mutex::new(Vec::new());

fn defined() -> std::sync::MutexGuard<'static, Vec<(String, SkPath)>> {
    DEFINED.lock().unwrap_or_else(|e| e.into_inner())
}

/// `CustomShape.Defaults.Count`: the built-in shapes and the ones defined this run.
pub fn custom_shape_count() -> usize {
    CUSTOM_SHAPES.len() + defined().len()
}

/// The name of custom shape `index` (the last one past the end).
pub fn custom_shape_name(index: usize) -> String {
    let index = index.min(custom_shape_count() - 1);
    match CUSTOM_SHAPES.get(index) {
        Some(shape) => tr(shape.name).to_string(),
        None => defined()[index - CUSTOM_SHAPES.len()].0.clone(),
    }
}

/// Scales a path from the shapes' 100 x 100 box into the bounds.
fn fit_box(path: &mut SkPath, bounds: Rect) {
    path.transform(&Matrix::scale(bounds.width() / 100.0, bounds.height() / 100.0).post_concat(&Matrix::translation(bounds.left, bounds.top)));
}

/// Custom shape `index` (the last one past the end) scaled into the bounds (`CreatePath`).
pub fn custom_shape_path(index: usize, bounds: Rect) -> SkPath {
    let index = index.min(custom_shape_count() - 1);
    match CUSTOM_SHAPES.get(index) {
        Some(shape) => shape.create_path(bounds),
        None => {
            let mut path = defined()[index - CUSTOM_SHAPES.len()].1.clone();
            fit_box(&mut path, bounds);
            path
        }
    }
}

/// `DefineShapeAsync`: `path` moved and scaled into the 100 x 100 box as custom shape `name`, after the others. C#
/// keeps it as SVG path data, which rounds its numbers; this keeps them as they are.
pub fn define_custom_shape(name: String, path: &crate::vector::VectorPath) {
    let mut sk = SkPath::new();
    if let Some(p) = path.to_path() {
        for segment in p.segments() {
            match segment {
                tiny_skia::PathSegment::MoveTo(p) => sk.move_to(Point::new(p.x, p.y)),
                tiny_skia::PathSegment::LineTo(p) => sk.line_to(Point::new(p.x, p.y)),
                tiny_skia::PathSegment::QuadTo(c, p) => sk.quad_to(Point::new(c.x, c.y), Point::new(p.x, p.y)),
                tiny_skia::PathSegment::CubicTo(c0, c1, p) => sk.cubic_to(Point::new(c0.x, c0.y), Point::new(c1.x, c1.y), Point::new(p.x, p.y)),
                tiny_skia::PathSegment::Close => sk.close(),
            }
        }
    }
    let b = sk.bounds();
    sk.transform(&Matrix::translation(-b.left, -b.top).post_concat(&Matrix::scale(100.0 / b.width().max(1.0), 100.0 / b.height().max(1.0))));
    defined().push((name, sk));
}

impl CustomShape {
    /// `CreatePath`: the shape's path scaled into the bounds.
    pub fn create_path(&self, bounds: Rect) -> SkPath {
        let mut path = SkPath::parse_svg(self.svg).unwrap_or_default();
        fit_box(&mut path, bounds);
        path
    }
}

/// The settings C# keeps in `ShapeTool`'s statics, shared by every shape tool in the process.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeSettings {
    pub mode: ShapeToolMode,
    pub combine: PathCombine,
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    pub stroke_width: f32,
    pub stroke_align: StrokePosition,
}

impl ShapeSettings {
    const DEFAULT: ShapeSettings =
        ShapeSettings { mode: ShapeToolMode::Shape, combine: PathCombine::NewLayer, fill: None, stroke: None, stroke_width: 3.0, stroke_align: StrokePosition::Center };
}

impl Default for ShapeSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

static SHARED: Mutex<ShapeSettings> = Mutex::new(ShapeSettings::DEFAULT);

/// The shape tools' shared settings (C#'s statics).
pub fn shape_settings() -> ShapeSettings {
    *SHARED.lock().unwrap()
}

pub fn set_shape_settings(settings: ShapeSettings) {
    *SHARED.lock().unwrap() = settings;
}

fn update(f: impl FnOnce(&mut ShapeSettings)) {
    f(&mut SHARED.lock().unwrap());
}

/// `Scale`: a vector shortened to a corner radius, at most half its length.
fn scale_to(v: Point, length: f32) -> Point {
    let l = 1e-3f32.max(v.length());
    let k = length.min(l / 2.0) / l;
    Point::new(v.x * k, v.y * k)
}

/// `AddRounded`: a polygon with each corner cut by a quadratic.
fn add_rounded(path: &mut SkPath, pts: &[Point], radius: f32) {
    let n = pts.len();
    for i in 0..n {
        let (prev, cur, next) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        let a = cur + scale_to(prev - cur, radius);
        let b = cur + scale_to(next - cur, radius);
        if i == 0 {
            path.move_to(a);
        } else {
            path.line_to(a);
        }
        path.quad_to(cur, b);
    }
    path.close();
}

/// A path as `VectorPath.ToSKPath` writes it, for the shape combine.
fn path_to_sk(path: &VectorPath) -> SkPath {
    let mut sk = SkPath::new();
    for sub in &path.sub_paths {
        sk.add_sub_path(sub);
    }
    sk
}

/// The Rectangle, Ellipse, Triangle, Polygon, Line and Custom Shape tools (`ShapeTool`).
pub struct ShapeTool {
    kind: ShapeKind,
    start: Point,
    current: Point,
    dragging: bool,
    square: bool,
    center: bool,
    pub corner_radius: f32,
    pub sides: i32,
    /// The star's inset in percent; 100 is a regular polygon.
    pub star_ratio: f32,
    pub line_weight: f32,
    pub arrow_start: bool,
    pub arrow_end: bool,
    /// An index into the custom shapes ([`CUSTOM_SHAPES`], then the defined ones: [`custom_shape_count`]).
    pub custom: usize,
}

impl ShapeTool {
    pub fn new(kind: ShapeKind) -> Self {
        Self {
            kind,
            start: Point::default(),
            current: Point::default(),
            dragging: false,
            square: false,
            center: false,
            corner_radius: 0.0,
            sides: 5,
            star_ratio: 100.0,
            line_weight: 4.0,
            arrow_start: false,
            arrow_end: false,
            custom: 0,
        }
    }

    /// `BuildPath`: the geometry of the current drag.
    pub fn build_path(&self) -> Option<SkPath> {
        let r = drag_rect(self.start, self.current, self.square, self.center);
        let mut path = SkPath::new();
        match self.kind {
            ShapeKind::Rectangle => {
                if self.corner_radius > 0.0 {
                    path.add_round_rect(r, self.corner_radius, self.corner_radius);
                } else {
                    path.add_rect(r, 0);
                }
            }
            ShapeKind::Ellipse => path.add_oval(r, 1),
            ShapeKind::Triangle => {
                let pts = [Point::new(r.mid_x(), r.top), Point::new(r.right, r.bottom), Point::new(r.left, r.bottom)];
                if self.corner_radius > 0.0 {
                    add_rounded(&mut path, &pts, self.corner_radius);
                } else {
                    path.add_poly(&pts, true);
                }
            }
            ShapeKind::Polygon => {
                let sides = self.sides.clamp(3, 100);
                let star = self.star_ratio < 100.0;
                let count = if star { sides * 2 } else { sides };
                let pi = std::f32::consts::PI;
                let pts: Vec<Point> = (0..count)
                    .map(|i| {
                        let angle = -pi / 2.0 + i as f32 * pi * 2.0 / count as f32;
                        let scale = if star && i % 2 == 1 { self.star_ratio / 100.0 } else { 1.0 };
                        Point::new(r.mid_x() + angle.cos() * r.width() / 2.0 * scale, r.mid_y() + angle.sin() * r.height() / 2.0 * scale)
                    })
                    .collect();
                if self.corner_radius > 0.0 {
                    add_rounded(&mut path, &pts, self.corner_radius);
                } else {
                    path.add_poly(&pts, true);
                }
            }
            ShapeKind::Line => {
                let (a, b) = (self.start, self.current);
                let d = b - a;
                let length = d.length();
                if length < 0.5 {
                    return None;
                }
                let u = Point::new(d.x / length, d.y / length);
                let n = Point::new(-u.y * self.line_weight / 2.0, u.x * self.line_weight / 2.0);
                path.add_poly(&[a + n, b + n, b - n, a - n], true);
                let head = 10f32.max(self.line_weight * 4.0);
                let mut arrow = |tip: Point, dir: Point| {
                    let back = tip - Point::new(dir.x * head, dir.y * head);
                    let side = Point::new(-dir.y * head / 2.0, dir.x * head / 2.0);
                    // In the line's direction, as the two overlap and the path is filled by winding.
                    path.add_poly(&[tip, back - side, back + side], true);
                };
                if self.arrow_end {
                    arrow(b, u);
                }
                if self.arrow_start {
                    arrow(a, Point::new(-u.x, -u.y));
                }
            }
            ShapeKind::Custom => path.add_path(&custom_shape_path(self.custom, r)),
        }
        Some(path)
    }

    /// `Apply`: the shape onto the layer's pixels, into the active path, combined into the active shape layer, or
    /// as a new shape layer.
    fn apply(&mut self, host: &mut dyn EditorHost, path: &SkPath) {
        let settings = shape_settings();
        let history = self.kind.name();
        match settings.mode {
            ShapeToolMode::Pixels => {
                let Some(layer) = require_editable_layer(host, self.name()) else { return };
                let fill = color::from_color(host.foreground());
                let doc = host.document_mut().unwrap();
                let vector = path.to_vector_path(FillType::Winding);
                let changed = layer_ops::composite_path_solid(doc, layer, vector.to_path().as_ref(), FillType::Winding, true, fill, 1.0, LayerBlendMode::Normal);
                push_history(host, history);
                host.invalidate_canvas(Some(changed));
                return;
            }
            ShapeToolMode::Path => {
                let doc = host.document_mut().unwrap();
                let subs = path.to_vector_path(FillType::Winding).sub_paths;
                let target = match doc.active_path {
                    Some(ActivePath::Saved(i)) if i < doc.paths.len() => &mut doc.paths[i].path,
                    _ => doc.work_path.get_or_insert_with(VectorPath::default),
                };
                target.sub_paths.extend(subs);
                if doc.active_path.is_none() {
                    doc.active_path = Some(ActivePath::Work);
                }
                push_history(host, history);
                host.invalidate_overlay();
                return;
            }
            ShapeToolMode::Shape => {}
        }
        if settings.combine != PathCombine::NewLayer
            && let Some(layer) = host.document_mut().and_then(|d| d.active_mut())
            && let LayerContent::Shape(existing) = &mut layer.content
        {
            let op = match settings.combine {
                PathCombine::Subtract => PathOp::Difference,
                PathCombine::Intersect => PathOp::Intersect,
                PathCombine::Exclude => PathOp::Xor,
                _ => PathOp::Union,
            };
            // PathOps reads the layer's path with its own fill type.
            let mut current = super::path_edit::sk_to_bez(&path_to_sk(&existing.path));
            if matches!(existing.path.fill_type, FillType::EvenOdd | FillType::InverseEvenOdd) {
                current = super::path_edit::even_odd_to_nonzero(&current).unwrap_or(current);
            }
            // C# keeps the path when the operation fails.
            if let Some(combined) = path_op(&current, &super::path_edit::sk_to_bez(path), op) {
                existing.path = super::path_edit::from_bez(&combined, FillType::EvenOdd);
            }
            push_history(host, history);
            host.invalidate_canvas(None);
            return;
        }
        let custom;
        let name = if self.kind == ShapeKind::Custom {
            custom = custom_shape_name(self.custom);
            custom.as_str()
        } else {
            history
        };
        let foreground = host.foreground();
        let doc = host.document_mut().unwrap();
        let number = doc.all_layers().iter().filter(|l| l.name.starts_with(name)).count() + 1;
        let is_line = self.kind == ShapeKind::Line;
        let mut fill = if is_line {
            Some(settings.stroke.or(settings.fill).unwrap_or(foreground))
        } else {
            settings.fill.or(if settings.stroke.is_none() { Some(foreground) } else { None })
        };
        if settings.fill.is_none() && settings.stroke.is_none() {
            fill = Some(foreground);
        }
        let shape = ShapeContent {
            fill_color: fill,
            stroke_color: if is_line { None } else { settings.stroke },
            stroke_width: settings.stroke_width,
            stroke_alignment: settings.stroke_align,
            ..ShapeContent::new(path.to_vector_path(FillType::Winding))
        };
        doc.active_path = None;
        doc.add_layer(Layer::shape(format!("{name} {number}"), shape), None);
        push_history(host, history);
        host.invalidate_canvas(None);
    }
}

impl Tool for ShapeTool {
    fn id(&self) -> ToolId {
        match self.kind {
            ShapeKind::Rectangle => ToolId::Rectangle,
            ShapeKind::Ellipse => ToolId::Ellipse,
            ShapeKind::Triangle => ToolId::Triangle,
            ShapeKind::Polygon => ToolId::Polygon,
            ShapeKind::Line => ToolId::Line,
            ShapeKind::Custom => ToolId::CustomShape,
        }
    }
    fn name(&self) -> &'static str {
        tr(match self.kind {
            ShapeKind::Rectangle => s::ShapeTools_RectangleTool,
            ShapeKind::Ellipse => s::ShapeTools_EllipseTool,
            ShapeKind::Triangle => s::ShapeTools_TriangleTool,
            ShapeKind::Polygon => s::ShapeTools_PolygonTool,
            ShapeKind::Line => s::ShapeTools_LineTool,
            ShapeKind::Custom => s::ShapeTools_CustomShapeTool,
        })
    }
    fn hint(&self) -> &'static str {
        tr(if self.kind == ShapeKind::Line { s::ShapeTools_LineHint } else { s::ShapeTools_ShapeHint })
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.start = input.doc;
        self.current = input.doc;
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging {
            return;
        }
        self.current = if self.kind == ShapeKind::Line && input.shift() { constrain_45(self.start, input.doc) } else { input.doc };
        self.square = input.shift();
        self.center = input.alt();
        let r = drag_rect(self.start, self.current, self.square, self.center);
        let status = if self.kind == ShapeKind::Line {
            format_args(tr(s::ShapeTools_LengthInfo), &[&dotnet_fixed(Point::distance(self.start, self.current), 1)])
        } else {
            format_args(tr(s::Tools_SizeInfo), &[&dotnet_fixed(r.width(), 0), &dotnet_fixed(r.height(), 0)])
        };
        host.set_status(Some(status));
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        host.invalidate_overlay();
        let Some(path) = self.build_path() else { return };
        let b = path.bounds();
        if b.width() < 1.0 && b.height() < 1.0 {
            return;
        }
        self.apply(host, &path);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging {
            return;
        }
        if let Some(path) = self.build_path() {
            overlay.sk_path(&path, OverlayPen::Accent);
        }
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let settings = shape_settings();
        let mut options = vec![ToolOption::combo(
            "mode",
            None,
            ShapeToolMode::ALL.iter().map(|m| tr(m.key()).to_string()).collect(),
            ShapeToolMode::ALL.iter().position(|&m| m == settings.mode).unwrap_or(0),
            80.0,
        )];
        if settings.mode == ShapeToolMode::Shape {
            options.push(ToolOption::Label { text: tr(s::PropertiesPanel_FillColon).into(), tooltip: None });
            options.push(ToolOption::ColorButton {
                id: "fill",
                tooltip: tr(s::ShapeTools_FillColorTip).into(),
                value: settings.fill.unwrap_or(host.foreground()),
                allow_none: true,
                none: settings.fill.is_none() && settings.stroke.is_some(),
            });
            options.push(ToolOption::Label { text: tr(s::PropertiesPanel_StrokeColon).into(), tooltip: None });
            options.push(ToolOption::ColorButton {
                id: "stroke",
                tooltip: tr(s::ShapeTools_StrokeColorTip).into(),
                value: settings.stroke.unwrap_or(Color::BLACK),
                allow_none: true,
                none: settings.stroke.is_none(),
            });
            options.push(ToolOption::number("strokewidth", String::new(), 0.0, 1000.0, settings.stroke_width as f64, "0.#", Some("px".into())).with_increment(0.5).with_width(56.0));
            options.push(ToolOption::combo(
                "strokealign",
                None,
                StrokePosition::ALL.iter().map(|&p| tr(stroke_position_key(p)).to_string()).collect(),
                StrokePosition::ALL.iter().position(|&p| p == settings.stroke_align).unwrap_or(0),
                80.0,
            ));
            options.push(ToolOption::combo(
                "combine",
                Some(tr(s::ShapeTools_PathOpColon)),
                PathCombine::ALL.iter().map(|c| tr(c.key()).to_string()).collect(),
                PathCombine::ALL.iter().position(|&c| c == settings.combine).unwrap_or(0),
                100.0,
            ));
        }
        options.push(ToolOption::Separator);
        let radius = || ToolOption::number("radius", tr(s::HdrToningEditor_RadiusColon).into(), 0.0, 10000.0, self.corner_radius as f64, "0", Some("px".into()));
        match self.kind {
            ShapeKind::Rectangle | ShapeKind::Triangle => options.push(radius()),
            ShapeKind::Ellipse => {}
            ShapeKind::Polygon => {
                options.push(ToolOption::number("sides", tr(s::ShapeTools_SidesColon).into(), 3.0, 100.0, self.sides as f64, "0", None));
                options.push(ToolOption::number("starratio", tr(s::ShapeTools_StarRatioColon).into(), 1.0, 100.0, self.star_ratio as f64, "0", Some("%".into())));
                options.push(radius());
            }
            ShapeKind::Line => {
                options.push(ToolOption::number("weight", tr(s::ShapeTools_WeightColon).into(), 0.5, 1000.0, self.line_weight as f64, "0.#", Some("px".into())).with_increment(0.5));
                options.push(ToolOption::check("arrowstart", s::ShapeTools_StartArrow, self.arrow_start));
                options.push(ToolOption::check("arrowend", s::ShapeTools_EndArrow, self.arrow_end));
            }
            ShapeKind::Custom => options.push(ToolOption::combo(
                "custom",
                Some(tr(s::ShapeTools_ShapeColon)),
                (0..custom_shape_count()).map(custom_shape_name).collect(),
                self.custom,
                140.0,
            )),
        }
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("mode", OptionValue::Index(i)) => {
                if let Some(&m) = ShapeToolMode::ALL.get(i) {
                    update(|s| s.mode = m);
                }
                host.refresh_options();
            }
            ("fill", OptionValue::Color(c)) => update(|s| s.fill = c),
            ("stroke", OptionValue::Color(c)) => update(|s| s.stroke = c),
            ("strokewidth", OptionValue::Number(v)) => update(|s| s.stroke_width = v as f32),
            ("strokealign", OptionValue::Index(i)) => {
                if let Some(&p) = StrokePosition::ALL.get(i) {
                    update(|s| s.stroke_align = p);
                }
            }
            ("combine", OptionValue::Index(i)) => {
                if let Some(&c) = PathCombine::ALL.get(i) {
                    update(|s| s.combine = c);
                }
            }
            ("radius", OptionValue::Number(v)) => self.corner_radius = v as f32,
            ("sides", OptionValue::Number(v)) => self.sides = v as i32,
            ("starratio", OptionValue::Number(v)) => self.star_ratio = v as f32,
            ("weight", OptionValue::Number(v)) => self.line_weight = v as f32,
            ("arrowstart", OptionValue::Bool(v)) => self.arrow_start = v,
            ("arrowend", OptionValue::Bool(v)) => self.arrow_end = v,
            ("custom", OptionValue::Index(i)) => self.custom = i.min(custom_shape_count() - 1),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::FillType;

    #[test]
    fn defined_custom_shapes_come_after_the_defaults() {
        // A 20 x 40 rectangle away from the origin becomes the 100 x 100 box, then any bounds.
        let mut sk = SkPath::new();
        sk.add_rect(Rect::new(10.0, 20.0, 30.0, 60.0), 0);
        let before = custom_shape_count();
        assert!(before >= CUSTOM_SHAPES.len());
        define_custom_shape("Box".into(), &sk.to_vector_path(FillType::Winding));
        let index = custom_shape_count() - 1;
        assert_eq!(index, before);
        assert_eq!(custom_shape_name(index), "Box");
        assert_eq!(custom_shape_path(index, Rect::new(5.0, 5.0, 205.0, 105.0)).bounds(), Rect::new(5.0, 5.0, 205.0, 105.0));
        // The defaults keep their names and places.
        assert_eq!(custom_shape_name(0), tr(CUSTOM_SHAPES[0].name));
    }

    #[test]
    fn a_shape_added_to_a_saved_path_makes_no_work_path() {
        use super::super::test_host::{TestHost, at};
        let mut host = TestHost::new(crate::surface::new_pixmap(40, 30));
        host.doc.paths.push(crate::NamedPath { name: "Mine".into(), path: VectorPath::default() });
        host.doc.active_path = Some(ActivePath::Saved(0));
        let settings = shape_settings();
        set_shape_settings(ShapeSettings { mode: ShapeToolMode::Path, ..settings });
        let mut tool = ShapeTool::new(ShapeKind::Rectangle);
        tool.pointer_down(&mut host, &at(5.0, 5.0));
        tool.pointer_move(&mut host, &at(25.0, 20.0));
        tool.pointer_up(&mut host, &at(25.0, 20.0));
        set_shape_settings(settings);
        assert_eq!(host.doc.paths[0].path.sub_paths.len(), 1);
        assert!(host.doc.work_path.is_none());
    }
}
