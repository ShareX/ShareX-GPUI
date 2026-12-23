//! `OptionsBuilder.TipPreview`: a small picture of a brush tip, soft or hard round, square or sampled, for the brush
//! picker's button and its presets.

use sharex_photo_editor::resources::{BrushPreset, BrushTipShape};
use tiny_skia::{Color, FillRule, GradientStop, Paint, PathBuilder, Pixmap, Point, RadialGradient, Rect, SpreadMode, Transform};

/// The tip's light grey (`#E6E6E6`) and a sampled tip's flat fill (`#C8C8C8`).
const TIP: (u8, u8, u8) = (0xE6, 0xE6, 0xE6);
const SAMPLED: (u8, u8, u8) = (0xC8, 0xC8, 0xC8);

/// The tip's drawn width in a `size` box: `size * (0.45 + min(preset size, 100) / 180)`, between 6 and `size`.
pub(crate) fn tip_diameter(preset: &BrushPreset, size: f32) -> f32 {
    // `Math.Clamp(v, 6, size)`; a box under 6 gets the box.
    (size * (0.45 + preset.size.min(100.0) / 180.0)).max(6.0).min(size)
}

/// The tip in a `size` square at `scale` device pixels per unit: a box `d` wide and `d * roundness` (at least 0.2) high
/// (each rounded up),
/// centred and turned by `-angle` degrees. Round and sampled tips have the corner radius `d / 2` (clamped by Skia to
/// half the height, so a flattened tip is a pill), a square one 1. A round or square tip is a radial gradient over the
/// box, `#E6E6E6` to `hardness * 0.95` and transparent at the edge; a sampled one is flat `#C8C8C8`.
pub(crate) fn render(preset: &BrushPreset, size: f32, scale: f32) -> Option<Pixmap> {
    // Worked in device pixels, where layout rounds: the `Border`'s `Width` and `Height` up, its place in the box with
    // halves to even.
    let side = (size * scale).round().max(1.0);
    let mut pixmap = Pixmap::new(side as u32, side as u32)?;
    let raw = tip_diameter(preset, size) * scale;
    let (d, h) = (raw.ceil(), (raw * preset.roundness.clamp(0.2, 1.0)).ceil());
    // `Math.Round`: halves go to the even neighbour.
    let (x, y) = (((side - d) / 2.0).round_ties_even(), ((side - h) / 2.0).round_ties_even());
    // `CornerRadius(diameter / 2)` from the unrounded diameter (1 for a square tip).
    let radius = if preset.shape == BrushTipShape::Square { scale } else { raw / 2.0 };
    // Skia scales both radii by the same factor until they fit the box.
    let r = radius * (d / (2.0 * radius)).min(h / (2.0 * radius)).min(1.0);
    let path = rounded_rect(x, y, d, h, r)?;
    let paint = if preset.shape == BrushTipShape::Sampled {
        let mut paint = Paint::default();
        paint.set_color_rgba8(SAMPLED.0, SAMPLED.1, SAMPLED.2, 255);
        paint.anti_alias = true;
        paint
    } else {
        let hardness = preset.hardness.clamp(0.0, 1.0);
        let opaque = Color::from_rgba8(TIP.0, TIP.1, TIP.2, 255);
        let clear = Color::from_rgba8(TIP.0, TIP.1, TIP.2, 0);
        let stops = vec![GradientStop::new(0.0, opaque), GradientStop::new(hardness * 0.95, opaque), GradientStop::new(1.0, clear)];
        // A unit circle at the origin stretched over the box (`RadiusX` and `RadiusY` 50% of it).
        let to_box = Transform::from_row(d / 2.0, 0.0, 0.0, h / 2.0, x + d / 2.0, y + h / 2.0);
        let shader = RadialGradient::new(Point::from_xy(0.0, 0.0), 0.0, Point::from_xy(0.0, 0.0), 1.0, stops, SpreadMode::Pad, to_box)?;
        Paint { shader, anti_alias: true, ..Paint::default() }
    };
    // `RotateTransform` about the tip's own centre (`RenderTransformOrigin` 50%).
    let turn = Transform::from_rotate_at(-preset.angle, x + d / 2.0, y + h / 2.0);
    pixmap.fill_path(&path, &paint, FillRule::Winding, turn, None);
    Some(pixmap)
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    // Quarter circles as cubics (the usual 0.5523 handle).
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(size: f32, hardness: f32, roundness: f32, shape: BrushTipShape) -> BrushPreset {
        BrushPreset { size, hardness, roundness, shape, ..BrushPreset::default() }
    }

    #[test]
    fn the_tip_grows_with_the_brush_up_to_the_box() {
        assert_eq!(tip_diameter(&preset(1.0, 1.0, 1.0, BrushTipShape::Round), 18.0), 18.0 * (0.45 + 1.0 / 180.0));
        assert_eq!(tip_diameter(&preset(100.0, 1.0, 1.0, BrushTipShape::Round), 18.0), 18.0);
        assert_eq!(tip_diameter(&preset(500.0, 1.0, 1.0, BrushTipShape::Round), 30.0), 30.0);
        // Never under 6.
        assert_eq!(tip_diameter(&preset(1.0, 1.0, 1.0, BrushTipShape::Round), 10.0), 6.0);
    }

    #[test]
    fn the_box_rounds_in_device_pixels() {
        // 18 * 0.6167 = 11.1 units, 16.65 device pixels at 150%: 17 wide, as Avalonia lays it out (not 12 * 1.5).
        let p = render(&preset(30.0, 1.0, 1.0, BrushTipShape::Round), 18.0, 1.5).unwrap();
        assert_eq!(p.width(), 27);
        let row: Vec<u8> = (0..27).map(|x| p.pixel(x, 13).unwrap().alpha()).collect();
        let lit = row.iter().filter(|a| **a > 0).count();
        assert!((16..=17).contains(&lit), "{lit} lit");
        // A box under 6 gets the box, not a panic.
        assert_eq!(tip_diameter(&preset(30.0, 1.0, 1.0, BrushTipShape::Round), 4.0), 4.0);
    }

    #[test]
    fn a_hard_tip_is_solid_in_the_middle_and_clear_outside() {
        let p = render(&preset(100.0, 1.0, 1.0, BrushTipShape::Round), 18.0, 1.0).unwrap();
        let at = |x: u32, y: u32| p.pixel(x, y).unwrap().demultiply();
        assert_eq!((at(9, 9).red(), at(9, 9).alpha()), (0xE6, 255));
        assert_eq!(at(0, 0).alpha(), 0);
        // A soft tip fades before its edge.
        let soft = render(&preset(100.0, 0.0, 1.0, BrushTipShape::Round), 18.0, 1.0).unwrap();
        assert!(soft.pixel(9, 2).unwrap().alpha() < 100);
    }

    #[test]
    fn a_flat_tip_is_a_pill_and_a_sampled_tip_is_flat_grey() {
        let p = render(&preset(100.0, 1.0, 0.2, BrushTipShape::Sampled), 18.0, 1.0).unwrap();
        let mid = p.pixel(9, 9).unwrap().demultiply();
        assert_eq!((mid.red(), mid.alpha()), (0xC8, 255));
        // 18 * 0.2 = 3.6 high: nothing two rows above the middle line.
        assert_eq!(p.pixel(9, 6).unwrap().alpha(), 0);
    }
}
