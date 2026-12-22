//! Shape layers: a vector path with a fill and a stroke (`Core/ShapeLayer.cs`).

use tiny_skia::{LineCap, LineJoin, Paint, Pixmap, Stroke, StrokeDash, Transform};

use crate::color::Color;
use crate::geometry::Rect;
use crate::vector::VectorPath;

/// Where a stroke sits on the outline (`StrokePosition`), also used by layer styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokePosition {
    #[default]
    Outside,
    Inside,
    Center,
}

impl StrokePosition {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [StrokePosition; 3] = [StrokePosition::Outside, StrokePosition::Inside, StrokePosition::Center];

    pub fn id(self) -> &'static str {
        match self {
            StrokePosition::Outside => "Outside",
            StrokePosition::Inside => "Inside",
            StrokePosition::Center => "Center",
        }
    }

    pub fn from_id(id: &str) -> Option<StrokePosition> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// Stroke ends (`SKStrokeCap`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Stroke corners (`SKStrokeJoin`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// A shape layer's content (`ShapeLayer`).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeContent {
    pub path: VectorPath,
    pub fill_color: Option<Color>,
    pub stroke_color: Option<Color>,
    pub stroke_width: f32,
    pub stroke_alignment: StrokePosition,
    pub dashed: bool,
    pub stroke_cap: StrokeCap,
    pub stroke_join: StrokeJoin,
}

impl ShapeContent {
    /// A gray-filled shape with no stroke, as `new ShapeLayer(name, path)` starts.
    pub fn new(path: VectorPath) -> Self {
        Self {
            path,
            fill_color: Some(Color::rgb(0x80, 0x80, 0x80)),
            stroke_color: None,
            stroke_width: 3.0,
            stroke_alignment: StrokePosition::Center,
            dashed: false,
            stroke_cap: StrokeCap::Butt,
            stroke_join: StrokeJoin::Miter,
        }
    }

    /// The path's bounds grown by the stroke, or by 1 without one (`GetContentBounds`).
    pub fn content_bounds(&self) -> Rect {
        let mut bounds = self.path.bounds();
        let inflate = if self.stroke_color.is_some() { self.stroke_width + 2.0 } else { 1.0 };
        bounds.inflate(inflate, inflate);
        bounds
    }

    /// Draws the shape in document coordinates moved by `offset` (`RenderContent`): the fill, then the stroke,
    /// clipped to the inside or the outside of the path for an inside or outside stroke, twice as wide so the
    /// visible half has the set width. An inverse fill type fills like the plain one: tiny-skia has no inverse
    /// fills, and the editor's tools never make one.
    pub fn render(&self, target: &mut Pixmap, offset: Transform) {
        let Some(path) = self.path.to_path() else { return };
        let rule = self.path.fill_type.rule();
        if let Some(fill) = self.fill_color {
            target.fill_path(&path, &paint(fill), rule, offset, None);
        }
        if let Some(stroke_color) = self.stroke_color
            && self.stroke_width > 0.0
        {
            let width = if self.stroke_alignment == StrokePosition::Center { self.stroke_width } else { self.stroke_width * 2.0 };
            let stroke = Stroke {
                width,
                line_cap: match self.stroke_cap {
                    StrokeCap::Butt => LineCap::Butt,
                    StrokeCap::Round => LineCap::Round,
                    StrokeCap::Square => LineCap::Square,
                },
                line_join: match self.stroke_join {
                    StrokeJoin::Miter => LineJoin::Miter,
                    StrokeJoin::Round => LineJoin::Round,
                    StrokeJoin::Bevel => LineJoin::Bevel,
                },
                dash: if self.dashed { StrokeDash::new(vec![width * 2.0, width * 2.0], 0.0) } else { None },
                ..Stroke::default()
            };
            let clip = match self.stroke_alignment {
                StrokePosition::Center => None,
                alignment => {
                    let mut mask = tiny_skia::Mask::new(target.width(), target.height()).expect("mask size");
                    mask.fill_path(&path, rule, true, offset);
                    if alignment == StrokePosition::Outside {
                        mask.invert();
                    }
                    Some(mask)
                }
            };
            target.stroke_path(&path, &paint(stroke_color), &stroke, offset, clip.as_ref());
        }
    }
}

pub(crate) fn paint(c: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = true;
    paint
}
