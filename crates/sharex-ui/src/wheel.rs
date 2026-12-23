//! Wheel steps as Avalonia counts them (`PointerWheelEventArgs.Delta`), for the canvases that zoom or pan by wheel
//! notches (the Photo editor).

/// GPUI's wheel delta as Avalonia's `Delta`, in notches, positive up and left (`WM_MOUSEWHEEL / 120` on y,
/// `-WM_MOUSEHWHEEL / 120` on x). GPUI multiplies a vertical step by the lines the system scrolls per notch and a
/// horizontal one by its characters, and moves a vertical step made with Shift onto x, which Avalonia doesn't. Pixel
/// steps (touchpads) count 120 pixels as one notch, the size Windows reports a notch in.
pub fn notches(delta: gpui::ScrollDelta, shift: bool) -> (f64, f64) {
    notches_with(delta, shift, crate::sys::wheel_amounts())
}

/// [`notches`] with the lines and characters GPUI scrolls per notch given.
pub fn notches_with(delta: gpui::ScrollDelta, shift: bool, amounts: (f32, f32)) -> (f64, f64) {
    let (lines, chars) = (amounts.0.max(f32::MIN_POSITIVE), amounts.1.max(f32::MIN_POSITIVE));
    match delta {
        gpui::ScrollDelta::Lines(p) => {
            if shift && p.y == 0.0 {
                // A Shift step GPUI put on x, scaled by the characters per notch. GPUI reports a horizontal wheel with
                // Shift held the same way, so that one moves onto y too, where Avalonia keeps it on x.
                (0.0, (p.x / chars) as f64)
            } else {
                ((p.x / chars) as f64, (p.y / lines) as f64)
            }
        }
        gpui::ScrollDelta::Pages(p) => {
            if shift && p.y == 0.0 {
                (0.0, p.x as f64)
            } else {
                (p.x as f64, p.y as f64)
            }
        }
        gpui::ScrollDelta::Pixels(p) => {
            let (x, y) = (f32::from(p.x) as f64 / 120.0, f32::from(p.y) as f64 / 120.0);
            if shift { (0.0, x + y) } else { (x, y) }
        }
    }
}

/// How far `delta` goes up (positive) or down, in whatever it is counted in: for a wheel that only does one step up or
/// down, however fast it is turned.
pub fn vertical(delta: gpui::ScrollDelta) -> f32 {
    match delta {
        gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
        gpui::ScrollDelta::Lines(p) | gpui::ScrollDelta::Pages(p) => p.y,
    }
}

/// The zoom after a trackpad pinch step of `delta` (GPUI's `PinchEvent::delta`, macOS's magnification: 0.1 is 10%
/// more) from `zoom` (#1522). The editors clamp it to their own range.
pub fn pinch_zoom(zoom: f64, delta: f32) -> f64 {
    zoom * (1.0 + f64::from(delta)).max(0.01)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, ScrollDelta};

    /// A pinch zooms by its magnification (#1522), and never to zero or below.
    #[test]
    fn a_pinch_zooms_by_its_magnification() {
        assert!((pinch_zoom(2.0, 0.1) - 2.2).abs() < 1e-6);
        assert!((pinch_zoom(2.0, -0.5) - 1.0).abs() < 1e-6);
        assert!(pinch_zoom(1.0, -2.0) > 0.0);
    }

    #[test]
    fn line_steps_are_notches_as_avalonia_counts_them() {
        assert_eq!(notches_with(ScrollDelta::Lines(point(0.0, 3.0)), false, (3.0, 3.0)), (0.0, 1.0));
        // Two notches in one message, and half a notch from a fine wheel, keep their size.
        assert_eq!(notches_with(ScrollDelta::Lines(point(0.0, -6.0)), false, (3.0, 3.0)), (0.0, -2.0));
        assert_eq!(notches_with(ScrollDelta::Lines(point(0.0, 1.5)), false, (3.0, 3.0)), (0.0, 0.5));
        // GPUI puts a Shift step on x, scaled by the characters per notch.
        assert_eq!(notches_with(ScrollDelta::Lines(point(-4.0, 0.0)), true, (3.0, 4.0)), (0.0, -1.0));
        // A horizontal wheel stays on x.
        assert_eq!(notches_with(ScrollDelta::Lines(point(4.0, 0.0)), false, (3.0, 4.0)), (1.0, 0.0));
        assert_eq!(notches_with(ScrollDelta::Pixels(point(px(0.0), px(60.0))), false, (3.0, 3.0)), (0.0, 0.5));
    }
}
