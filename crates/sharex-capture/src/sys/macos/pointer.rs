//! The pointer position on macOS: a null Quartz event's location (`CGEventCreate(NULL)`, `CGEventGetLocation`), which
//! is in global points with the origin at the top left of the main display, as `CGDisplayBounds` and xcap give the
//! monitors. Reading it needs no permission.

use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};

/// The pointer in desktop pixels: points times the largest monitor scale, as [`crate::monitors`] and the window list
/// report positions on macOS.
pub fn cursor_position() -> Option<(i32, i32)> {
    cursor_position_at(crate::max_monitor_scale())
}

/// [`cursor_position`] with the largest monitor scale already known.
pub(super) fn cursor_position_at(scale: f32) -> Option<(i32, i32)> {
    let event = CGEvent::new(None)?;
    let p = CGEvent::location(Some(&event));
    Some(to_desktop_pixels((p.x, p.y), scale))
}

/// The mouse buttons that are down: 1 the left, 2 the right, 4 the middle one.
pub fn pressed_buttons() -> u8 {
    let down = |button| u8::from(CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, button));
    down(CGMouseButton::Left) | down(CGMouseButton::Right) << 1 | down(CGMouseButton::Center) << 2
}

/// Global points to desktop pixels at `scale`; a point between pixels belongs to the pixel it falls in.
fn to_desktop_pixels(points: (f64, f64), scale: f32) -> (i32, i32) {
    let scale = f64::from(scale);
    ((points.0 * scale).floor() as i32, (points.1 * scale).floor() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_in_desktop_pixels_at_the_largest_scale() {
        assert_eq!(to_desktop_pixels((100.0, 50.0), 2.0), (200, 100));
        assert_eq!(to_desktop_pixels((100.75, 50.25), 2.0), (201, 100));
        // A monitor left of or above the main display has negative points.
        assert_eq!(to_desktop_pixels((-10.5, -0.25), 2.0), (-21, -1));
        assert_eq!(to_desktop_pixels((1919.9, 1079.0), 1.0), (1919, 1079));
    }

    /// The real pointer: some position, on any Mac (no permission needed).
    #[test]
    fn the_pointer_position_is_read() {
        assert!(cursor_position().is_some());
    }
}
