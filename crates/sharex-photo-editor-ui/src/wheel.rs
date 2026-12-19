//! `CanvasView.OnPointerWheelChanged` without a window: what a wheel step over the canvas does. The step in
//! notches comes from [`sharex_ui::wheel::notches`].

/// What a wheel step does to the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelAction {
    /// Zoom by this factor around the pointer.
    Zoom(f64),
    /// Pan by this many screen pixels.
    Pan(f64, f64),
}

/// One wheel step. `notches` is (x, y) in wheel notches, positive up and left as Avalonia's `Delta`. Ctrl or Alt zooms
/// by 1.2 per notch, Shift pans sideways, anything else pans 60px per notch.
pub fn wheel_action(notches: (f64, f64), control_or_alt: bool, shift: bool) -> WheelAction {
    let (dx, dy) = notches;
    if control_or_alt {
        WheelAction::Zoom(1.2f64.powf(dy))
    } else if shift {
        WheelAction::Pan(dy * 60.0, 0.0)
    } else {
        WheelAction::Pan(dx * 60.0, dy * 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_zoom_or_pan_as_csharp_does() {
        assert_eq!(wheel_action((0.0, 1.0), true, false), WheelAction::Zoom(1.2));
        match wheel_action((0.0, -2.0), true, true) {
            WheelAction::Zoom(f) => assert!((f - 1.0 / 1.44).abs() < 1e-12),
            other => panic!("{other:?}"),
        }
        assert_eq!(wheel_action((0.0, 1.0), false, true), WheelAction::Pan(60.0, 0.0));
        assert_eq!(wheel_action((0.5, -1.0), false, false), WheelAction::Pan(30.0, -60.0));
    }
}
