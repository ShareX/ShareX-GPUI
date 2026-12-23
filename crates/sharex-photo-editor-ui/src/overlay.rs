//! Painting the tools' overlay (`OverlayContext`): each item the core's [`OverlayItem`] describes, in screen units
//! from the canvas's top left. Strokes get a halo that contrasts with them (`GetHaloPen`): black at 200 for light
//! pens, white at 200 for dark ones.

use gpui::{point, px, size, App, Bounds, Corners, Pixels, Point, SharedString, TextRun, Window};
use sharex_photo_editor::tools::view::ScreenPoint;
use sharex_photo_editor::tools::{OverlayFill, OverlayItem, OverlayPen, ScreenFigure, ScreenSegment};
use sharex_theme::accent::{contrast_ratio, halo_color};
use sharex_theme::Rgba8;
use sharex_ui::hsla;

use crate::controls::color8;

/// A pen as painted: its colour, width and dash phase (4 on, 4 off) if dashed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pen {
    color: Rgba8,
    width: f32,
    dash: Option<f32>,
}

const WHITE: Rgba8 = Rgba8::rgb(0xFFFFFF);
const BLACK: Rgba8 = Rgba8::rgb(0x000000);
/// `DarkPen`: black at 200 alpha, and the halo under light strokes.
const DARK: Rgba8 = Rgba8 { r: 0, g: 0, b: 0, a: 200 };
/// `LightHaloPen`: white at 200 alpha, under dark strokes.
const LIGHT_HALO: Rgba8 = Rgba8 { r: 255, g: 255, b: 255, a: 200 };
/// A label's default box: #1E1E1E at 200.
const LABEL: Rgba8 = Rgba8 { r: 30, g: 30, b: 30, a: 200 };
/// `LightText`, `DarkText`.
const LIGHT_TEXT: Rgba8 = Rgba8::rgb(0xFFFFFF);
const DARK_TEXT: Rgba8 = Rgba8::rgb(0x111111);

fn pen(p: &OverlayPen, accent: Rgba8) -> Pen {
    match *p {
        OverlayPen::Light => Pen { color: WHITE, width: 1.0, dash: Some(0.0) },
        OverlayPen::Dark => Pen { color: DARK, width: 1.0, dash: None },
        OverlayPen::Accent => Pen { color: accent, width: 1.0, dash: None },
        OverlayPen::White => Pen { color: WHITE, width: 1.0, dash: None },
        OverlayPen::Ants(phase) => Pen { color: WHITE, width: 1.0, dash: Some(phase as f32) },
        OverlayPen::Solid { color, width } => Pen { color: color8(color), width: width as f32, dash: None },
    }
}

/// `AccentPalette.GetHaloColor`: black or white, whichever contrasts more with the colour.
pub fn halo_is_black(c: Rgba8) -> bool {
    halo_color(c) == BLACK
}

/// `GetHaloPen`: the dark pen under light strokes, the light one under dark strokes.
fn halo(c: Rgba8) -> Rgba8 {
    if halo_is_black(c) { DARK } else { LIGHT_HALO }
}

/// `GetTextColorOn`: light or dark text, whichever reads better on the background.
pub fn text_on(background: Rgba8) -> Rgba8 {
    let b = Rgba8 { a: 255, ..background };
    if contrast_ratio(LIGHT_TEXT, b) >= contrast_ratio(DARK_TEXT, b) { LIGHT_TEXT } else { DARK_TEXT }
}

fn fill_color(f: &OverlayFill, accent: Rgba8) -> Rgba8 {
    match f {
        OverlayFill::Accent => accent,
        OverlayFill::Color(c) => color8(*c),
    }
}

/// The pieces of a polyline a 4-on 4-off dash starting at `phase` draws (the whole line when not dashed).
pub fn dashes(points: &[(f32, f32)], dash: Option<f32>) -> Vec<Vec<(f32, f32)>> {
    let Some(phase) = dash else { return vec![points.to_vec()] };
    let mut out = Vec::new();
    // Where in the 8-unit pattern the line starts.
    let mut t = phase.rem_euclid(8.0);
    let mut current: Vec<(f32, f32)> = Vec::new();
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let mut s = 0.0;
        while s < len {
            let on = t < 4.0;
            let step = (if on { 4.0 - t } else { 8.0 - t }).min(len - s);
            let at = |d: f32| (a.0 + (b.0 - a.0) * d / len.max(1e-6), a.1 + (b.1 - a.1) * d / len.max(1e-6));
            if on {
                if current.is_empty() {
                    current.push(at(s));
                }
                current.push(at(s + step));
            } else if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            s += step;
            t = (t + step) % 8.0;
        }
    }
    if current.len() > 1 {
        out.push(current);
    }
    out
}

fn stroke(points: &[(f32, f32)], origin: Point<Pixels>, width: f32, color: Rgba8, window: &mut Window) {
    if points.len() < 2 {
        return;
    }
    let mut path = gpui::PathBuilder::stroke(px(width));
    for (n, (x, y)) in points.iter().enumerate() {
        let p = point(origin.x + px(*x), origin.y + px(*y));
        if n == 0 { path.move_to(p) } else { path.line_to(p) }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, hsla(color));
    }
}

fn stroke_pen(points: &[(f32, f32)], origin: Point<Pixels>, pen: Pen, window: &mut Window) {
    for piece in dashes(points, pen.dash) {
        stroke(&piece, origin, pen.width, pen.color, window);
    }
}

fn circle_points(c: ScreenPoint, r: f64) -> Vec<(f32, f32)> {
    (0..=48).map(|i| {
        let a = i as f64 / 48.0 * std::f64::consts::TAU;
        ((c.x + r * a.cos()) as f32, (c.y + r * a.sin()) as f32)
    })
    .collect()
}

fn fill_polygons(figures: &[Vec<(f32, f32)>], origin: Point<Pixels>, color: Rgba8, window: &mut Window) {
    let mut path = gpui::PathBuilder::fill();
    for f in figures.iter().filter(|f| f.len() >= 3) {
        let pts: Vec<Point<Pixels>> = f.iter().map(|(x, y)| point(origin.x + px(*x), origin.y + px(*y))).collect();
        path.add_polygon(&pts, true);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, hsla(color));
    }
}

/// A figure flattened into points (curves in 16 steps).
fn flatten(f: &ScreenFigure) -> Vec<(f32, f32)> {
    let mut out = vec![(f.start.x as f32, f.start.y as f32)];
    let mut last = f.start;
    for s in &f.segments {
        match *s {
            ScreenSegment::Line(p) => {
                out.push((p.x as f32, p.y as f32));
                last = p;
            }
            ScreenSegment::Quad(c, p) => {
                for i in 1..=16 {
                    let t = i as f64 / 16.0;
                    let u = 1.0 - t;
                    out.push(((u * u * last.x + 2.0 * u * t * c.x + t * t * p.x) as f32, (u * u * last.y + 2.0 * u * t * c.y + t * t * p.y) as f32));
                }
                last = p;
            }
            ScreenSegment::Cubic(c1, c2, p) => {
                for i in 1..=16 {
                    let t = i as f64 / 16.0;
                    let u = 1.0 - t;
                    let x = u * u * u * last.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * p.x;
                    let y = u * u * u * last.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * p.y;
                    out.push((x as f32, y as f32));
                }
                last = p;
            }
        }
    }
    if f.closed {
        out.push((f.start.x as f32, f.start.y as f32));
    }
    out
}

/// Paints the items in order, from the canvas's top left `origin`.
pub fn paint(items: &[OverlayItem], origin: Point<Pixels>, accent: Rgba8, window: &mut Window, cx: &mut App) {
    for item in items {
        match item {
            OverlayItem::Line { from, to, pen: p } => {
                let pen = pen(p, accent);
                let (a, b) = ((from.x as f32, from.y as f32), (to.x as f32, to.y as f32));
                stroke(&[(a.0 + 0.5, a.1 + 0.5), (b.0 + 0.5, b.1 + 0.5)], origin, 1.0, halo(pen.color), window);
                stroke_pen(&[a, b], origin, pen, window);
            }
            OverlayItem::Handle { center, filled, size: s } => {
                let fill = if *filled { accent } else { WHITE };
                // Avalonia's pen straddles the rectangle's edge; GPUI draws a border inside the bounds, so half a unit
                // larger each way.
                let (x, y, w) = ((center.x - s / 2.0 - 0.5) as f32, (center.y - s / 2.0 - 0.5) as f32, (*s + 1.0) as f32);
                let b = Bounds::new(point(origin.x + px(x), origin.y + px(y)), size(px(w), px(w)));
                window.paint_quad(gpui::quad(b, Corners::default(), hsla(fill), px(1.0), hsla(halo(fill)), gpui::BorderStyle::Solid));
            }
            OverlayItem::Circle { center, radius, pen: p, fill } => {
                let pen = pen(p, accent);
                let outer = circle_points(*center, radius + 1.0);
                if let Some(f) = fill {
                    fill_polygons(std::slice::from_ref(&outer), origin, fill_color(f, accent), window);
                }
                stroke(&outer, origin, 1.0, halo(pen.color), window);
                stroke_pen(&circle_points(*center, *radius), origin, pen, window);
            }
            OverlayItem::Ring { center, radius, color, width } => stroke(&circle_points(*center, *radius), origin, *width as f32, color8(*color), window),
            OverlayItem::Polyline { points, color, width } => {
                let pts: Vec<(f32, f32)> = points.iter().map(|p| (p.x as f32, p.y as f32)).collect();
                stroke(&pts, origin, *width as f32, color8(*color), window);
            }
            OverlayItem::Area { figures, color } => {
                let figs: Vec<Vec<(f32, f32)>> = figures.iter().map(|f| f.iter().map(|p| (p.x as f32, p.y as f32)).collect()).collect();
                fill_polygons(&figs, origin, color8(*color), window);
            }
            OverlayItem::Path { figures, pen: p, fill } => {
                let pen = pen(p, accent);
                let flat: Vec<Vec<(f32, f32)>> = figures.iter().map(flatten).collect();
                if let Some(f) = fill {
                    fill_polygons(&flat, origin, fill_color(f, accent), window);
                }
                let h = halo(pen.color);
                for f in &flat {
                    stroke(f, origin, 2.0, Rgba8 { a: 160, ..h }, window);
                }
                for f in &flat {
                    stroke_pen(f, origin, pen, window);
                }
            }
            OverlayItem::Text { at, text, offset, background } => {
                let bg = background.as_ref().map_or(LABEL, |b| fill_color(b, accent));
                let fg = if background.is_some() { text_on(bg) } else { LIGHT_TEXT };
                let font_size = px(11.0);
                let run = TextRun { len: text.len(), font: sharex_ui::fonts::font("Segoe UI"), color: hsla(fg), background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(SharedString::from(text.clone()), font_size, &[run], None);
                let (x, y) = ((at.x + offset.x) as f32, (at.y + offset.y) as f32);
                let line_height = px(15.0);
                let box_bounds = Bounds::new(point(origin.x + px(x - 3.0), origin.y + px(y - 2.0)), size(line.width + px(6.0), line_height + px(4.0)));
                window.paint_quad(gpui::quad(box_bounds, Corners::all(px(2.0)), hsla(bg), px(0.0), gpui::transparent_black(), gpui::BorderStyle::Solid));
                let _ = line.paint(point(origin.x + px(x), origin.y + px(y)), line_height, gpui::TextAlign::Left, None, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halos_contrast_with_the_stroke() {
        assert!(halo_is_black(WHITE));
        assert!(!halo_is_black(BLACK));
        assert_eq!(halo(WHITE), DARK);
        assert_eq!(halo(DARK), LIGHT_HALO);
        assert_eq!(text_on(Rgba8::rgb(0x09AAFF)), DARK_TEXT);
        assert_eq!(text_on(Rgba8::rgb(0x202020)), LIGHT_TEXT);
    }

    #[test]
    fn a_dashed_line_is_4_on_4_off_from_its_phase() {
        let d = dashes(&[(0.0, 0.0), (20.0, 0.0)], Some(0.0));
        assert_eq!(d, vec![vec![(0.0, 0.0), (4.0, 0.0)], vec![(8.0, 0.0), (12.0, 0.0)], vec![(16.0, 0.0), (20.0, 0.0)]]);
        let d = dashes(&[(0.0, 0.0), (10.0, 0.0)], Some(2.0));
        assert_eq!(d[0], vec![(0.0, 0.0), (2.0, 0.0)]);
        assert_eq!(dashes(&[(0.0, 0.0), (3.0, 0.0)], None), vec![vec![(0.0, 0.0), (3.0, 0.0)]]);
    }
}
