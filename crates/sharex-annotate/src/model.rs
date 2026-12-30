//! The annotation model, matching `ShareX.ImageEditor/Core/Annotations`.

use crate::geometry::{distance_to_segment, sample_quadratic, Point, Rect};
use sharex_theme::Rgba8;
use std::sync::Arc;
use uuid::Uuid;

/// An image owned by an annotation (inserted images, clones, emoji, cursors). Shared between undo snapshots;
/// two values are equal when they are the same image.
#[derive(Clone)]
pub struct SharedImage(pub Arc<image::RgbaImage>);

impl SharedImage {
    pub fn new(image: image::RgbaImage) -> Self {
        Self(Arc::new(image))
    }

    pub fn width(&self) -> u32 {
        self.0.width()
    }

    pub fn height(&self) -> u32 {
        self.0.height()
    }
}

impl PartialEq for SharedImage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for SharedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedImage({}x{})", self.0.width(), self.0.height())
    }
}

/// The editor tools, in the order of `EditorTool.cs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditorTool {
    #[default]
    Select,
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Freehand,
    Text,
    SpeechBalloon,
    Step,
    Image,
    Clone,
    Emoji,
    Cursor,
    Highlight,
    SmartEraser,
    Blur,
    Pixelate,
    Magnify,
    Spotlight,
    Crop,
    CutOut,
}

impl EditorTool {
    /// Whether the tool draws a new annotation by dragging.
    pub fn creates_annotation(self) -> bool {
        !matches!(self, EditorTool::Select | EditorTool::Crop | EditorTool::CutOut)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BorderStyle {
    #[default]
    Solid,
    Dash,
    Dot,
    DashDot,
    DashDotDot,
}

impl BorderStyle {
    /// Dash pattern in multiples of the stroke width, as Avalonia's `StrokeDashArray` (BorderStyleDashHelper).
    pub fn dash_pattern(self) -> &'static [f32] {
        match self {
            BorderStyle::Solid => &[],
            BorderStyle::Dash => &[3.0, 1.0],
            BorderStyle::Dot => &[1.0, 1.0],
            BorderStyle::DashDot => &[3.0, 1.0, 1.0, 1.0],
            BorderStyle::DashDotDot => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        }
    }

    /// Solid lines get round caps, dashed lines flat ones.
    pub fn round_cap(self) -> bool {
        self == BorderStyle::Solid
    }

    pub const ALL: [BorderStyle; 5] =
        [BorderStyle::Solid, BorderStyle::Dash, BorderStyle::Dot, BorderStyle::DashDot, BorderStyle::DashDotDot];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ArrowStyle {
    #[default]
    Classic,
    Modern,
    Double,
    Basic,
    Line,
}

impl ArrowStyle {
    pub const ALL: [ArrowStyle; 5] =
        [ArrowStyle::Classic, ArrowStyle::Modern, ArrowStyle::Double, ArrowStyle::Basic, ArrowStyle::Line];

    /// Head size as a multiple of the stroke width.
    pub fn head_width_multiplier(self) -> f32 {
        match self {
            ArrowStyle::Line | ArrowStyle::Basic => 1.75,
            ArrowStyle::Modern => 3.0,
            ArrowStyle::Classic | ArrowStyle::Double => 2.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StepType {
    #[default]
    Numeric,
    UppercaseLetter,
    LowercaseLetter,
    UppercaseRoman,
    LowercaseRoman,
}

impl StepType {
    pub const ALL: [StepType; 5] = [
        StepType::Numeric,
        StepType::UppercaseLetter,
        StepType::LowercaseLetter,
        StepType::UppercaseRoman,
        StepType::LowercaseRoman,
    ];

    /// Formats a step number, as `StepTypeFormatter.Format`.
    pub fn format(self, value: i32) -> String {
        if value <= 0 {
            return value.to_string();
        }
        match self {
            StepType::Numeric => value.to_string(),
            StepType::UppercaseLetter => alphabetic(value),
            StepType::LowercaseLetter => alphabetic(value).to_lowercase(),
            StepType::UppercaseRoman => roman(value),
            StepType::LowercaseRoman => roman(value).to_lowercase(),
        }
    }

    pub fn preview_text(self) -> &'static str {
        match self {
            StepType::Numeric => "1, 2, 3 ...",
            StepType::UppercaseLetter => "A, B, C ...",
            StepType::LowercaseLetter => "a, b, c ...",
            StepType::UppercaseRoman => "I, II, III ...",
            StepType::LowercaseRoman => "i, ii, iii ...",
        }
    }
}

/// The cursor images of the Cursor tool (`CursorType.cs`), named after the Windows cursors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorType {
    AppStarting,
    Arrow,
    Cross,
    #[default]
    Default,
    Hand,
    Help,
    HSplit,
    IBeam,
    No,
    NoMove2D,
    NoMoveHoriz,
    NoMoveVert,
    PanEast,
    PanNE,
    PanNorth,
    PanNW,
    PanSE,
    PanSouth,
    PanSW,
    PanWest,
    SizeAll,
    SizeNESW,
    SizeNS,
    SizeNWSE,
    SizeWE,
    UpArrow,
    VSplit,
    WaitCursor,
}

impl CursorType {
    pub const ALL: [CursorType; 28] = [
        CursorType::AppStarting,
        CursorType::Arrow,
        CursorType::Cross,
        CursorType::Default,
        CursorType::Hand,
        CursorType::Help,
        CursorType::HSplit,
        CursorType::IBeam,
        CursorType::No,
        CursorType::NoMove2D,
        CursorType::NoMoveHoriz,
        CursorType::NoMoveVert,
        CursorType::PanEast,
        CursorType::PanNE,
        CursorType::PanNorth,
        CursorType::PanNW,
        CursorType::PanSE,
        CursorType::PanSouth,
        CursorType::PanSW,
        CursorType::PanWest,
        CursorType::SizeAll,
        CursorType::SizeNESW,
        CursorType::SizeNS,
        CursorType::SizeNWSE,
        CursorType::SizeWE,
        CursorType::UpArrow,
        CursorType::VSplit,
        CursorType::WaitCursor,
    ];
}

fn alphabetic(value: i32) -> String {
    let mut out = Vec::new();
    let mut current = value;
    while current > 0 {
        current -= 1;
        out.push(b'A' + (current % 26) as u8);
        current /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

fn roman(value: i32) -> String {
    const SYMBOLS: [(i32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    let mut remaining = value;
    for (v, s) in SYMBOLS {
        while remaining >= v {
            out.push_str(s);
            remaining -= v;
        }
    }
    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlignment {
    Left,
    #[default]
    Center,
    Right,
}

/// A drop shadow under an annotation (`DropShadowEffect` in ShareX).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Rgba8,
    pub blur_radius: f32,
    pub opacity: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl Default for Shadow {
    fn default() -> Self {
        Self { color: Rgba8::argb(0x80000000), blur_radius: 4.0, opacity: 1.0, offset_x: 3.0, offset_y: 3.0 }
    }
}

/// Text formatting shared by the text, speech balloon and step annotations.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub color: Rgba8,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub alignment: TextAlignment,
}

/// A quadratic curve anchor for lines and arrows (`ICurvedSegmentAnnotation`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Curve {
    /// The point on the curve the user dragged; the midpoint when not activated.
    pub point: Point,
    pub activated: bool,
}

/// Per-kind annotation data.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Rectangle { corner_radius: f32, border_style: BorderStyle },
    Ellipse { border_style: BorderStyle },
    Line { border_style: BorderStyle, curve: Curve },
    Arrow { style: ArrowStyle, rounded_corners: bool, curve: Curve },
    Freehand { points: Vec<Point>, border_style: BorderStyle, arrow_head: bool },
    Highlight,
    Blur { amount: f32, ellipse: bool },
    Pixelate { amount: f32, ellipse: bool },
    Magnify { zoom: f32, ellipse: bool, border_style: BorderStyle },
    Spotlight { darken_opacity: u8, blur: f32, ellipse: bool },
    /// Hides content with a matching pair of stretched edges, or a solid color (`SmartEraserAnnotation`).
    SmartEraser { fill: EraserFill },
    Step { number: i32, step_type: StepType, text: TextStyle, tail: Option<Point>, tail_enabled: bool },
    Text { text: String, style: TextStyle },
    /// A rounded box of text with a tail pointing at `tail` (`SpeechBalloonAnnotation`). `tail` is `None` until it is
    /// first set, and then sits under the body ([`crate::balloon::default_tail`]); `tail_placed` once the user drags
    /// it, after which it stays where it is on the canvas while the body moves. The tail is in the body's unrotated
    /// frame, so it turns with the body.
    SpeechBalloon {
        text: String,
        style: TextStyle,
        corner_radius: f32,
        tail: Option<Point>,
        tail_placed: bool,
        tail_enabled: bool,
    },
    /// A bitmap stretched over the annotation's rectangle: the Image, Clone, Emoji and Cursor tools
    /// (`ImageAnnotation` and its subclasses); `path` is the source file, if any.
    Image { image: SharedImage, path: Option<String> },
    /// An emoji sticker (`EmojiAnnotation`): the emoji's code points as hex (`1f600`, sequences joined by spaces or
    /// dashes) and its catalog name. The renderer draws the glyph at the annotation's size, so it stays sharp.
    Emoji { unicode: String, name: String },
}

/// One annotation drawn on the image. Coordinates are image pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: Uuid,
    pub tool: EditorTool,
    pub stroke_color: Rgba8,
    pub stroke_width: f32,
    pub fill_color: Rgba8,
    pub shadow: Option<Shadow>,
    pub start: Point,
    pub end: Point,
    /// Rotation in degrees around the bounds center.
    pub rotation: f32,
    pub kind: Kind,
}

impl Annotation {
    pub fn new(tool: EditorTool, kind: Kind, start: Point) -> Self {
        Self {
            id: Uuid::new_v4(),
            tool,
            stroke_color: Rgba8::argb(0xFFEF4444),
            stroke_width: 4.0,
            fill_color: Rgba8::TRANSPARENT,
            shadow: None,
            start,
            end: start,
            rotation: 0.0,
            kind,
        }
    }

    pub fn is_effect(&self) -> bool {
        matches!(
            self.kind,
            Kind::Highlight | Kind::Blur { .. } | Kind::Pixelate { .. } | Kind::Magnify { .. } | Kind::Spotlight { .. }
        )
    }

    pub fn curve(&self) -> Option<&Curve> {
        match &self.kind {
            Kind::Line { curve, .. } => Some(curve),
            Kind::Arrow { curve, style, .. } if *style != ArrowStyle::Modern => Some(curve),
            _ => None,
        }
    }

    pub fn curve_mut(&mut self) -> Option<&mut Curve> {
        match &mut self.kind {
            Kind::Line { curve, .. } => Some(curve),
            Kind::Arrow { curve, style, .. } if *style != ArrowStyle::Modern => Some(curve),
            _ => None,
        }
    }

    /// Whether a curved segment's anchor is away from the midpoint (`CurvedSegmentHelper.HasCurve`).
    pub fn has_curve(&self) -> bool {
        match self.curve() {
            Some(c) if c.activated => c.point.distance(self.start.midpoint(self.end)) > 0.5,
            _ => false,
        }
    }

    /// The point a segment's curve passes through: where its middle handle was dragged, else the midpoint.
    pub fn curve_anchor(&self) -> Point {
        match self.curve() {
            Some(c) if c.activated => c.point,
            _ => self.start.midpoint(self.end),
        }
    }

    /// The quadratic control point that makes the curve pass through the anchor.
    pub fn quadratic_control(&self) -> Point {
        let anchor = self.curve_anchor();
        Point::new(2.0 * anchor.x - 0.5 * (self.start.x + self.end.x), 2.0 * anchor.y - 0.5 * (self.start.y + self.end.y))
    }

    /// The points along a segment annotation (a sampled curve or its two ends).
    pub fn segment_points(&self) -> Vec<Point> {
        if self.has_curve() {
            sample_quadratic(self.start, self.quadratic_control(), self.end, 24)
        } else {
            vec![self.start, self.end]
        }
    }

    /// The rectangle spanned by the drawing points (`Annotation.GetBounds`).
    pub fn rect(&self) -> Rect {
        Rect::from_points(self.start, self.end)
    }

    /// The step circle radius for a given text width and height, as `NumberAnnotation.CalculateRadius`
    /// (text measured with a font of `font_size * 0.6`).
    pub fn step_radius(font_size: f32, text_width: f32, text_height: f32) -> f32 {
        let base = (font_size * 0.7).max(12.0);
        let padding = (font_size * 0.35).max(6.0);
        base.max(text_width.max(text_height) * 0.5 + padding)
    }

    /// The annotation's bounds in image pixels, before rotation.
    pub fn bounds(&self, step_radius: impl Fn(&Annotation) -> f32) -> Rect {
        match &self.kind {
            Kind::Line { .. } | Kind::Arrow { .. } => {
                Rect::bounding(self.segment_points()).unwrap_or(Rect::EMPTY)
            }
            Kind::Freehand { points, .. } => Rect::bounding(points.iter().copied()).unwrap_or(Rect::EMPTY),
            Kind::Step { .. } => {
                let r = step_radius(self);
                Rect::new(self.start.x - r, self.start.y - r, self.start.x + r, self.start.y + r)
            }
            _ => self.rect(),
        }
    }

    /// Hit test in image pixels, as each annotation's `HitTest` in ShareX.
    pub fn hit_test(&self, p: Point, tolerance: f32, step_radius: impl Fn(&Annotation) -> f32) -> bool {
        let bounds = self.bounds(&step_radius);
        let unrotated = if self.rotation != 0.0 { p.rotate_around(bounds.center(), -self.rotation) } else { p };
        match &self.kind {
            Kind::Line { .. } | Kind::Arrow { .. } => {
                let pts = self.segment_points();
                pts.windows(2).any(|w| distance_to_segment(p, w[0], w[1]) <= tolerance)
            }
            Kind::Freehand { points, .. } => {
                if !bounds.inflate(tolerance, tolerance).contains(p) {
                    return false;
                }
                points.windows(2).any(|w| distance_to_segment(p, w[0], w[1]) <= tolerance)
            }
            Kind::Ellipse { .. } => ellipse_contains(bounds, unrotated, tolerance),
            Kind::Blur { ellipse, .. } | Kind::Pixelate { ellipse, .. } | Kind::Magnify { ellipse, .. } if *ellipse => {
                ellipse_contains(bounds.inflate(tolerance, tolerance), unrotated, 0.0)
            }
            Kind::Spotlight { ellipse: true, .. } => ellipse_contains(bounds.inflate(tolerance, tolerance), p, 0.0),
            Kind::Step { .. } => {
                let r = step_radius(self);
                p.distance(self.start) <= r + tolerance
            }
            Kind::SpeechBalloon { .. } => {
                bounds.inflate(tolerance, tolerance).contains(unrotated)
                    || self.balloon_tail_polygon().is_some_and(|t| crate::balloon::tail_hit_test(unrotated, t, tolerance))
            }
            _ => bounds.inflate(tolerance, tolerance).contains(unrotated),
        }
    }

    /// Moves every point of the annotation.
    pub fn move_by(&mut self, dx: f32, dy: f32) {
        let d = Point::new(dx, dy);
        // A placed tail stays where it is on the canvas (`SpeechBalloonAnnotation.MoveBy`).
        if let Kind::SpeechBalloon { tail_placed: true, .. } = self.kind {
            let world = self.balloon_world_tail();
            self.start = self.start + d;
            self.end = self.end + d;
            if self.rotation != 0.0 {
                self.set_balloon_tail_from_world(world);
            }
            return;
        }
        self.start = self.start + d;
        self.end = self.end + d;
        match &mut self.kind {
            Kind::Freehand { points, .. } => points.iter_mut().for_each(|p| *p = *p + d),
            Kind::Line { curve, .. } | Kind::Arrow { curve, .. } if curve.activated => curve.point = curve.point + d,
            Kind::Step { tail: Some(t), .. } | Kind::SpeechBalloon { tail: Some(t), .. } => *t = *t + d,
            _ => {}
        }
    }

    /// Moves the annotation with all its points, a placed balloon tail included (the paste and duplicate offset).
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let d = Point::new(dx, dy);
        self.transform_points(|p| p + d);
    }

    /// The text formatting of text, step and speech balloon annotations.
    pub fn text_style(&self) -> Option<&TextStyle> {
        match &self.kind {
            Kind::Text { style, .. } | Kind::Step { text: style, .. } | Kind::SpeechBalloon { style, .. } => Some(style),
            _ => None,
        }
    }

    pub fn text_style_mut(&mut self) -> Option<&mut TextStyle> {
        match &mut self.kind {
            Kind::Text { style, .. } | Kind::Step { text: style, .. } | Kind::SpeechBalloon { style, .. } => Some(style),
            _ => None,
        }
    }

    /// Applies `f` to every point (used for crop, rotate and resize of the image).
    pub fn transform_points(&mut self, f: impl Fn(Point) -> Point) {
        self.start = f(self.start);
        self.end = f(self.end);
        self.transform_extra_points(f);
    }

    /// Applies `f` to the points besides start and end: freehand points, curve anchors, tails
    /// (`TransformAdditionalPoints`).
    pub fn transform_extra_points(&mut self, f: impl Fn(Point) -> Point) {
        match &mut self.kind {
            Kind::Freehand { points, .. } => points.iter_mut().for_each(|p| *p = f(*p)),
            Kind::Line { curve, .. } | Kind::Arrow { curve, .. } => curve.point = f(curve.point),
            Kind::Step { tail: Some(t), .. } | Kind::SpeechBalloon { tail: Some(t), .. } => *t = f(*t),
            _ => {}
        }
    }

    /// Sets both ends of a segment, keeping a neutral curve anchor on the midpoint (`SetEndpoints`).
    pub fn set_segment_ends(&mut self, start: Point, end: Point) {
        let neutral = self.curve().is_some_and(|c| c.activated) && !self.has_curve();
        self.start = start;
        self.end = end;
        if let Some(c) = self.curve_mut()
            && (neutral || !c.activated)
        {
            c.point = start.midpoint(end);
        }
    }
}

fn ellipse_contains(rect: Rect, p: Point, tolerance: f32) -> bool {
    let rx = rect.width() / 2.0 + tolerance;
    let ry = rect.height() / 2.0 + tolerance;
    if rx <= 0.0 || ry <= 0.0 {
        return false;
    }
    let c = rect.center();
    let (dx, dy) = (p.x - c.x, p.y - c.y);
    (dx * dx) / (rx * rx) + (dy * dy) / (ry * ry) <= 1.0
}

/// How a smart eraser fills its rectangle (`SmartEraserFillMode` and `EdgePixels`).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum EraserFill {
    /// The annotation's fill color: the color sampled where drawing started.
    #[default]
    Solid,
    /// The matching left and right columns stretched across: one color per row, top to bottom.
    StretchHorizontally(Vec<Rgba8>),
    /// The matching top and bottom rows stretched down: one color per column, left to right.
    StretchVertically(Vec<Rgba8>),
}

impl EraserFill {
    /// `ConfigureFill`: matching left/right columns are preferred, then matching top/bottom rows, else a solid fill.
    pub fn configure(source: &image::RgbaImage, r: crate::geometry::Rect) -> EraserFill {
        let (w, h) = (source.width() as i32, source.height() as i32);
        if w <= 0 || h <= 0 {
            return EraserFill::Solid;
        }
        let left = (r.left.floor() as i32).clamp(0, w - 1);
        let top = (r.top.floor() as i32).clamp(0, h - 1);
        let right = ((r.right.ceil() as i32).saturating_sub(1).max(left)).clamp(0, w - 1);
        let bottom = ((r.bottom.ceil() as i32).saturating_sub(1).max(top)).clamp(0, h - 1);
        let px = |x: i32, y: i32| {
            let [r, g, b, a] = source.get_pixel(x as u32, y as u32).0;
            Rgba8 { r, g, b, a }
        };
        if (top..=bottom).all(|y| px(left, y) == px(right, y)) {
            return EraserFill::StretchHorizontally((top..=bottom).map(|y| px(left, y)).collect());
        }
        if (left..=right).all(|x| px(x, top) == px(x, bottom)) {
            return EraserFill::StretchVertically((left..=right).map(|x| px(x, top)).collect());
        }
        EraserFill::Solid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_formats() {
        assert_eq!(StepType::UppercaseLetter.format(1), "A");
        assert_eq!(StepType::UppercaseLetter.format(27), "AA");
        assert_eq!(StepType::LowercaseRoman.format(14), "xiv");
        assert_eq!(StepType::Numeric.format(0), "0");
    }

    #[test]
    fn rectangle_hit_test() {
        let mut a = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: 0.0, border_style: BorderStyle::Solid }, Point::new(10.0, 10.0));
        a.end = Point::new(50.0, 40.0);
        assert!(a.hit_test(Point::new(30.0, 20.0), 5.0, |_| 0.0));
        assert!(!a.hit_test(Point::new(60.0, 20.0), 5.0, |_| 0.0));
    }

    #[test]
    fn curve_through_anchor() {
        let mut a = Annotation::new(EditorTool::Line, Kind::Line { border_style: BorderStyle::Solid, curve: Curve::default() }, Point::new(0.0, 0.0));
        a.end = Point::new(100.0, 0.0);
        *a.curve_mut().unwrap() = Curve { point: Point::new(50.0, 40.0), activated: true };
        assert!(a.has_curve());
        let pts = a.segment_points();
        // The middle sample lies on the anchor.
        assert!(pts[12].distance(Point::new(50.0, 40.0)) < 0.01);
    }
}

#[cfg(test)]
mod eraser_tests {
    use super::*;

    #[test]
    fn eraser_prefers_matching_columns_then_rows() {
        // Horizontal stripes: left and right columns match, so rows are stretched across.
        let stripes = image::RgbaImage::from_fn(10, 10, |_, y| image::Rgba([y as u8 * 20, 0, 0, 255]));
        match EraserFill::configure(&stripes, Rect::new(2.0, 2.0, 6.0, 5.0)) {
            EraserFill::StretchHorizontally(c) => assert_eq!(c.iter().map(|c| c.r).collect::<Vec<_>>(), vec![40, 60, 80]),
            other => panic!("{other:?}"),
        }
        // Vertical stripes: columns differ, rows match.
        let bars = image::RgbaImage::from_fn(10, 10, |x, _| image::Rgba([0, x as u8 * 20, 0, 255]));
        assert!(matches!(EraserFill::configure(&bars, Rect::new(2.0, 2.0, 6.0, 5.0)), EraserFill::StretchVertically(c) if c.len() == 4));
        // A diagonal gradient matches neither.
        let diag = image::RgbaImage::from_fn(10, 10, |x, y| image::Rgba([(x + y) as u8 * 10, 0, 0, 255]));
        assert_eq!(EraserFill::configure(&diag, Rect::new(2.0, 2.0, 6.0, 5.0)), EraserFill::Solid);
    }
}
