//! A list item's background at rest, with the pointer over it and pressed, for the lists that take Fluent's item looks
//! ([`sharex_theme::ListItemBrushes`], #697).
//!
//! Avalonia's `:pointerover` follows the pointer whatever the keyboard does, and a left press on an item holds the
//! pointer until it is released: while it is held no other item shows the pointer over it, and a `TreeViewItem` dragged
//! off shows its rest look. GPUI's `hover()` drops after any key press until the pointer moves, `active()` stays on
//! wherever the pointer goes, and `hover()` follows the pointer during a press, so both are tracked here instead, by
//! each item's key (a filter can drop items or move them). The key must follow the item element's id: GPUI keeps an
//! element's hover state under its id, so a key that moves while the id stays would light the wrong item.

use gpui::{
    canvas, App, Context, DispatchPhase, Entity, HitboxBehavior, HoverListenerMode, IntoElement, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::{ListItemBrushes, ListItemState, Rgba8};

/// Where the context menu of a list opens from the keyboard: at the lower left corner of `row`, one of `rows` of the same
/// height, as far as it is in view, or in the list's corner without one.
pub fn menu_place(scroll: &gpui::UniformListScrollHandle, row: Option<usize>, rows: usize) -> gpui::Point<gpui::Pixels> {
    let state = scroll.0.borrow();
    let list = state.base_handle.bounds();
    let height = state.last_item_size.map_or(gpui::px(0.0), |size| size.contents.height) / rows.max(1) as f32;
    let y = row.map_or(gpui::px(0.0), |row| state.base_handle.offset().y + height * (row + 1) as f32);
    gpui::point(list.left(), list.top() + y.max(gpui::px(0.0)).min(list.size.height))
}

/// Which item of a list the pointer is over, and which one a left press is held on, by key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListPointer {
    pub over: Option<SharedString>,
    pub held: Option<SharedString>,
    /// The pointer left the window and hasn't moved in it since. GPUI keeps hit-testing the last position it saw, so
    /// the item there would show the pointer over it again at the next frame ([`exit_tracker`]).
    pub exited: bool,
}

impl ListPointer {
    /// Forgets items that are no longer `listed`: one dropped from the list while the pointer was over it never hears
    /// the pointer leave. Returns whether anything changed.
    pub fn retain(&mut self, listed: impl Fn(&str) -> bool) -> bool {
        let mut changed = false;
        for key in [&mut self.over, &mut self.held] {
            if key.as_ref().is_some_and(|k| !listed(k.as_ref())) {
                *key = None;
                changed = true;
            }
        }
        changed
    }
}

/// The pointer state of the list `list`, kept across frames; `listed` says whether a key is in the list this frame (all
/// of it, not only the rows drawn). A press ends when the window is deactivated, as the press's pointer capture does
/// in Avalonia.
pub fn pointer(list: &str, listed: impl Fn(&str) -> bool, window: &mut Window, cx: &mut App) -> Entity<ListPointer> {
    let state = window.use_keyed_state(SharedString::from(format!("{list}-pointer")), cx, |_, _| ListPointer::default());
    let inactive = !window.is_window_active();
    state.update(cx, |s, _| {
        s.retain(listed);
        if inactive {
            s.held = None;
        }
    });
    state
}

/// Whether the pointer is over the item `key` (`:pointerover`) and whether a left press on it is held (`:pressed`). A
/// held press keeps the pointer: no other item is under it until the press ends.
pub fn pointer_state(key: &str, p: &ListPointer) -> (bool, bool) {
    let is = |k: &Option<SharedString>| k.as_ref().is_some_and(|k| k.as_ref() == key);
    (is(&p.over) && (p.held.is_none() || is(&p.held)), is(&p.held))
}

/// The background of the item `key`.
pub fn background(brushes: &ListItemBrushes, selected: bool, key: &str, p: &ListPointer) -> Rgba8 {
    let (pointer_over, pressed) = pointer_state(key, p);
    brushes.background(ListItemState { selected, pointer_over, pressed })
}

/// `p` as drawn: no item is under a pointer that has left the window (`left_window`, or a `MouseExitEvent` since the
/// last move in it).
fn in_window(p: &ListPointer, left_window: bool) -> ListPointer {
    let mut p = p.clone();
    if p.exited || left_window {
        p.over = None;
    }
    p
}

/// `state` as drawn this frame: a pointer that has left the window is over no row (see [`exit_tracker`]).
fn drawn(state: &Entity<ListPointer>, window: &Window, cx: &App) -> ListPointer {
    in_window(state.read(cx), crate::sys::pointer_left_window(window))
}

/// Gives `element`, the item `key` of the list whose pointer is tracked in `state`, its background, and tracks the
/// pointer over it and a left press on it.
pub fn item<E: StatefulInteractiveElement + Styled>(
    element: E,
    brushes: &ListItemBrushes,
    selected: bool,
    key: SharedString,
    state: &Entity<ListPointer>,
    window: &Window,
    cx: &App,
) -> E {
    let bg = background(brushes, selected, &key, &drawn(state, window, cx));
    track(element.bg(crate::hsla(bg)), key, state)
}

/// Gives `element`, the item `key` of the list whose pointer is tracked in `state`, the background `fill` while the
/// pointer is over it, and tracks the pointer over it and a left press on it. For the lists whose ShareX style sets
/// the `:pointerover` background itself (`Control.Background.Hover`), which also wins over Fluent's `:pressed` one.
pub fn hover_fill<E: StatefulInteractiveElement + Styled>(
    element: E,
    key: SharedString,
    fill: Option<Rgba8>,
    state: &Entity<ListPointer>,
    window: &Window,
    cx: &App,
) -> E {
    let element = filled(element, &key, fill, state, window, cx);
    track(element, key, state)
}

/// `element` with the background `fill` while the pointer is over the item `key`.
fn filled<E: Styled>(element: E, key: &str, fill: Option<Rgba8>, state: &Entity<ListPointer>, window: &Window, cx: &App) -> E {
    match fill {
        Some(fill) if is_pointer_over(key, state, window, cx) => element.bg(crate::hsla(fill)),
        _ => element,
    }
}

/// Whether the pointer is over the item `key` this frame, for a list that draws the look on a part of the item.
pub fn is_pointer_over(key: &str, state: &Entity<ListPointer>, window: &Window, cx: &App) -> bool {
    pointer_at(key, state, window, cx).0
}

/// Whether the pointer is over the item `key` this frame and whether a left press on it is held ([`pointer_state`]),
/// for a list that draws its own looks from both.
pub fn pointer_at(key: &str, state: &Entity<ListPointer>, window: &Window, cx: &App) -> (bool, bool) {
    pointer_state(key, &drawn(state, window, cx))
}

/// Tracks the pointer over `element`, the item `key`, and a left press on it, in `state`.
pub fn track<E: StatefulInteractiveElement>(element: E, key: SharedString, state: &Entity<ListPointer>) -> E {
    let (hover, down, up, out) = (state.clone(), state.clone(), state.clone(), state.clone());
    let (k_hover, k_down) = (key.clone(), key);
    element
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover(move |&over, _, cx| set_over(&hover, &k_hover, over, cx))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| down.update(cx, |s, cx| set_held(s, Some(k_down.clone()), cx)))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| up.update(cx, |s, cx| set_held(s, None, cx)))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| out.update(cx, |s, cx| set_held(s, None, cx)))
}

/// Gives `element`, the item `key` of the list whose pointer is tracked in `state`, the background `fill` while the
/// pointer is over it, as [`hover_fill`] does, for an item that also takes clicks (`on_click`). GPUI reports an element
/// with `on_click` as not hovered for the whole time a press on it is pending, so [`track`] would drop the look while
/// the item is pressed; this tracks the pointer with [`pointer_area`] instead. `element` must be positioned
/// (`relative`).
pub fn hover_fill_clickable<E: ParentElement + Styled>(
    element: E,
    key: SharedString,
    fill: Option<Rgba8>,
    state: &Entity<ListPointer>,
    window: &Window,
    cx: &App,
) -> E {
    let element = filled(element, &key, fill, state, window, cx);
    element.child(pointer_area(key, state))
}

/// Notes in `state` whether the pointer is over the item `key`.
fn set_over(state: &Entity<ListPointer>, key: &SharedString, over: bool, cx: &mut App) {
    state.update(cx, |s, cx| {
        if over {
            if s.over.as_ref() == Some(key) {
                return;
            }
            s.over = Some(key.clone());
        } else if s.over.as_ref() == Some(key) {
            s.over = None;
        } else {
            return;
        }
        if !s.exited {
            cx.notify();
        }
    })
}

/// An empty element over the item `key` that tracks the pointer over it and a left press on it in `state`, through a
/// hitbox of its own (it takes no input itself), so it works whatever the item's own listeners do. A press anywhere
/// in the item counts, on a button in it too: the press holds the pointer, and no other item shows it over it until
/// the release, which the list's [`exit_tracker`] notes (an item scrolled out of view while held has no listeners left).
/// Put it in the item, once; the item must be positioned (`relative`), and the list needs its [`exit_tracker`].
pub fn pointer_area(key: SharedString, state: &Entity<ListPointer>) -> impl IntoElement {
    let state = state.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            // A layout change under a resting pointer (a scroll, a filter) moves it onto another item, whatever the last
            // input was. Checked once this frame is the rendered one: before then the hit test is the last frame's, whose
            // hitbox ids don't match this frame's. It keeps whatever blocks the pointer (a scroll bar over the list).
            // Only the item whose visible part has the pointer and the one marked under it can change, so only they
            // hit-test (a list that draws every row would otherwise test every row each frame).
            let pointer = window.mouse_position();
            let inside = hitbox.bounds.intersect(&hitbox.content_mask.bounds).contains(&pointer);
            if inside || state.read(cx).over.as_ref() == Some(&key) {
                let (state, key, hitbox) = (state.clone(), key.clone(), hitbox.clone());
                window.defer(cx, move |window, cx| {
                    let now = !cx.has_active_drag() && hitbox.is_hovered_at(window.mouse_position(), window);
                    set_over(&state, &key, now, cx);
                });
            }
            let (moved, down) = ((state.clone(), key.clone(), hitbox.clone()), (state, key, hitbox));
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let (state, key, hitbox) = &moved;
                    set_over(state, key, !cx.has_active_drag() && hitbox.is_hovered(window), cx);
                }
            });
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                let (state, key, hitbox) = &down;
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                    state.update(cx, |s, cx| set_held(s, Some(key.clone()), cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// An empty element that notes in `state` when the pointer leaves the window, until it moves or presses in it again, and
/// ends a held press when the left button comes up anywhere or the pointer moves without it. Put it in the list, once.
pub fn exit_tracker(state: &Entity<ListPointer>) -> impl IntoElement {
    let state = state.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let mark = |exited: bool, state: &Entity<ListPointer>, cx: &mut App| {
                state.update(cx, |s, cx| {
                    if s.exited != exited {
                        s.exited = exited;
                        cx.notify();
                    }
                })
            };
            let (exit, moved, down, up) = (state.clone(), state.clone(), state.clone(), state);
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    mark(true, &exit, cx);
                }
            });
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    mark(false, &moved, cx);
                    // A press whose release GPUI never got (a file dragged out of the window ends in the system's drag
                    // loop) is over once the pointer moves without the button.
                    if e.pressed_button != Some(MouseButton::Left) {
                        moved.update(cx, |s, cx| set_held(s, None, cx));
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    mark(false, &down, cx);
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    up.update(cx, |s, cx| set_held(s, None, cx));
                }
            });
        },
    )
    .absolute()
    .size_0()
}

fn set_held(s: &mut ListPointer, held: Option<SharedString>, cx: &mut Context<ListPointer>) {
    if s.held != held {
        s.held = held;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(over: Option<&'static str>, held: Option<&'static str>) -> ListPointer {
        ListPointer { over: over.map(SharedString::from), held: held.map(SharedString::from), exited: false }
    }

    #[test]
    fn a_held_press_shows_on_its_item_only_while_the_pointer_is_over_it_and_stops_the_others_hovering() {
        let b = sharex_theme::Palette::dark().tree_view_item();
        // Nothing held: the item under the pointer shows its pointer-over look, the others their rest look.
        assert_eq!(background(&b, false, "b", &at(Some("b"), None)), b.pointer_over);
        assert_eq!(background(&b, true, "a", &at(Some("a"), None)), b.selected_pointer_over);
        assert_eq!(background(&b, true, "a", &at(Some("b"), None)), b.selected);
        // Held on "a" (a left press selects it at once): pressed while the pointer is over it, at rest off it.
        assert_eq!(background(&b, true, "a", &at(Some("a"), Some("a"))), b.selected_pressed);
        assert_eq!(background(&b, true, "a", &at(Some("c"), Some("a"))), b.selected);
        // The item the held press was dragged onto shows nothing under the pointer.
        assert_eq!(background(&b, false, "c", &at(Some("c"), Some("a"))), b.rest);
    }

    #[test]
    fn no_item_is_under_a_pointer_that_left_the_window() {
        let held = at(Some("a"), Some("a"));
        assert_eq!(in_window(&held, false), held);
        assert_eq!(in_window(&held, true), at(None, Some("a")));
        // GPUI saw the pointer over "a" last; the exit event came after it.
        let exited = ListPointer { exited: true, ..at(Some("a"), None) };
        assert_eq!(in_window(&exited, false).over, None);
    }

    #[test]
    fn an_item_dropped_from_the_list_is_forgotten() {
        // The pointer was over "c" when a search hid it; it comes back with the pointer elsewhere.
        let mut p = at(Some("c"), None);
        assert!(!p.retain(|k| ["a", "b", "c"].contains(&k)));
        assert!(p.retain(|k| k == "a"));
        assert_eq!(p, at(None, None));
        let mut p = at(Some("a"), Some("b"));
        assert!(p.retain(|k| k == "a"));
        assert_eq!(p, at(Some("a"), None));
    }
}
