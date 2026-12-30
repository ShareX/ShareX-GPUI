//! Wheel steps as Avalonia counts them (`PointerWheelEventArgs.Delta`), for the canvases that zoom or pan by wheel
//! notches (the Photo editor), and whole steps for what changes one at a time ([`step`]).

use std::cell::Cell;
use std::time::{Duration, Instant};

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

/// The step this scroll event makes, for what changes one at a time (a number, an item, the scale of a pinned image): 1 up,
/// -1 down, 0 for none yet. A notch of a wheel is one step, however fast it is turned, as in C#. A touchpad and a
/// smooth wheel send many small movements, which each were a step there: they add up to a notch here. All scrolling is on
/// the UI thread and in one place at a time, so one count will do. Call it only for an event that is acted on.
pub fn step(delta: gpui::ScrollDelta, shift: bool) -> i32 {
    thread_local! {
        static STEPS: Cell<Steps> = const { Cell::new(Steps { pending: 0.0, last: None }) };
    }
    let mut steps = STEPS.get();
    let (_, up) = notches(delta, shift);
    // macOS counts a wheel's notch in lines, from a tenth of one when it is turned slowly.
    let whole = cfg!(target_os = "macos") && !matches!(delta, gpui::ScrollDelta::Pixels(_));
    let step = steps.add(up, whole, Instant::now());
    STEPS.set(steps);
    step
}

/// What was scrolled since the last whole step, in notches.
#[derive(Clone, Copy, Debug, Default)]
struct Steps {
    pending: f64,
    last: Option<Instant>,
}

impl Steps {
    /// A movement this much later than the last one is a new one.
    const PAUSE: Duration = Duration::from_millis(300);

    /// Adds a movement of `up` notches at `now`; a `whole` one is a step of its own.
    fn add(&mut self, up: f64, whole: bool, now: Instant) -> i32 {
        if up == 0.0 {
            return 0;
        }
        let paused = self.last.replace(now).is_none_or(|last| now.saturating_duration_since(last) > Self::PAUSE);
        if paused || self.pending * up < 0.0 {
            self.pending = 0.0;
        }
        // Three thirds of a notch are one, whatever they add up to.
        const NOTCH: f64 = 0.999;
        if whole || up.abs() >= NOTCH {
            self.pending = 0.0;
            return up.signum() as i32;
        }
        self.pending += up;
        if self.pending.abs() < NOTCH {
            return 0;
        }
        self.pending -= up.signum();
        up.signum() as i32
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
    fn a_notch_is_a_step_and_small_movements_add_up_to_one() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut steps = Steps::default();
        // A wheel: one step a notch, also for two notches in one event.
        assert_eq!([steps.add(1.0, false, at(0)), steps.add(-1.0, false, at(10)), steps.add(3.0, false, at(20))], [1, -1, 1]);
        // A swipe on a touchpad of two and a half notches in 25 events.
        let swipe: Vec<i32> = (0..25).map(|i| steps.add(-0.1, false, at(1000 + i * 10))).collect();
        assert_eq!(swipe.iter().sum::<i32>(), -2);
        assert_eq!(swipe.iter().filter(|s| **s != 0).count(), 2);
        // Turning around starts again, and so does a pause.
        assert_eq!([steps.add(0.6, false, at(1300)), steps.add(0.6, false, at(1310))], [0, 1]);
        assert_eq!([steps.add(0.6, false, at(3000)), steps.add(0.6, false, at(4000))], [0, 0]);
        // Three thirds, a movement of nothing, and a slowly turned wheel on a Mac.
        let third = f64::from(1.0f32 / 3.0);
        assert_eq!([0, 1, 2].map(|i| steps.add(third, false, at(6000 + i))), [0, 0, 1]);
        assert_eq!([steps.add(0.0, true, at(8000)), steps.add(0.1, true, at(8001))], [0, 1]);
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
