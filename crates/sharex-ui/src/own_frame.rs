//! The frame of a window that draws its own title bar (`ExtendClientAreaToDecorationsHint` with
//! `WindowDecorations="BorderOnly"` in C#: the main window and the Photo editor), on X11 and Wayland
//! (#1461, #1480).
//!
//! Avalonia 12.2 draws such a window's frame itself on X11 (`X11Window.NeedsDrawnDecorations`), and asks the window
//! manager for none (`_MOTIF_WM_HINTS` with no decorations), so the window has only its own title bar. Its Fluent
//! `WindowDrawnDecorations` put a ring around the client area, which the X window grows by (an 800 x 500 window is
//! 818 x 518, measured under openbox on 5 Dec 2026):
//! - an 8 px shadow (`DefaultShadowThickness`, the box shadow `0 2 10 2 #80000000`), transparent around it: black where
//!   no compositor blends it;
//! - a 1 px border (`DefaultFrameThickness`) in `SystemControlForegroundBaseMediumBrush`, white at 60% in the editors'
//!   dark theme;
//! - resize grips over the whole ring (`ResizeGripLayer`: frame plus shadow, 9 px), its corners square;
//! - none of it while the window is maximized or full screen (`ComputeDecorationParts`).
//!
//! ShareX draws the shadow and the grips but not the border (D247, #1683): a light square outline belongs to no Linux
//! desktop's windows, so the ring is the shadow alone, 8 px, and an 800 x 500 window is 816 x 516.
//!
//! GPUI draws no frame for client decorations, and on X11 falls back to the window manager's frame where no compositor
//! runs or the window manager doesn't read `_GTK_FRAME_EXTENTS` (openbox, i3): [`decorations`] asks GPUI for client
//! decorations, ShareX's X11 platform takes the window manager's frame away whatever GPUI chose (`sys::linux_platform`),
//! and [`frame`] draws the ring. The window's size takes the ring in ([`outer_size`], [`client_size`]), as Avalonia's
//! does, so the size these windows remember stays the client area's, as C# keeps it; the position stays the X window's.
//! The ring is part of the window for the compositor on Wayland too, as Avalonia's under XWayland.
//!
//! Avalonia moves the window from a press on its title bar (`WindowDecorationsElementRole.TitleBar`); [`drag_area`]
//! does the same once the pointer moves with the button down, and a double click maximizes or restores the window, as
//! Windows does with the C# editors (D157). Windows and macOS keep the system's frame: every function here leaves the window
//! as it is there.

use crate::sys;
use gpui::{
    AnyElement, BoxShadow, CursorStyle, Decorations, DispatchPhase, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, ResizeEdge, Size, Styled, Window, WindowBackgroundAppearance, WindowControlArea, WindowDecorations,
    WindowOptions, div, px,
};
use std::cell::Cell;

/// The shadow's width around the client area (`DefaultShadowThickness`).
pub const SHADOW: f32 = 8.0;
/// The ring around the client area, which the resize grips cover: the shadow alone, without Avalonia's 1 px border
/// (`DefaultFrameThickness`, D247).
pub const RING: f32 = SHADOW;

/// Whether windows with their own title bar draw their own frame on this system.
pub fn enabled() -> bool {
    sys::OWN_FRAME
}

/// The decorations to open a window with its own title bar with: client decorations where it draws its own frame,
/// GPUI's default elsewhere.
pub fn decorations() -> Option<WindowDecorations> {
    enabled().then_some(WindowDecorations::Client)
}

/// `options` for a window with its own title bar, given with the minimum size of its client area as C# gives it
/// (`MinWidth`, `MinHeight`): where the window draws its own frame, client decorations on a transparent window (the
/// ring's shadow is blended where a compositor runs), its minimum size grown by the ring on each side. Unchanged
/// elsewhere. The window's bounds are the caller's to grow ([`outer_size`]) before it places them, as the placement
/// notes in `window_place` go by the bounds the window opens with; its position stays (Avalonia keeps the X window's,
/// ring included, at `Position`).
pub fn apply(options: &mut WindowOptions) {
    if !enabled() {
        return;
    }
    options.window_decorations = decorations();
    options.window_background = WindowBackgroundAppearance::Transparent;
    options.window_min_size = options.window_min_size.map(outer_size);
}

/// The window's size for a client area of `client`: the ring added on each side where windows draw their own frame.
pub fn outer_size(client: Size<Pixels>) -> Size<Pixels> {
    grow(client, if enabled() { RING } else { 0.0 })
}

/// The client area's size in a window of `outer` that isn't maximized (the size a window remembers): the ring taken
/// off each side where windows draw their own frame.
pub fn client_size(outer: Size<Pixels>) -> Size<Pixels> {
    grow(outer, if enabled() { -RING } else { 0.0 })
}

fn grow(size: Size<Pixels>, by: f32) -> Size<Pixels> {
    gpui::size((size.width + px(2.0 * by)).max(px(0.0)), (size.height + px(2.0 * by)).max(px(0.0)))
}

/// Whether the window draws its frame now: where windows draw their own, on X11 (the window manager's frame is taken
/// away there whatever GPUI chose) or with client decorations (Wayland), while it isn't maximized, full screen or tiled
/// against an edge of the screen.
fn drawn(window: &Window) -> bool {
    if !enabled() || window.is_maximized() || window.is_fullscreen() {
        return false;
    }
    match window.window_decorations() {
        Decorations::Client { tiling } => !tiling.is_tiled(),
        Decorations::Server => is_x11(window),
    }
}

fn is_x11(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    matches!(HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()), Some(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)))
}

/// The ring's width around the client area now: [`RING`] while the frame is drawn, 0 otherwise.
pub fn ring(window: &Window) -> f32 {
    if drawn(window) { RING } else { 0.0 }
}

/// The client area's size now: the window's, less the ring while it is drawn.
pub fn content_size(window: &Window) -> Size<Pixels> {
    grow(window.viewport_size(), -ring(window))
}

/// `WindowDrawnDecorationsWindowBorderBoxShadow`: `0 2 10 2 #80000000`, blurred as Avalonia does
/// ([`crate::shadow`]): it fades over the 8 px as Avalonia's does (measured under openbox with picom, 5 Dec 2026), not
/// past them.
fn shadow(scale: f32) -> BoxShadow {
    crate::shadow::from_avalonia(scale, 0.0, 2.0, 10.0, 2.0, sharex_theme::Rgba8::argb(0x80000000))
}

/// The resize grips of a window `width` by `height` with a ring `ring` wide, as `ResizeGripLayer.ArrangeOverride`
/// places them: each edge between the corners, each corner `ring` square. Rectangles are (x, y, width, height).
pub fn grips(width: f32, height: f32, ring: f32) -> [(ResizeEdge, (f32, f32, f32, f32)); 8] {
    let (inner_w, inner_h) = ((width - 2.0 * ring).max(0.0), (height - 2.0 * ring).max(0.0));
    [
        (ResizeEdge::Top, (ring, 0.0, inner_w, ring)),
        (ResizeEdge::Bottom, (ring, height - ring, inner_w, ring)),
        (ResizeEdge::Left, (0.0, ring, ring, inner_h)),
        (ResizeEdge::Right, (width - ring, ring, ring, inner_h)),
        (ResizeEdge::TopLeft, (0.0, 0.0, ring, ring)),
        (ResizeEdge::TopRight, (width - ring, 0.0, ring, ring)),
        (ResizeEdge::BottomLeft, (0.0, height - ring, ring, ring)),
        (ResizeEdge::BottomRight, (width - ring, height - ring, ring, ring)),
    ]
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The window's content in its frame: the ring around it while the frame is drawn ([`ring`]), with the shadow and,
/// while `resizable` (not while a dialog the window owns blocks it, as Avalonia takes no input in a disabled window,
/// its frame's included), the resize grips. Where windows draw their own frame it also hears the pointer anywhere in
/// the window for the moves and resizes [`drag_area`] and the grips start. Elsewhere the content as it is. No element
/// that keeps state is added, so the content keeps its own as the frame comes and goes.
pub fn frame(window: &Window, resizable: bool, content: impl IntoElement) -> AnyElement {
    if !enabled() {
        return content.into_any_element();
    }
    let ring = ring(window);
    let outer = div().size_full().relative();
    if ring == 0.0 {
        return outer.child(content).child(gesture_listener()).into_any_element();
    }
    let viewport = window.viewport_size();
    let grips = grips(f32::from(viewport.width), f32::from(viewport.height), ring).into_iter().filter(|_| resizable).map(|(edge, (x, y, w, h))| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .cursor(cursor(edge))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                GESTURE.with(|g| g.set(Gesture::Pressed(Op::Resize(edge))));
            })
    });
    outer
        .p(px(SHADOW))
        // The content is cut at the client area, as Avalonia's is: what reaches past its edge (a scroll bar laid out
        // under the bottom) would otherwise show in the ring, which is part of the window. Deferred pop-ups aren't cut.
        .child(div().size_full().shadow(vec![shadow(window.scale_factor())]).child(div().size_full().overflow_hidden().child(content)))
        .children(grips)
        .child(gesture_listener())
        .into_any_element()
}

/// What a press on the frame or a title bar asks the window manager for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Move,
    Resize(ResizeEdge),
}

/// Where a press on the frame or a title bar is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    Idle,
    /// The left button went down, and the pointer hasn't moved yet.
    Pressed(Op),
    /// The pointer moved with the button down, and the window manager was asked to move or resize the window.
    Started,
}

thread_local! {
    /// The press on a frame or title bar in progress (one pointer, so one at a time).
    static GESTURE: Cell<Gesture> = const { Cell::new(Gesture::Idle) };
}

/// The step of a gesture for the pointer moving with the left button down or not: the request to make, and the next
/// state. The window manager is asked only once the pointer moves with the button down, not on the press: a click
/// (one quick enough that the release came before the window manager took the pointer) left openbox moving the window
/// until the next click (#1166).
fn on_move(gesture: Gesture, left_down: bool) -> (Option<Op>, Gesture) {
    match gesture {
        Gesture::Pressed(op) if left_down => (Some(op), Gesture::Started),
        Gesture::Pressed(_) => (None, Gesture::Idle),
        // The window manager kept the release of a move it ran: the next move without the button ends the gesture, so
        // a later click elsewhere sends no cancel.
        Gesture::Started if !left_down => (None, Gesture::Idle),
        other => (None, other),
    }
}

/// The step of a gesture for the left button's release reaching the window: whether a request made must be cancelled
/// (the window manager didn't take the pointer before the release, which then came here), and the next state.
fn on_release(gesture: Gesture) -> (bool, Gesture) {
    (gesture == Gesture::Started, Gesture::Idle)
}

/// Hears the pointer's moves and the left button's release anywhere in the window, before any element does (the
/// capture phase), for the gesture a press on the frame or a title bar started.
fn gesture_listener() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|e: &MouseMoveEvent, phase, window, _| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let (op, next) = on_move(GESTURE.with(|g| g.get()), e.pressed_button == Some(MouseButton::Left));
                GESTURE.with(|g| g.set(next));
                match op {
                    Some(Op::Move) => window.start_window_move(),
                    Some(Op::Resize(edge)) => window.start_window_resize(edge),
                    None => {}
                }
            });
            window.on_mouse_event(|e: &MouseUpEvent, phase, window, _| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                let (cancel, next) = on_release(GESTURE.with(|g| g.get()));
                GESTURE.with(|g| g.set(next));
                if cancel {
                    sys::cancel_window_move(window);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// A title bar's area that moves the window (`WindowDecorationsElementRole.TitleBar`): on Windows the system moves it
/// (`WindowControlArea::Drag`). Where the window draws its own frame the window manager moves it once the pointer moves
/// with the left button down ([`frame`] hears that), and a double click maximizes or restores it, as Windows does
/// (Avalonia on X11 asks the window manager to move the window on the press, so a double click there does nothing).
pub fn drag_area<E: InteractiveElement + IntoElement>(element: E) -> E {
    title_area(element, true)
}

/// [`drag_area`] of a window that keeps its size: a double click doesn't maximize it.
pub fn move_area<E: InteractiveElement + IntoElement>(element: E) -> E {
    title_area(element, false)
}

fn title_area<E: InteractiveElement + IntoElement>(element: E, zooms: bool) -> E {
    let element = element.window_control_area(WindowControlArea::Drag);
    if !enabled() {
        return element;
    }
    element
        .on_mouse_down(MouseButton::Left, move |e, window, _| {
            let (zoom, next) = on_title_bar_press(e.click_count);
            GESTURE.with(|g| g.set(next));
            if zoom && zooms {
                window.zoom_window();
            }
        })
}

/// A left press on a title bar, the `click_count`th in a row: whether it maximizes or restores the window (a double
/// click), and the gesture it starts (a move, once the pointer moves, for any other).
fn on_title_bar_press(click_count: usize) -> (bool, Gesture) {
    if click_count == 2 { (true, Gesture::Idle) } else { (false, Gesture::Pressed(Op::Move)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::WindowBounds;

    #[test]
    fn the_window_manager_is_asked_once_the_pointer_moves() {
        let press = Gesture::Pressed(Op::Resize(ResizeEdge::Left));
        // A press then a move with the button down asks once.
        assert_eq!(on_move(press, true), (Some(Op::Resize(ResizeEdge::Left)), Gesture::Started));
        assert_eq!(on_move(Gesture::Started, true), (None, Gesture::Started));
        // The window manager ran the move and kept its release: a move without the button ends it, and the next
        // release (an ordinary click) cancels nothing.
        let (_, after) = on_move(Gesture::Started, false);
        assert_eq!(after, Gesture::Idle);
        assert_eq!(on_release(after), (false, Gesture::Idle));
        // A move after the button went up elsewhere forgets the press; no press, no request.
        assert_eq!(on_move(press, false), (None, Gesture::Idle));
        assert_eq!(on_move(Gesture::Idle, true), (None, Gesture::Idle));
        // A release that reaches the window after the request cancels it; a click (no move) has nothing to cancel.
        assert_eq!(on_release(Gesture::Started), (true, Gesture::Idle));
        assert_eq!(on_release(Gesture::Pressed(Op::Move)), (false, Gesture::Idle));
    }

    #[test]
    fn a_double_click_on_the_title_bar_maximizes_or_restores() {
        assert_eq!(on_title_bar_press(1), (false, Gesture::Pressed(Op::Move)));
        assert_eq!(on_title_bar_press(2), (true, Gesture::Idle));
        // A third press in a row starts a move again.
        assert_eq!(on_title_bar_press(3), (false, Gesture::Pressed(Op::Move)));
    }

    #[test]
    fn the_ring_is_the_shadow_without_a_border() {
        // Avalonia's ring is its 8 px shadow plus a 1 px border (9 px); ours leaves the border out (D247).
        assert_eq!(RING, SHADOW);
        assert_eq!(RING, 8.0);
    }

    #[test]
    fn the_grips_cover_the_ring_as_avalonia_arranges_them() {
        // An 800 x 500 client area in an 816 x 516 window.
        let g = grips(816.0, 516.0, RING);
        let at = |edge: ResizeEdge| g.iter().find(|(e, _)| *e == edge).unwrap().1;
        assert_eq!(at(ResizeEdge::Top), (8.0, 0.0, 800.0, 8.0));
        assert_eq!(at(ResizeEdge::Bottom), (8.0, 508.0, 800.0, 8.0));
        assert_eq!(at(ResizeEdge::Left), (0.0, 8.0, 8.0, 500.0));
        assert_eq!(at(ResizeEdge::Right), (808.0, 8.0, 8.0, 500.0));
        assert_eq!(at(ResizeEdge::TopLeft), (0.0, 0.0, 8.0, 8.0));
        assert_eq!(at(ResizeEdge::BottomRight), (808.0, 508.0, 8.0, 8.0));
        // A window smaller than its ring has no edges left between the corners.
        assert_eq!(grips(10.0, 10.0, RING)[0].1, (8.0, 0.0, 0.0, 8.0));
    }

    #[test]
    fn the_window_grows_by_the_ring_where_it_draws_its_frame() {
        let client = gpui::size(px(800.0), px(500.0));
        let outer = outer_size(client);
        if enabled() {
            assert_eq!(outer, gpui::size(px(816.0), px(516.0)));
        } else {
            assert_eq!(outer, client);
        }
        assert_eq!(client_size(outer), client);
        assert_eq!(client_size(gpui::size(px(4.0), px(4.0))).width, px(if enabled() { 0.0 } else { 4.0 }));
    }

    #[test]
    fn options_ask_for_the_frame_and_grow_the_minimum_size() {
        let bounds = WindowBounds::Maximized(gpui::Bounds::new(gpui::point(px(400.0), px(250.0)), gpui::size(px(816.0), px(516.0))));
        let mut options = WindowOptions { window_bounds: Some(bounds), window_min_size: Some(gpui::size(px(640.0), px(400.0))), ..Default::default() };
        apply(&mut options);
        // The bounds were placed already, by the size they were grown to.
        assert_eq!(options.window_bounds, Some(bounds));
        assert_eq!(options.window_min_size, Some(outer_size(gpui::size(px(640.0), px(400.0)))));
        assert_eq!(options.window_decorations, decorations());
        assert_eq!(options.window_background == WindowBackgroundAppearance::Transparent, enabled());
    }
}
