//! The Cursor tool's system cursor types drawn in code, for platforms that give no system cursor images (anything
//! but Windows, #1517): a white shape with a black outline on a 32 px square, as the Windows cursors look.

use image::RgbaImage;
use sharex_annotate::CursorType;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

const SIZE: u32 = 32;
const MID: f32 = 16.5;

/// The drawn image of a system cursor type; `None` for the bundled ones (split, no-move and pan).
pub fn drawn_cursor(t: CursorType) -> Option<RgbaImage> {
    let mut pm = Pixmap::new(SIZE, SIZE)?;
    let id = Transform::identity();
    match t {
        CursorType::Arrow | CursorType::Default => shape(&mut pm, &arrow(), id),
        CursorType::AppStarting => {
            shape(&mut pm, &arrow(), id);
            shape(&mut pm, &ring(24.0, 24.0, 4.0), id);
        }
        CursorType::Help => {
            shape(&mut pm, &arrow(), id);
            line(&mut pm, &poly(&[(21.0, 18.0), (23.0, 16.0), (26.0, 16.0), (28.0, 18.0), (28.0, 20.0), (24.5, 23.0), (24.5, 25.0)], false), id);
            line(&mut pm, &poly(&[(24.5, 28.0), (24.5, 28.5)], false), id);
        }
        CursorType::Cross => {
            for p in [&[(MID, 3.0), (MID, 13.0)], &[(MID, 19.0), (MID, 29.0)], &[(3.0, MID), (13.0, MID)], &[(19.0, MID), (29.0, MID)]] {
                line(&mut pm, &poly(p, false), id);
            }
        }
        CursorType::IBeam => {
            for p in [&[(MID, 5.0), (MID, 27.0)][..], &[(12.5, 4.5), (20.5, 4.5)], &[(12.5, 28.5), (20.5, 28.5)]] {
                line(&mut pm, &poly(p, false), id);
            }
        }
        CursorType::Hand => shape(&mut pm, &hand(), id),
        CursorType::No => {
            shape(&mut pm, &ring(MID, MID, 11.0), id);
            line(&mut pm, &poly(&[(8.5, 8.5), (23.5, 23.5)], false), id);
        }
        CursorType::SizeAll => size_arrows(&mut pm, &[id, Transform::from_rotate_at(90.0, MID, MID)]),
        CursorType::SizeNS => size_arrows(&mut pm, &[id]),
        CursorType::SizeWE => size_arrows(&mut pm, &[Transform::from_rotate_at(90.0, MID, MID)]),
        CursorType::SizeNESW => size_arrows(&mut pm, &[Transform::from_rotate_at(45.0, MID, MID)]),
        CursorType::SizeNWSE => size_arrows(&mut pm, &[Transform::from_rotate_at(-45.0, MID, MID)]),
        CursorType::UpArrow => {
            line(&mut pm, &poly(&[(MID, 9.0), (MID, 29.0)], false), id);
            shape(&mut pm, &poly(&[(MID, 2.0), (22.0, 10.0), (10.0, 10.0)], true), id);
        }
        CursorType::WaitCursor => {
            shape(&mut pm, &poly(&[(9.0, 3.0), (23.0, 3.0), (23.0, 8.0), (16.0, 16.0), (23.0, 24.0), (23.0, 29.0), (9.0, 29.0), (9.0, 24.0), (16.0, 16.0), (9.0, 8.0)], true), id);
        }
        _ => return None,
    }
    Some(sharex_imaging::effects::skia::from_pixmap(&pm))
}

/// A polyline or polygon through `points`.
fn poly(points: &[(f32, f32)], close: bool) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(points[0].0, points[0].1);
    for p in &points[1..] {
        b.line_to(p.0, p.1);
    }
    if close {
        b.close();
    }
    // Fewer than two distinct points make no path; a tiny circle there still draws something.
    b.finish().unwrap_or_else(|| PathBuilder::from_circle(points[0].0, points[0].1, 0.5).expect("a circle"))
}

fn ring(x: f32, y: f32, radius: f32) -> Path {
    PathBuilder::from_circle(x, y, radius).expect("a circle")
}

/// The arrow pointer, its tip at (2, 2).
fn arrow() -> Path {
    poly(&[(2.5, 2.5), (2.5, 24.5), (8.0, 19.5), (12.0, 28.5), (16.0, 26.5), (12.0, 18.0), (19.5, 18.0)], true)
}

/// A hand with its index finger up.
fn hand() -> Path {
    poly(
        &[
            (11.0, 3.5), (12.5, 2.0), (14.5, 2.0), (16.0, 3.5), (16.0, 12.5), (18.0, 11.5), (20.0, 11.5), (21.5, 13.0), (23.5, 12.5), (25.5, 14.0),
            (26.0, 16.0), (27.5, 16.5), (28.0, 19.0), (27.0, 25.0), (24.0, 29.5), (13.5, 29.5), (10.5, 25.5), (5.5, 18.5), (6.5, 16.5), (9.0, 17.5),
            (11.0, 20.0),
        ],
        true,
    )
}

/// The up and down arrows of the size cursors, one pair under each transform: all the lines first, then the heads.
fn size_arrows(pm: &mut Pixmap, transforms: &[Transform]) {
    for t in transforms {
        line(pm, &poly(&[(MID, 5.5), (MID, 27.5)], false), *t);
    }
    for t in transforms {
        shape(pm, &poly(&[(MID, 2.0), (22.5, 10.0), (10.5, 10.0)], true), *t);
        shape(pm, &poly(&[(MID, 31.0), (22.5, 23.0), (10.5, 23.0)], true), *t);
    }
}

fn paint(r: u8, g: u8, b: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, 255);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

/// A white shape with a black outline.
fn shape(pm: &mut Pixmap, path: &Path, t: Transform) {
    pm.fill_path(path, &paint(255, 255, 255), FillRule::Winding, t, None);
    pm.stroke_path(path, &paint(0, 0, 0), &stroke(1.5), t, None);
}

/// A white line with a black outline.
fn line(pm: &mut Pixmap, path: &Path, t: Transform) {
    pm.stroke_path(path, &paint(0, 0, 0), &stroke(3.0), t, None);
    pm.stroke_path(path, &paint(255, 255, 255), &stroke(1.0), t, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system_type_is_drawn_and_the_bundled_ones_are_not() {
        for t in CursorType::ALL {
            let bundled = matches!(
                t,
                CursorType::HSplit | CursorType::VSplit | CursorType::NoMove2D | CursorType::NoMoveHoriz | CursorType::NoMoveVert
                    | CursorType::PanEast | CursorType::PanNE | CursorType::PanNorth | CursorType::PanNW | CursorType::PanSE
                    | CursorType::PanSouth | CursorType::PanSW | CursorType::PanWest
            );
            let image = drawn_cursor(t);
            assert_eq!(image.is_none(), bundled, "{t:?}");
            if let Some(image) = image {
                assert_eq!(image.dimensions(), (SIZE, SIZE), "{t:?}");
                let (white, black) = image.pixels().fold((0, 0), |(w, b), p| match p.0 {
                    [255, 255, 255, 255] => (w + 1, b),
                    [0, 0, 0, 255] => (w, b + 1),
                    _ => (w, b),
                });
                assert!(white > 5 && black > 5, "{t:?} is not a white shape with an outline: {white} white, {black} black");
            }
        }
    }

    #[test]
    fn the_default_type_is_the_arrow_and_the_types_differ() {
        assert_eq!(drawn_cursor(CursorType::Default), drawn_cursor(CursorType::Arrow));
        let types = [CursorType::Arrow, CursorType::Hand, CursorType::IBeam, CursorType::Cross, CursorType::No, CursorType::SizeNS, CursorType::SizeWE, CursorType::SizeNESW, CursorType::SizeNWSE, CursorType::SizeAll, CursorType::UpArrow, CursorType::WaitCursor, CursorType::Help, CursorType::AppStarting];
        for (i, a) in types.iter().enumerate() {
            for b in &types[i + 1..] {
                assert_ne!(drawn_cursor(*a), drawn_cursor(*b), "{a:?} and {b:?} look alike");
            }
        }
        // The arrow's tip is at the top left and nothing is drawn at its far corner.
        let arrow = drawn_cursor(CursorType::Arrow).unwrap();
        assert!(arrow.get_pixel(3, 3).0[3] > 0 && arrow.get_pixel(30, 30).0[3] == 0);
    }
}
