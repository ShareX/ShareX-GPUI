//! Text and shapes as pictures, drawn by the image editor's own renderer, so they look as they do there.

use crate::model::{Align, Color, Content, Shape, ShapeKind, Text};
use crate::scene::{shape_margin, shape_room, LAYOUT_HEIGHT};
use sharex_annotate::{Annotation, ArrowStyle, BorderStyle, Curve, Document, EditorTool, Kind, Point, Rgba8, Shadow, TextAlignment, TextStyle};
use sharex_render::{Renderer, View};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The room between text and the edge of its box, in font sizes.
const BOX_ROOM: f32 = 0.28;

/// A part of the canvas's height in layout pixels. The window sets none below nothing or near [`MOST`]: those are a
/// damaged project's, and can't be drawn.
fn pixels(part: f64) -> f32 {
    (part.clamp(0.0, MOST) * LAYOUT_HEIGHT) as f32
}

/// The largest part of the canvas's height that is drawn as it is.
const MOST: f64 = 100.0;

fn rgba(c: Color) -> Rgba8 {
    let [r, g, b, a] = c.0;
    Rgba8 { r, g, b, a }
}

fn style(t: &Text) -> TextStyle {
    TextStyle {
        color: rgba(t.color),
        font_family: t.font.clone(),
        font_size: pixels(t.size).clamp(4.0, 2000.0),
        bold: t.bold,
        italic: t.italic,
        alignment: match t.align {
            Align::Left => TextAlignment::Left,
            Align::Center => TextAlignment::Center,
            Align::Right => TextAlignment::Right,
        },
    }
}

fn outline(t: &Text) -> f32 {
    pixels(t.outline)
}

/// The room a box or a shadow needs around the text.
fn room(t: &Text) -> f32 {
    let size = pixels(t.size);
    if t.background.is_some() { size * BOX_ROOM } else if t.shadow { size * 0.12 } else { 0.0 }
}

thread_local! {
    /// Texts measured lately, with their sizes: the same ones are asked for by every picture, click and move of the pointer.
    static MEASURED: RefCell<VecDeque<(Text, (f32, f32))>> = const { RefCell::new(VecDeque::new()) };
}

/// A text's size in layout pixels, with its box.
pub(crate) fn text_size(t: &Text) -> (f32, f32) {
    const KEPT: usize = 32;
    MEASURED.with_borrow_mut(|measured| {
        if let Some((_, size)) = measured.iter().find(|(known, _)| known == t) {
            return *size;
        }
        let size = measure(t);
        measured.truncate(KEPT - 1);
        measured.push_front((t.clone(), size));
        size
    })
}

fn measure(t: &Text) -> (f32, f32) {
    // Empty text keeps a place to click.
    let text = if t.text.trim().is_empty() { " " } else { &t.text };
    let (w, h) = sharex_render::text_natural_size(text, &style(t), outline(t));
    let room = room(t) * 2.0;
    ((w + room).ceil().max(16.0), (h + room).ceil().max(16.0))
}

fn shadow(size: f32) -> Shadow {
    Shadow { color: Rgba8::argb(0xA0000000), blur_radius: size, opacity: 1.0, offset_x: size * 0.4, offset_y: size * 0.4 }
}

/// A number that changes when the drawing does.
pub(crate) fn key(content: &Content) -> u64 {
    // The file's own form has every property.
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(content).unwrap_or_default().hash(&mut hasher);
    hasher.finish()
}

fn text_drawing(t: &Text) -> Vec<Annotation> {
    let (w, h) = text_size(t);
    let mut drawn = Vec::new();
    if let Some(background) = t.background {
        let radius = pixels(t.size) * 0.22;
        let mut a = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: radius, border_style: BorderStyle::Solid }, Point::new(0.0, 0.0));
        a.end = Point::new(w, h);
        a.stroke_width = 0.0;
        a.stroke_color = Rgba8::TRANSPARENT;
        a.fill_color = rgba(background);
        drawn.push(a);
    }
    let room = room(t);
    let mut a = Annotation::new(EditorTool::Text, Kind::Text { text: t.text.clone(), style: style(t) }, Point::new(room, room));
    // A pixel over, so rounding can't wrap the last word.
    a.end = Point::new(w - room + 1.0, h - room);
    a.stroke_width = outline(t);
    a.stroke_color = rgba(t.outline_color);
    a.shadow = t.shadow.then(|| shadow(pixels(t.size) * 0.09));
    drawn.push(a);
    drawn
}

fn shape_drawing(s: &Shape, (w, h): (f32, f32)) -> Vec<Annotation> {
    let stroke = pixels(s.stroke);
    let half = pixels(shape_margin(s));
    let (tool, kind) = match s.kind {
        ShapeKind::Rectangle => (EditorTool::Rectangle, Kind::Rectangle { corner_radius: pixels(s.radius), border_style: BorderStyle::Solid }),
        ShapeKind::Ellipse => (EditorTool::Ellipse, Kind::Ellipse { border_style: BorderStyle::Solid }),
        ShapeKind::Line => (EditorTool::Line, Kind::Line { border_style: BorderStyle::Solid, curve: Curve::default() }),
        ShapeKind::Arrow => (EditorTool::Arrow, Kind::Arrow { style: ArrowStyle::Classic, rounded_corners: true, curve: Curve::default() }),
    };
    let mut a = Annotation::new(tool, kind, Point::new(half, half));
    a.end = Point::new(w - half, h - half);
    if s.kind.is_line() {
        (a.start, a.end) = (Point::new(half, h / 2.0), Point::new(w - half, h / 2.0));
    }
    a.stroke_width = stroke;
    a.stroke_color = rgba(s.stroke_color);
    a.fill_color = rgba(s.fill);
    a.shadow = s.shadow.then(|| shadow((0.006 * LAYOUT_HEIGHT) as f32));
    vec![a]
}

/// Draws text or a shape `size` pixels large, with straight alpha. `None` for a clip that isn't drawn.
pub(crate) fn draw(content: &Content, renderer: &mut Renderer, size: (u32, u32)) -> Option<image::RgbaImage> {
    let (layout, annotations) = match content {
        Content::Text(t) => (text_size(t), text_drawing(t)),
        Content::Shape(s) => {
            let room = pixels(shape_room(s));
            let (w, h) = (pixels(s.width) + room, if s.kind.is_line() { room } else { pixels(s.height) + room });
            ((w, h), shape_drawing(s, (w, h)))
        }
        _ => return None,
    };
    let mut target = tiny_skia::Pixmap::new(size.0.max(1), size.1.max(1))?;
    let document = Document::new(image::RgbaImage::new(1, 1));
    let scale = (size.0 as f32 / layout.0.max(1.0)).min(size.1 as f32 / layout.1.max(1.0));
    renderer.draw(&mut target, &document, &annotations, View::new(scale, 0.0, 0.0), &|_| 0.0);
    image::RgbaImage::from_raw(target.width(), target.height(), sharex_render::effects::rgba_from_pixmap(&target))
}

/// How far the pointer's tip is from the corner of its picture, as a part of the picture.
pub(crate) const POINTER_TIP: f64 = 0.06;

/// A mouse pointer `size` pixels large: a white arrow with a dark edge and a soft shadow, its tip near the upper left.
pub(crate) fn pointer(size: u32) -> Option<image::RgbaImage> {
    use tiny_skia::{Color as Ink, FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
    let mut target = Pixmap::new(size, size)?;
    let mut path = PathBuilder::new();
    // Parts of the picture's side.
    let tip = POINTER_TIP as f32;
    let points = [(tip, tip), (tip, 0.80), (0.235, 0.645), (0.345, 0.905), (0.475, 0.85), (0.365, 0.595), (0.60, 0.575)];
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
    }
    path.close();
    let path = path.finish()?;
    let scale = Transform::from_scale(size as f32, size as f32);
    let ink = |c: Ink| {
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        paint.set_color(c);
        paint
    };
    let edge = |width| Stroke { width, line_join: LineJoin::Round, ..Default::default() };
    // The shadow: the same arrow a little lower, wider and fainter each time.
    for i in 1..=5 {
        target.stroke_path(&path, &ink(Ink::from_rgba(0.0, 0.0, 0.0, 0.07)?), &edge(0.02 * i as f32 + 0.03), scale.pre_translate(0.012, 0.022), None);
    }
    target.stroke_path(&path, &ink(Ink::from_rgba8(20, 20, 20, 255)), &edge(0.06), scale, None);
    target.fill_path(&path, &ink(Ink::WHITE), FillRule::Winding, scale, None);
    image::RgbaImage::from_raw(size, size, sharex_render::effects::rgba_from_pixmap(&target))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Text {
        Text { text: t.into(), shadow: false, ..Default::default() }
    }

    #[test]
    fn text_grows_with_what_it_says() {
        let (w, h) = text_size(&text("One"));
        let (w2, h2) = text_size(&text("One and two"));
        assert!(w2 > w * 1.5 && h2 == h);
        assert!(text_size(&text("One\nTwo")).1 > h * 1.4);
        assert!(text_size(&text("")).0 >= 16.0);
        let boxed = Text { background: Some(Color::BLACK), ..text("One") };
        assert!(text_size(&boxed).0 > w);
        // Measured before, also among more than are kept.
        let many: Vec<_> = (0..80).map(|n| text(&"x".repeat(n))).collect();
        for t in many.iter().chain(&many) {
            assert_eq!(text_size(t), measure(t));
        }
    }

    #[test]
    fn a_drawing_has_the_size_and_colours_asked_for() {
        let mut r = Renderer::new();
        let shape = Shape { kind: ShapeKind::Rectangle, width: 0.4, height: 0.2, stroke: 0.02, fill: Color([0, 0, 255, 255]), shadow: false, ..Default::default() };
        for scale in [1, 2] {
            let image = draw(&Content::Shape(shape), &mut r, (432 * scale, 216 * scale)).unwrap();
            assert_eq!(image.dimensions(), (432 * scale, 216 * scale));
            assert_eq!(image.get_pixel(216 * scale, 108 * scale).0, [0, 0, 255, 255]);
            assert_eq!(image.get_pixel(216 * scale, 10 * scale).0, [239, 68, 68, 255], "the line");
        }
        let (w, h) = text_size(&text("I"));
        let image = draw(&Content::Text(text("I")), &mut r, (w as u32, h as u32)).unwrap();
        assert!(image.pixels().any(|p| p.0 == [255, 255, 255, 255]) && image.get_pixel(0, 0).0[3] == 0);
        assert_ne!(key(&Content::Text(text("a"))), key(&Content::Text(text("b"))));
    }
}
