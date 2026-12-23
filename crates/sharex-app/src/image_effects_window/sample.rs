//! The preview image when the window has none (`ImageEffectsViewModel.CreateSampleImage`): a 720 x 480 diagonal
//! gradient of the theme's backgrounds with an accent-coloured cube in the middle.

use image::RgbaImage;
use sharex_theme::{Palette, Rgba8};
use tiny_skia::{Color, FillRule, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform};

const WIDTH: u32 = 720;
const HEIGHT: u32 = 480;
const SHAPE: f32 = 200.0;

fn color(c: Rgba8) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, c.a)
}

/// `BlendColors`: each channel `first * (1 - amount) + second * amount`, truncated.
fn blend(first: Rgba8, second: Rgba8, amount: f32) -> Rgba8 {
    let amount = amount.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 * (1.0 - amount) + b as f32 * amount) as u8;
    Rgba8 { r: mix(first.r, second.r), g: mix(first.g, second.g), b: mix(first.b, second.b), a: mix(first.a, second.a) }
}

fn paint(c: Rgba8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    paint
}

fn polygon(points: &[(f32, f32)]) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(points[0].0, points[0].1);
    for p in &points[1..] {
        pb.line_to(p.0, p.1);
    }
    pb.close();
    pb.finish()
}

/// The sample image in the theme's colours (`ShareX.Color.Background.Main`, `.Panel`, `Accent.Start`, `.End`,
/// `.Foreground`).
pub fn sample_image(p: &Palette) -> RgbaImage {
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT).expect("a fixed, non-empty size");
    let (w, h) = (WIDTH as f32, HEIGHT as f32);
    // `SkiaDrawing.Gradient(..., ForwardDiagonal)`: top left to bottom right.
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(w, h),
        vec![tiny_skia::GradientStop::new(0.0, color(p.background_main)), tiny_skia::GradientStop::new(1.0, color(p.background_panel))],
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        let mut background = Paint::default();
        background.shader = shader;
        pixmap.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).expect("non-empty"), &background, Transform::identity(), None);
    } else {
        pixmap.fill(color(p.background_main));
    }

    // `CreateHexagon(shapeBounds, 0)`.
    let (left, top) = ((w - SHAPE) / 2.0, (h - SHAPE) / 2.0);
    let (right, bottom) = (left + SHAPE, top + SHAPE);
    let quarter = SHAPE / 4.0;
    let cx = left + SHAPE / 2.0;
    let center = (cx, top + SHAPE / 2.0);
    let hex = [(cx, top), (right, top + quarter), (right, bottom - quarter), (cx, bottom), (left, bottom - quarter), (left, top + quarter)];
    let faces = [
        ([hex[0], hex[1], center, hex[5]], blend(p.accent_start, p.accent_foreground, 0.16)),
        ([hex[5], center, hex[3], hex[4]], p.accent_start),
        ([hex[1], hex[2], hex[3], center], p.accent_end),
    ];
    for (points, fill) in faces {
        if let Some(path) = polygon(&points) {
            pixmap.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
        }
    }
    let outline = paint(Rgba8 { a: 100, ..p.accent_foreground });
    let stroke = Stroke { width: 2.0, ..Stroke::default() };
    if let Some(path) = polygon(&hex) {
        pixmap.stroke_path(&path, &outline, &stroke, Transform::identity(), None);
    }
    for corner in [hex[3], hex[1], hex[5]] {
        let mut pb = PathBuilder::new();
        pb.move_to(corner.0, corner.1);
        pb.line_to(center.0, center.1);
        if let Some(path) = pb.finish() {
            pixmap.stroke_path(&path, &outline, &stroke, Transform::identity(), None);
        }
    }

    sharex_imaging::effects::skia::from_pixmap(&pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_has_the_gradient_and_the_cube() {
        let p = Palette::dark();
        let image = sample_image(&p);
        assert_eq!(image.dimensions(), (720, 480));
        // The cube's left face is the accent start colour.
        let left_face = image.get_pixel(300, 260);
        assert_eq!([left_face[0], left_face[1], left_face[2]], [p.accent_start.r, p.accent_start.g, p.accent_start.b]);
        // The corner is the main background.
        let corner = image.get_pixel(0, 0);
        assert!(corner[0].abs_diff(p.background_main.r) <= 1);
    }
}
