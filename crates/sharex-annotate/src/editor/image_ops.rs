//! Image operations that change the image's size or orientation and move the annotations with it
//! (`EditorCore.ApplyImageOperation` with `transformAnnotations`): rotate, flip, resize image, resize canvas,
//! auto crop, and image effects (which leave the annotations where they are).

use super::{supports_rotation, Changes, Editor};
use crate::geometry::Point;
use crate::model::*;
use image::RgbaImage;
use std::sync::Arc;

/// How the annotations follow the image in an image operation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ImageTransform {
    /// Annotations stay where they are (`ApplyImageEffect`).
    None,
    /// Moved by an offset: resize canvas, auto crop (`TranslateAnnotations`).
    Translate { dx: f32, dy: f32 },
    /// Scaled with the image (`ScaleAnnotations`): points, stroke width by the smaller factor, text by the height.
    Scale { sx: f32, sy: f32 },
    /// Turned clockwise by `angle` degrees about `from`, the old image center, which lands on `to`, the new one.
    Turn { angle: f32, from: Point, to: Point },
    /// Mirrored inside a `width` x `height` image.
    Flip { horizontal: bool, vertical: bool, width: f32, height: f32 },
}

impl ImageTransform {
    /// The rotation of an image of `w` x `h` by `angle` degrees into one of `new_w` x `new_h` (centered on it).
    pub fn turn(angle: f32, (w, h): (u32, u32), (new_w, new_h): (u32, u32)) -> Self {
        Self::Turn { angle, from: Point::new(w as f32 / 2.0, h as f32 / 2.0), to: Point::new(new_w as f32 / 2.0, new_h as f32 / 2.0) }
    }

    fn map(&self, p: Point) -> Point {
        match *self {
            Self::None => p,
            Self::Translate { dx, dy } => Point::new(p.x + dx, p.y + dy),
            Self::Scale { sx, sy } => Point::new(p.x * sx, p.y * sy),
            Self::Turn { angle, from, to } => {
                let (sin, cos) = angle.to_radians().sin_cos();
                let (dx, dy) = (p.x - from.x, p.y - from.y);
                Point::new(to.x + dx * cos - dy * sin, to.y + dx * sin + dy * cos)
            }
            Self::Flip { horizontal, vertical, width, height } => {
                Point::new(if horizontal { width - p.x } else { p.x }, if vertical { height - p.y } else { p.y })
            }
        }
    }

    /// Moves `a` with the image. Lines, arrows and freehand paths move every point. Boxes keep their size and
    /// move their center, and those that can be rotated turn with the image (a flip mirrors their angle), so a
    /// rectangle drawn around something still frames it. (`EditorCore` maps the box corners and adds the angle
    /// on top, which turns a 90-degree rotated rectangle back the other way; that is not copied.)
    pub fn apply(&self, a: &mut Annotation) {
        match *self {
            Self::None => {}
            Self::Translate { .. } => a.transform_points(|p| self.map(p)),
            Self::Scale { sx, sy } => {
                a.transform_points(|p| self.map(p));
                a.stroke_width *= sx.min(sy);
                if let Kind::Text { style, .. } = &mut a.kind {
                    style.font_size *= sy;
                }
            }
            Self::Turn { .. } | Self::Flip { .. } if matches!(a.kind, Kind::Line { .. } | Kind::Arrow { .. } | Kind::Freehand { .. }) => {
                a.transform_points(|p| self.map(p));
            }
            Self::Turn { angle, .. } => {
                // A balloon's tail is in the body's unrotated frame, so it only moves with the body: the body's new
                // angle turns it.
                if let Kind::SpeechBalloon { .. } = a.kind {
                    let c = a.rect().center();
                    let moved = self.map(c);
                    a.translate(moved.x - c.x, moved.y - c.y);
                } else {
                    self.move_box(a);
                }
                if supports_rotation(a) {
                    a.rotation = normalize_angle(a.rotation + angle);
                }
            }
            Self::Flip { horizontal, vertical, .. } => {
                self.move_box(a);
                // The eraser's stretched edge follows the pixels it matches.
                match &mut a.kind {
                    Kind::SmartEraser { fill: EraserFill::StretchVertically(columns) } if horizontal => columns.reverse(),
                    Kind::SmartEraser { fill: EraserFill::StretchHorizontally(rows) } if vertical => rows.reverse(),
                    _ => {}
                }
                if supports_rotation(a) && horizontal != vertical {
                    a.rotation = normalize_angle(-a.rotation);
                }
            }
        }
    }

    /// Moves a box annotation's center through the map, keeping its size; tails go through the map.
    fn move_box(&self, a: &mut Annotation) {
        let c = a.rect().center();
        let moved = self.map(c);
        let (dx, dy) = (moved.x - c.x, moved.y - c.y);
        a.start = Point::new(a.start.x + dx, a.start.y + dy);
        a.end = Point::new(a.end.x + dx, a.end.y + dy);
        a.transform_extra_points(|p| self.map(p));
    }
}

/// An angle in degrees in (-180, 180], as the rotate handle leaves it.
fn normalize_angle(angle: f32) -> f32 {
    let a = angle.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
}

impl Editor {
    /// Replaces the image with `image` and moves the annotations by `transform`, as one undo step
    /// (`ApplyImageOperation`). An empty image changes nothing.
    pub fn apply_image_operation(&mut self, image: RgbaImage, transform: ImageTransform) -> Changes {
        if image.width() == 0 || image.height() == 0 {
            return Changes::NONE;
        }
        let before = self.snapshot();
        self.document.image = Arc::new(image);
        for a in &mut self.document.annotations {
            transform.apply(a);
        }
        self.pending_crop = None;
        self.push_undo(before);
        Changes::ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::EditorOptions;
    use crate::geometry::Rect;

    fn editor_with(a: Annotation, w: u32, h: u32) -> Editor {
        let mut e = Editor::new(RgbaImage::new(w, h), EditorOptions::default());
        e.document.annotations.push(a);
        e
    }

    fn rect_annotation(r: Rect) -> Annotation {
        let mut a = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: 0.0, border_style: Default::default() }, r.top_left());
        a.end = r.bottom_right();
        a
    }

    fn approx(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn a_quarter_turn_moves_points_like_the_pixels() {
        // A quarter turn clockwise takes the pixel (x, y) of a W x H image to (H - 1 - y, x), and the point (x, y) to
        // (H - y, x).
        let t = ImageTransform::turn(90.0, (100, 50), (50, 100));
        assert!(approx(t.map(Point::new(0.0, 0.0)), Point::new(50.0, 0.0)));
        assert!(approx(t.map(Point::new(100.0, 50.0)), Point::new(0.0, 100.0)));
        let t = ImageTransform::turn(-90.0, (100, 50), (50, 100));
        assert!(approx(t.map(Point::new(0.0, 0.0)), Point::new(0.0, 100.0)));
    }

    #[test]
    fn a_rotated_image_turns_a_rectangle_with_it() {
        let mut e = editor_with(rect_annotation(Rect::new(10.0, 10.0, 50.0, 20.0)), 100, 50);
        let image = RgbaImage::new(50, 100);
        e.apply_image_operation(image, ImageTransform::turn(90.0, (100, 50), (50, 100)));
        let a = &e.document.annotations[0];
        assert_eq!(a.rotation, 90.0);
        assert_eq!((a.rect().width(), a.rect().height()), (40.0, 10.0), "the box keeps its size and turns");
        assert!(approx(a.rect().center(), Point::new(35.0, 30.0)));
        assert!(e.undo().any());
        assert_eq!(e.document.annotations[0].rotation, 0.0);
        assert_eq!(e.document.width(), 100);
    }

    #[test]
    fn a_flip_mirrors_the_edge_a_smart_eraser_stretches() {
        let (red, blue) = (sharex_theme::Rgba8::rgb(0xFF0000), sharex_theme::Rgba8::rgb(0x0000FF));
        let columns = |colors: [_; 2]| Kind::SmartEraser { fill: EraserFill::StretchVertically(colors.to_vec()) };
        let mut a = Annotation::new(EditorTool::SmartEraser, columns([red, blue]), Point::new(10.0, 10.0));
        a.end = Point::new(12.0, 20.0);
        let flip = |horizontal| ImageTransform::Flip { horizontal, vertical: !horizontal, width: 100.0, height: 50.0 };
        flip(false).apply(&mut a);
        assert_eq!(a.kind, columns([red, blue]), "the columns stay in place");
        flip(true).apply(&mut a);
        assert_eq!(a.kind, columns([blue, red]));
    }

    #[test]
    fn a_balloon_tail_keeps_pointing_at_the_same_pixel() {
        let style = EditorOptions::default().text_style_for(EditorTool::SpeechBalloon);
        let tip = Point::new(80.0, 45.0);
        let kind = Kind::SpeechBalloon { text: String::new(), style, corner_radius: 4.0, tail: Some(tip), tail_placed: true, tail_enabled: true };
        for (rotation, transform) in [
            (0.0, ImageTransform::turn(90.0, (100, 50), (50, 100))),
            (30.0, ImageTransform::turn(-90.0, (100, 50), (50, 100))),
            (30.0, ImageTransform::turn(180.0, (100, 50), (100, 50))),
            (0.0, ImageTransform::Flip { horizontal: true, vertical: false, width: 100.0, height: 50.0 }),
            (30.0, ImageTransform::Flip { horizontal: false, vertical: true, width: 100.0, height: 50.0 }),
        ] {
            let mut a = Annotation::new(EditorTool::SpeechBalloon, kind.clone(), Point::new(10.0, 10.0));
            a.end = Point::new(50.0, 30.0);
            a.rotation = rotation;
            let before = a.balloon_world_tail();
            transform.apply(&mut a);
            assert!(approx(a.balloon_world_tail(), transform.map(before)), "{transform:?} from {rotation}");
        }
    }

    #[test]
    fn a_rotated_image_moves_every_point_of_a_line() {
        let mut a = Annotation::new(EditorTool::Line, Kind::Line { border_style: Default::default(), curve: Default::default() }, Point::new(0.0, 0.0));
        a.end = Point::new(100.0, 0.0);
        let mut e = editor_with(a, 100, 50);
        e.apply_image_operation(RgbaImage::new(50, 100), ImageTransform::turn(90.0, (100, 50), (50, 100)));
        let a = &e.document.annotations[0];
        assert!(approx(a.start, Point::new(50.0, 0.0)) && approx(a.end, Point::new(50.0, 100.0)));
        assert_eq!(a.rotation, 0.0);
    }

    #[test]
    fn a_flip_mirrors_positions_and_angles() {
        let mut a = rect_annotation(Rect::new(10.0, 10.0, 30.0, 20.0));
        a.rotation = 30.0;
        let mut e = editor_with(a, 100, 50);
        e.apply_image_operation(RgbaImage::new(100, 50), ImageTransform::Flip { horizontal: true, vertical: false, width: 100.0, height: 50.0 });
        let a = &e.document.annotations[0];
        assert!(approx(a.rect().center(), Point::new(80.0, 15.0)));
        assert_eq!(a.rotation, -30.0);
    }

    #[test]
    fn resize_scales_points_strokes_and_text() {
        let style = EditorOptions::default().text_style_for(EditorTool::Text);
        let size = style.font_size;
        let mut a = Annotation::new(EditorTool::Text, Kind::Text { text: "a".into(), style }, Point::new(10.0, 10.0));
        a.end = Point::new(20.0, 20.0);
        let mut e = editor_with(a, 100, 100);
        e.apply_image_operation(RgbaImage::new(200, 50), ImageTransform::Scale { sx: 2.0, sy: 0.5 });
        let a = &e.document.annotations[0];
        assert_eq!((a.start, a.end), (Point::new(20.0, 5.0), Point::new(40.0, 10.0)));
        assert_eq!(a.stroke_width, 2.0);
        let Kind::Text { style, .. } = &a.kind else { unreachable!() };
        assert_eq!(style.font_size, size * 0.5);
    }

    #[test]
    fn an_empty_image_changes_nothing() {
        let mut e = editor_with(rect_annotation(Rect::new(0.0, 0.0, 5.0, 5.0)), 10, 10);
        assert!(!e.apply_image_operation(RgbaImage::new(0, 0), ImageTransform::None).any());
        assert!(!e.can_undo());
    }
}
