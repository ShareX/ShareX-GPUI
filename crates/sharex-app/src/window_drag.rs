//! `BeginMoveDrag` on X11, where ShareX moves a window with the pointer itself: the pinned image, and the actions
//! toolbar, a popup the window manager doesn't move at all. Handing the move to the window manager
//! (`_NET_WM_MOVERESIZE`) raced the release: one that reached ShareX first left openbox moving the window with the
//! pointer and taking its keys until the next click (#1166), and not every window manager takes such a move back.
//!
//! A press starts a [`Drag`]; each move of the pointer while the left button is held steps it ([`Drag::step`]), and the
//! release anywhere in the window ends it ([`Drag::end`]). [`listener`] hears both anywhere in the window, not only over
//! the element that was pressed.

use gpui::{canvas, App, DispatchPhase, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, Styled, Window};

/// How many of the places a drag asked for it keeps ([`Drag::asked`]).
const PLACES_KEPT: usize = 16;

/// How long the end of a drag waits for the server's copy of the release, which it sends as the release happens.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// A drag of a window that ShareX moves itself.
pub struct Drag {
    /// Where the window was pressed, in window pixels.
    grip: (i32, i32),
    /// The window's top left last asked for, in desktop pixels.
    origin: (i32, i32),
    /// Whether a step moved the window.
    moved: bool,
    /// The last places asked for, the press's first, oldest first ([`ended_origin`]).
    asked: Vec<(i32, i32)>,
    /// Where the button goes up on the screen, as the X server saw it; `None` without RECORD.
    release: Option<sharex_ui::native::LeftRelease>,
}

impl Drag {
    /// A drag for a left press at `position` on the window, where ShareX moves the window itself (X11). `None` where the
    /// system moves it (`crate::platform::begin_move_drag`, or the window's drag area on Windows) or its place can't be
    /// read. The grip is where the event says, not where the pointer is by the time ShareX handles it.
    pub fn start(position: Point<Pixels>, window: &Window) -> Option<Self> {
        if !sharex_ui::native::wm_places_windows(window) {
            return None;
        }
        let grip = window_pixels(position, window.scale_factor());
        crate::platform::placed_window_rect(window).map(|(x, y, _, _)| Drag { grip, origin: (x, y), moved: false, asked: vec![(x, y)], release: sharex_ui::native::watch_left_release() })
    }

    /// One step: the window follows the pointer as the X server has it now, while it still has the button down. An event
    /// can be handled after the window moved, so its own position, relative to the window, would be off by that move.
    /// The steps are bare moves, not waited for. Returns false once the left button is no longer held (the drag is over).
    pub fn step(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut App) -> bool {
        if e.pressed_button != Some(MouseButton::Left) {
            return false;
        }
        let Some((pointer, held)) = sharex_ui::native::pointer_and_left_button() else { return true };
        let origin = dragged_origin(pointer, self.grip);
        if !held || origin == self.origin {
            return true;
        }
        self.origin = origin;
        self.moved = true;
        if self.asked.len() == PLACES_KEPT {
            self.asked.remove(0);
        }
        self.asked.push(origin);
        sharex_ui::native::move_placed_window(window, origin, cx);
        true
    }

    /// The left button went up at `released` (on the window), which ends the drag. Where the X server says where on the
    /// screen it went up ([`sharex_ui::native::watch_left_release`]), the window ends with the grip under that point,
    /// however late the release is handled. Without that, one that moved ends with the grip under
    /// the pointer where the release was ([`ended_origin`]: the release's position on the window is measured against a
    /// place the window manager may not have caught up with), asked for and waited for, so what reads the window's place
    /// next (arrow keys, scaling, keeping it on the screen) reads where it is. One that didn't move (a quick drag whose
    /// only move came after the release) ends by what is left between the grip and the release on the window, which
    /// hasn't moved; a click leaves it where it is. `size` is the window's size in desktop pixels. Returns where the
    /// window went, `None` when it stays.
    pub fn end(self, released: Point<Pixels>, size: (i32, i32), window: &mut Window, cx: &mut App) -> Option<(i32, i32)> {
        let released = window_pixels(released, window.scale_factor());
        // A window that hasn't moved is where the release was measured from, so only one that moved asks (a click
        // waits for nothing).
        let at = self.release.as_ref().filter(|_| self.moved).and_then(|r| r.at(RELEASE_WAIT));
        let (x, y) = if let Some(at) = at {
            dragged_origin(at, self.grip)
        } else if self.moved {
            ended_origin(&self.asked, self.grip, released, sharex_ui::native::pointer_and_left_button().map(|(at, _)| at)).unwrap_or(self.origin)
        } else {
            released_origin(self.origin, self.grip, released)
        };
        if !self.moved && (x, y) == self.origin {
            return None;
        }
        crate::platform::set_placed_window_rect(window, (x, y, size.0, size.1), cx);
        Some((x, y))
    }
}

/// Hears the pointer's moves and the left button's release anywhere in the window, not only over one element as
/// `on_mouse_move` and `on_mouse_up` hear them, for a [`Drag`]: `on_move` and `on_left_up`, in the bubble phase. Add it
/// as a child of the window's root.
pub fn listener(
    on_move: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    on_left_up: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_move = std::rc::Rc::new(on_move);
    let on_left_up = std::rc::Rc::new(on_left_up);
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let on_move = on_move.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    on_move(e, window, cx);
                }
            });
            let on_left_up = on_left_up;
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    on_left_up(e, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// A position on the window in window (device) pixels.
fn window_pixels(at: Point<Pixels>, scale: f32) -> (i32, i32) {
    ((f32::from(at.x) * scale).round() as i32, (f32::from(at.y) * scale).round() as i32)
}

/// Where a dragged window goes with the pointer at `pointer` (desktop pixels) so that the point `grip` of the window
/// (window pixels, where it was pressed) stays under it.
pub fn dragged_origin(pointer: (i32, i32), grip: (i32, i32)) -> (i32, i32) {
    (pointer.0 - grip.0, pointer.1 - grip.1)
}

/// Where a dragged window that has moved ends when the button goes up at `released` on the window (window pixels).
/// The release was measured against wherever the window was when it was made: one of the places the drag asked for
/// (`asked`, oldest first), as the window manager may not have caught up with the last. The one that puts the release
/// where the pointer is now (`pointer`, desktop pixels) is it, and the window ends with the grip under the pointer. If
/// none does (the pointer moved on since), it ends at the last place asked for.
pub fn ended_origin(asked: &[(i32, i32)], grip: (i32, i32), released: (i32, i32), pointer: Option<(i32, i32)>) -> Option<(i32, i32)> {
    let last = *asked.last()?;
    let Some(pointer) = pointer else { return Some(last) };
    let measured_from = asked.iter().rev().any(|a| (a.0 + released.0, a.1 + released.1) == pointer);
    Some(if measured_from { dragged_origin(pointer, grip) } else { last })
}

/// Where a dragged window that hasn't moved yet ends when the button goes up at `released` on the window (window
/// pixels) while it is at `origin`: moved by what is left between the grip and the release, so it ends held where it
/// was pressed.
pub fn released_origin(origin: (i32, i32), grip: (i32, i32), released: (i32, i32)) -> (i32, i32) {
    (origin.0 + released.0 - grip.0, origin.1 + released.1 - grip.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_window_keeps_the_pointer_where_it_was_pressed() {
        // Pressed 212, 162 into the window; the pointer is at 1598, 833.
        assert_eq!(dragged_origin((1598, 833), (212, 162)), (1386, 671));
        assert_eq!(dragged_origin((-20, 300), (5, 5)), (-25, 295));
        // Released 3 px right of the grip with the window not moved yet (a quick drag): 3 px right.
        assert_eq!(released_origin((1389, 681), (212, 162), (215, 162)), (1392, 681));
        // Released on the grip (a click): where it is.
        assert_eq!(released_origin((1389, 681), (212, 162), (212, 162)), (1389, 681));
    }

    #[test]
    fn a_moved_drag_ends_with_the_grip_under_the_released_pointer() {
        let grip = (20, 0);
        // A step asked for 140 while the window was still at 100 when the button went up at pointer 160: 140.
        assert_eq!(ended_origin(&[(100, 0), (140, 0)], grip, (60, 0), Some((160, 0))), Some((140, 0)));
        // The window got to 140, the pointer went 40 px further and the button went up there before the step for that
        // move was made: 180, not 140.
        assert_eq!(ended_origin(&[(100, 0), (140, 0)], grip, (60, 0), Some((200, 0))), Some((180, 0)));
        // The pointer moved on after the release (no place puts the release there): the last place asked for.
        assert_eq!(ended_origin(&[(100, 0), (140, 0)], grip, (60, 0), Some((400, 50))), Some((140, 0)));
        assert_eq!(ended_origin(&[(100, 0), (140, 0)], grip, (60, 0), None), Some((140, 0)));
        assert_eq!(ended_origin(&[], grip, (60, 0), None), None);
    }
}
