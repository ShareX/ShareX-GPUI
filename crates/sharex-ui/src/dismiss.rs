//! What a press outside an open popup does: the light dismiss of every in-window popup, menu and drop-down.
//!
//! What the C# app does (Avalonia 12.2.0, decompiled, and checked on the app with real input, #677): a popup with
//! light dismiss (`Popup.IsLightDismissEnabled`) shows a window-wide `LightDismissOverlayLayer` while it is open. A
//! press of any button on it (`PointerPressed`: left, right, middle) closes the popup
//! (`Popup.PointerPressedDismissOverlay`), and so does a press on the window's title bar (`ListenForNonClientClick`)
//! and the window losing the activation (`WindowDeactivated`). A wheel turn over the layer closes nothing and scrolls
//! nothing under it. What happens to the press depends on the popup's `OverlayDismissEventPassThrough`:
//! - A ShareX `ContextMenu` sets it (`ContextMenu.Open`): the press is raised again on the control under the pointer,
//!   which also takes the pointer's capture (`Popup.PassThroughEvent`), so that control gets the whole press. A click
//!   on another menu button closes the menu and opens that button's menu; a right-click on another text box opens its
//!   menu; a click on the menu's own button closes the menu, and the button's click opens it again ([`Kind::ContextMenu`]).
//! - Everything else leaves it false (`PopupFlyoutBase`, and the `Popup`s of a `ComboBox`, a `DatePicker` and the
//!   ShareX drop-downs): the press only closes the popup. A click on a check box beside it doesn't check it, and a
//!   click on the popup's own button leaves the popup closed, as the button never saw the press ([`Kind::Popup`]).
//!
//! [`layer`] is that overlay for a GPUI popup: it covers the window under the popup, so nothing under it shows a hover
//! or scrolls, closes the popup on a press of any button (on the native title bar too, which Windows reports outside
//! the client area) and when the window is deactivated, and for a
//! [`Kind::ContextMenu`] hands the press on to what is under it once the popup is gone.
//!
//! Some popups close on a press outside them without the layer (`on_mouse_down_out`), so the press goes on to what is
//! under them, their own button too, whose click would open them again. They note the press ([`closed_by_press`]), and
//! the button skips the click that comes from it ([`just_closed`]). The note lasts until the mouse-up of that press
//! has been handled ([`release_watcher`]), so a press that closed the popup and was released somewhere else leaves
//! nothing behind for the next click (#281).

use gpui::{
    div, App, ClickEvent, DispatchPhase, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement as _, Pixels, PlatformInput, Point, Size, Styled as _, Window,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What a popup is in the C# app, which decides what a press outside it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A ShareX `ContextMenu`: the press that closes it goes on to the control under the pointer.
    ContextMenu,
    /// A `MenuFlyout` or `Flyout`, a combo box's or date picker's drop-down, or a `Popup` with light dismiss: the press
    /// only closes it.
    Popup,
}

impl Kind {
    /// Whether the press that closes the popup goes on to what is under it (`OverlayDismissEventPassThrough`).
    pub const fn passes_press(self) -> bool {
        matches!(self, Kind::ContextMenu)
    }
}

/// What a press outside an open popup does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outside {
    /// The popup closes.
    pub closes: bool,
    /// The press goes on to what is under the pointer once the popup is gone.
    pub passes: bool,
}

/// What a press of `button` outside an open popup of `kind` does: a press of any button closes it
/// (`PointerPressed` is raised for each of them), and only a `ContextMenu` lets it through.
pub fn press_outside(kind: Kind, button: MouseButton) -> Outside {
    let _ = button;
    Outside { closes: true, passes: kind.passes_press() }
}

/// Whether a popup closes for its window's activation going from `was` to `now`: when the window is deactivated
/// (`WindowDeactivated`). A popup opened in a window that isn't active stays until that window has been active.
pub fn closes_on_activation(was: bool, now: bool) -> bool {
    was && !now
}

thread_local! {
    /// The press a popup handed on, while it is sent again: the layer, if it is still there, lets it be.
    static PASSING: Cell<bool> = const { Cell::new(false) };
}

/// The window-wide layer under an open popup of `kind` (see the module): drawn deferred at `priority`, under the popup,
/// over everything else. `on_close` closes the popup.
pub fn layer(kind: Kind, priority: usize, on_close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    gpui::deferred(cover(kind, on_close).absolute().inset_0()).with_priority(priority)
}

/// [`layer`] for a popup drawn anywhere in the window, with no window-sized parent to cover (inside a control, or as a
/// root of its own from a prepaint): the layer takes the window's `viewport` size at its top left. It takes no room
/// where it is placed; `id` keeps its state apart from another layer's beside it.
pub fn window_layer(
    id: impl Into<gpui::ElementId>,
    kind: Kind,
    priority: usize,
    viewport: Size<Pixels>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let layer = gpui::deferred(gpui::anchored().position(gpui::point(gpui::px(0.0), gpui::px(0.0))).child(cover(kind, on_close).w(viewport.width).h(viewport.height)))
        .with_priority(priority);
    div().id(id.into()).absolute().size_0().child(layer).into_any_element()
}

fn cover(kind: Kind, on_close: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    let on_close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_close);
    let (watch, frame) = (on_close.clone(), on_close.clone());
    div()
        .id("dismiss-layer")
        .occlude()
        .on_any_mouse_down(move |e, window, cx| {
            cx.stop_propagation();
            if PASSING.get() {
                return;
            }
            let outside = press_outside(kind, e.button);
            if outside.closes {
                on_close(window, cx);
                // The popup's own button gets no click from this press (it never sees it), or a whole new one when the
                // press goes on, which should act; either way nothing is left to skip.
                forget();
            }
            if outside.passes {
                pass_on(e.clone(), window, cx);
            }
        })
        .child(
            gpui::canvas(
                move |_, window, cx| {
                    // `WindowDeactivated`: the window was active while the popup was open and isn't any more. The state
                    // lives as long as the layer is drawn, so a popup opened again starts from its window as it is.
                    let now = window.is_window_active();
                    let state = window.use_keyed_state("dismiss-active", cx, |w, _| w.is_window_active());
                    let was = *state.read(cx);
                    if was != now {
                        state.update(cx, |s, _| *s = now);
                    }
                    if closes_on_activation(was, now) {
                        let on_close = watch.clone();
                        window.defer(cx, move |window, cx| on_close(window, cx));
                    }
                },
                move |_, _, window, _| {
                    // `ListenForNonClientClick`: a left press on the window's own title bar or frame (a right one opens
                    // the system menu, which closes nothing). Windows sends it to the app at a point outside the client
                    // area, where no layer is; it goes on to the system (a move). A press on a popup drawn past the
                    // window ([`beyond`]) comes at such a point too, so this waits for the bubble phase, where the
                    // popup under it has already stopped it (each menu stops the left presses on itself).
                    keep_open_layer(window, &frame);
                    let frame = frame.clone();
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && !PASSING.get()
                            && closes_on_frame_press(e.button, e.position, window.viewport_size())
                        {
                            frame(window, cx);
                            forget();
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
}

/// `layer`, a popup drawn deferred, shown past its window where GPUI Fast and the platform can (Windows, X11, Wayland),
/// as Avalonia's popups are windows of their own: a menu near the window's edge, or taller than the window, opens
/// beyond it instead of being pushed in or scrolled. On Wayland the compositor places it and ShareX doesn't learn the
/// screen, so a menu there still goes by the window's height and picks its submenus' side in the window. Its input, focus and accessibility stay the window's. A press the
/// window cannot see then reaches only the layer's own listeners, so a layer drawn past the window closes itself on it
/// ([`close_on_press_outside_window`]).
pub fn beyond(layer: gpui::Deferred) -> gpui::Deferred {
    layer.beyond_window()
}

/// A popup: `content` drawn deferred (give it its priority with `with_priority`) and shown past the window where it
/// doesn't fit in it ([`beyond`]). `content` places itself as in the window: an `anchored` element snaps to the screen
/// instead of the window, and a placement of its own reads [`beyond_window_area`] while it prepaints.
///
/// A press the window cannot see closes what the window's [`layer`]s close, the popup with them: each in-window popup
/// is drawn over one, which already closes it when the window is deactivated. A popup without such a layer closes
/// with [`popup_closed_by`], or with an `on_mouse_down_out` inside `content` (GPUI Fast hands that press to it).
pub fn popup(content: impl IntoElement) -> gpui::Deferred {
    beyond(gpui::deferred(OutsideWindow { child: content.into_any_element(), close: None }))
}

/// [`popup`] that runs `close` on a press the window cannot see, for a popup no [`layer`] closes, or one that has to
/// close itself in its own way.
pub fn popup_closed_by(content: impl IntoElement, close: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Deferred {
    beyond(gpui::deferred(OutsideWindow { child: content.into_any_element(), close: Some(Rc::new(close)) }))
}

/// Where a popup hangs from its button: a little under or over it, lined up with its left edge, its centre or its right
/// edge. As Avalonia places a popup, it goes to the button's other side when it only fits there, and moves as far as it
/// has to be on the screen (in the window, where a popup can't be drawn past it).
#[derive(Clone, Copy, Debug)]
pub struct Hanging {
    button_height: f32,
    gap: f32,
    above: bool,
    align: Align,
}

/// The part of its button a [`Hanging`] popup is lined up with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Hanging {
    /// 4px under a button `button_height` high.
    pub fn below(button_height: f32, align: Align) -> Self {
        Self { button_height, gap: 4.0, above: false, align }
    }

    /// 4px over a button `button_height` high.
    pub fn above(button_height: f32, align: Align) -> Self {
        Self { above: true, ..Self::below(button_height, align) }
    }

    pub fn gap(self, gap: f32) -> Self {
        Self { gap, ..self }
    }

    /// The popup's place, a child of the `relative` element whose top is the button: `popup` makes the popup
    /// ([`popup`], [`popup_closed_by`]) of the placed content.
    pub fn place(self, content: impl IntoElement, popup: impl FnOnce(gpui::Anchored) -> gpui::Deferred) -> gpui::Div {
        use gpui::Anchor::{BottomCenter, BottomLeft, BottomRight, TopCenter, TopLeft, TopRight};
        let (left, top, bottom) = match self.align {
            Align::Left => (0.0, TopLeft, BottomLeft),
            Align::Center => (0.5, TopCenter, BottomCenter),
            Align::Right => (1.0, TopRight, BottomRight),
        };
        let (corner, anchor, gap) = if self.above { (top, bottom, -self.gap) } else { (bottom, top, self.gap) };
        let button = gpui::Bounds::new(Point::default(), gpui::size(gpui::px(0.0), gpui::px(self.button_height)));
        let placed = gpui::anchored()
            .position_mode(gpui::AnchoredPositionMode::Local)
            .attach(button, corner)
            .anchor(anchor)
            .offset(gpui::point(gpui::px(0.0), gpui::px(gap)))
            .snap_to_window_with_margin(gpui::px(4.0))
            .child(content);
        div().absolute().top_0().left(gpui::relative(left)).child(popup(placed))
    }
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

thread_local! {
    /// What each window's [`layer`]s close, as they were last painted: a layer's own `on_close` lives as long as the
    /// listeners it registered, which a frame drawn again without it drops, so a dead one is a closed popup.
    static OPEN_LAYERS: RefCell<Vec<(gpui::AnyWindowHandle, std::rc::Weak<dyn Fn(&mut Window, &mut App)>)>> =
        const { RefCell::new(Vec::new()) };
}

/// Notes the layer that closes with `close` as open in `window` ([`close_open_layers`]).
fn keep_open_layer(window: &Window, close: &Close) {
    let handle = window.window_handle();
    let weak = Rc::downgrade(close);
    OPEN_LAYERS.with_borrow_mut(|layers| {
        layers.retain(|(_, l)| l.strong_count() > 0);
        if !layers.iter().any(|(w, l)| *w == handle && l.ptr_eq(&weak)) {
            layers.push((handle, weak));
        }
    });
}

/// Closes what the [`layer`]s open in `window` close: what a press on its title bar would close.
fn close_open_layers(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let open: Vec<Close> = OPEN_LAYERS.with_borrow(|layers| layers.iter().filter(|(w, _)| *w == handle).filter_map(|(_, l)| l.upgrade()).collect());
    for close in open {
        close(window, cx);
    }
}

/// [`popup`]'s content: laid out, placed and drawn as `child` is, with the listener for a press the window cannot see
/// registered inside the layer, where GPUI Fast hands that press.
struct OutsideWindow {
    child: gpui::AnyElement,
    close: Option<Close>,
}

impl gpui::Element for OutsideWindow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.prepaint(window, cx);
    }

    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: gpui::Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.paint(window, cx);
        let close = self.close.clone();
        close_on_press_outside_window(window, move |window, cx| match &close {
            Some(close) => close(window, cx),
            None => close_open_layers(window, cx),
        });
    }
}

/// An empty element that runs `close` on a press the window cannot see; draw it inside a popup drawn past the window
/// ([`beyond`]) that closes in its own way.
pub fn closes_outside_window(close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let close: Close = Rc::new(close);
    gpui::canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let close = close.clone();
            close_on_press_outside_window(window, move |window, cx| close(window, cx));
        },
    )
    .absolute()
    .size_0()
}

/// While a layer drawn past its window ([`beyond`]) prepaints: the area it may take, the visible part of its screen, in
/// window coordinates. `None` in the window, and where the platform places popups itself (Wayland).
pub fn beyond_window_area(window: &Window) -> Option<gpui::Bounds<Pixels>> {
    window.beyond_window_area()
}

/// Calls `close` on a press the window cannot see while the popup that registers it (from its paint, inside a layer
/// drawn past the window, [`beyond`]) is drawn: on another window, the desktop, or one taking the activation from the
/// window, which GPUI Fast hands only to the popups' listeners, at a point nowhere in the window
/// ([`is_press_the_window_cannot_see`]). A press on the popup itself, even past the window's edge, is the popup's, and
/// one in the window or on its title bar is left to [`layer`].
pub fn close_on_press_outside_window(window: &mut Window, close: impl Fn(&mut Window, &mut App) + 'static) {
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture && !PASSING.get() && is_press_the_window_cannot_see(e.position) {
            close(window, cx);
            forget();
        }
    });
}

/// Whether a press at `position` is the one GPUI Fast hands popups for a press the window cannot see: at -1,000,000
/// on both axes, where nothing is drawn (its `outside_press::POSITION`, private to it).
pub fn is_press_the_window_cannot_see(position: Point<Pixels>) -> bool {
    position.x <= gpui::px(-999_999.0) && position.y <= gpui::px(-999_999.0)
}

/// Whether a press at `position` is outside a window's client area of size `viewport`: on its native title bar or frame.
pub fn outside_client(position: Point<Pixels>, viewport: Size<Pixels>) -> bool {
    let zero = gpui::px(0.0);
    position.x < zero || position.y < zero || position.x >= viewport.width || position.y >= viewport.height
}

/// Whether a press of `button` at `position` on a window of size `viewport` closes its popups as a press on the title
/// bar or frame: a left one only (`RawPointerEventType.NonClientLeftButtonDown`).
pub fn closes_on_frame_press(button: MouseButton, position: Point<Pixels>, viewport: Size<Pixels>) -> bool {
    button == MouseButton::Left && outside_client(position, viewport)
}

/// Sends `press` again once the popup it closed is gone: the window is drawn without it first, so the press finds the
/// control under the pointer, which gets all of it (its focus, its click on the release, a drag), as
/// `Popup.PassThroughEvent` raises it on that control.
fn pass_on(press: MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        window.draw(cx).clear(cx);
        PASSING.set(true);
        window.dispatch_event(PlatformInput::MouseDown(press), cx);
        PASSING.set(false);
    });
}

/// A press that closed a popup without the layer, kept for the popup's own button.
#[derive(Clone, Debug, PartialEq)]
struct Note {
    key: String,
    position: Point<Pixels>,
}

thread_local! {
    static LAST: RefCell<Option<Note>> = const { RefCell::new(None) };
}

/// Notes that the popup `key` was closed by a mouse-down at `position`.
pub fn closed_by_press(key: impl Into<String>, position: Point<Pixels>) {
    LAST.with(|l| *l.borrow_mut() = Some(Note { key: key.into(), position }));
}

/// Whether the press at `position` just closed the popup `key`. Answers once.
pub fn just_closed_at(key: &str, position: Point<Pixels>) -> bool {
    LAST.with(|l| {
        let mut l = l.borrow_mut();
        let hit = l.as_ref().is_some_and(|n| n.key == key && n.position == position);
        if hit {
            *l = None;
        }
        hit
    })
}

/// Whether the press of this click just closed the popup `key`: the button should leave it closed.
pub fn just_closed(key: &str, e: &ClickEvent) -> bool {
    match e {
        ClickEvent::Mouse(m) => just_closed_at(key, m.down.position),
        _ => false,
    }
}

/// Forgets the noted press: its mouse-up has been handled, so no click can come from it any more.
pub fn forget() {
    LAST.with(|l| *l.borrow_mut() = None);
}

fn noted() -> bool {
    LAST.with(|l| l.borrow().is_some())
}

/// An empty element that forgets a noted press once the mouse-up after it has been handled, wherever it was released:
/// the click from that press, if any, comes in that mouse-up's handling and still finds the note. Any one of them in a
/// window is enough; the buttons that open such popups ([`crate::controls::DropdownButton`],
/// [`crate::controls::IconButton`]) draw it.
pub fn release_watcher() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && noted() {
                    window.defer(cx, |_, _| forget());
                }
            });
        },
    )
    .absolute()
    .size_0()
}

type WindowMouseDownCallback = Rc<dyn Fn(gpui::AnyWindowHandle, &mut App)>;

#[derive(Default)]
struct WindowMouseDownHook(Option<WindowMouseDownCallback>);
impl gpui::Global for WindowMouseDownHook {}

/// Installs a callback notified in capture phase whenever any window with
/// [`crate::focus::tab_navigation`] receives a mouse-down event, without consuming the press.
/// Used by anchored popup menus on Wayland to dismiss themselves when the user clicks in
/// another ShareX window (#1434).
pub fn set_window_mouse_down_hook(hook: impl Fn(gpui::AnyWindowHandle, &mut App) + 'static, cx: &mut App) {
    cx.default_global::<WindowMouseDownHook>().0 = Some(Rc::new(hook));
}

/// Clears the callback installed by [`set_window_mouse_down_hook`].
pub fn clear_window_mouse_down_hook(cx: &mut App) {
    if cx.has_global::<WindowMouseDownHook>() {
        cx.global_mut::<WindowMouseDownHook>().0 = None;
    }
}

/// Notifies the installed [`set_window_mouse_down_hook`] callback, if any, that a mouse button
/// went down in `window`.
pub fn notify_window_mouse_down(window: gpui::AnyWindowHandle, cx: &mut App) {
    let hook = cx.try_global::<WindowMouseDownHook>().and_then(|h| h.0.clone());
    if let Some(hook) = hook {
        hook(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    /// A 40px high and 60px wide button at `at` with a 200 x 300 popup hanging from it.
    struct HangingHost {
        at: (f32, f32),
        hanging: Hanging,
    }

    impl gpui::Render for HangingHost {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let content = div().w(px(200.0)).h(px(300.0)).debug_selector(|| "hanging".into());
            let button = div().w(px(60.0)).h(px(40.0));
            div().size_full().child(
                div().absolute().left(px(self.at.0)).top(px(self.at.1)).child(div().relative().child(button).child(self.hanging.place(content, popup))),
            )
        }
    }

    /// Where the popup goes with the button at `at` in an 800 x 600 window.
    fn hung(at: (f32, f32), hanging: Hanging, cx: &mut gpui::TestAppContext) -> (f32, f32) {
        let window = cx.open_window(gpui::size(px(800.0), px(600.0)), move |_, _| HangingHost { at, hanging });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let bounds = cx.debug_bounds("hanging").expect("the popup is drawn");
        assert_eq!(bounds.size, gpui::size(px(200.0), px(300.0)));
        (bounds.origin.x.into(), bounds.origin.y.into())
    }

    #[gpui::test]
    fn a_hanging_popup_stays_on_the_screen(cx: &mut gpui::TestAppContext) {
        // Lined up with the button's left, centre and right.
        assert_eq!(hung((300.0, 100.0), Hanging::below(40.0, Align::Left), cx), (300.0, 144.0));
        assert_eq!(hung((300.0, 100.0), Hanging::below(40.0, Align::Center), cx), (230.0, 144.0));
        assert_eq!(hung((300.0, 100.0), Hanging::below(40.0, Align::Right).gap(8.0), cx), (160.0, 148.0));
        assert_eq!(hung((300.0, 400.0), Hanging::above(40.0, Align::Left), cx), (300.0, 96.0));
        // On the button's other side where it only fits there.
        assert_eq!(hung((300.0, 400.0), Hanging::below(40.0, Align::Left), cx), (300.0, 96.0));
        assert_eq!(hung((300.0, 100.0), Hanging::above(40.0, Align::Left), cx), (300.0, 144.0));
        // Moved in from the right edge.
        assert_eq!(hung((700.0, 100.0), Hanging::below(40.0, Align::Left), cx), (596.0, 144.0));
    }

    #[test]
    fn only_the_same_press_on_the_same_popup_counts() {
        let at = point(px(10.0), px(20.0));
        closed_by_press("Width", at);
        assert!(!just_closed_at("BorderStyle", at));
        assert!(!just_closed_at("Width", point(px(11.0), px(20.0))));
        assert!(just_closed_at("Width", at));
        // Answered once: the next click opens it again.
        assert!(!just_closed_at("Width", at));
    }

    #[test]
    fn a_press_released_elsewhere_leaves_nothing_for_the_next_click() {
        // #281: the press on the button closed the popup, and its release was somewhere else, so no click came.
        let at = point(px(10.0), px(20.0));
        closed_by_press("Zoom", at);
        // The watcher forgets it once that mouse-up has been handled.
        forget();
        assert!(!noted());
        // The next click on the button at the same pixel opens the popup.
        assert!(!just_closed_at("Zoom", at));
    }

    #[test]
    fn the_click_of_the_press_comes_before_the_note_is_forgotten() {
        // The click comes in the handling of the mouse-up, before the watcher's deferred forget runs.
        let at = point(px(3.0), px(4.0));
        closed_by_press("Zoom", at);
        assert!(noted());
        assert!(just_closed_at("Zoom", at));
        forget();
        assert!(!just_closed_at("Zoom", at));
    }

    #[test]
    fn a_new_press_replaces_the_note() {
        let (a, b) = (point(px(1.0), px(1.0)), point(px(2.0), px(2.0)));
        closed_by_press("Width", a);
        closed_by_press("Zoom", b);
        assert!(!just_closed_at("Width", a));
        assert!(just_closed_at("Zoom", b));
    }

    #[test]
    fn only_a_context_menu_lets_the_press_through() {
        assert!(Kind::ContextMenu.passes_press());
        assert!(!Kind::Popup.passes_press());
    }

    #[test]
    fn a_press_of_any_button_closes_every_popup() {
        let buttons = [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Navigate(gpui::NavigationDirection::Back),
            MouseButton::Navigate(gpui::NavigationDirection::Forward),
        ];
        for button in buttons {
            assert_eq!(press_outside(Kind::ContextMenu, button), Outside { closes: true, passes: true }, "{button:?}");
            assert_eq!(press_outside(Kind::Popup, button), Outside { closes: true, passes: false }, "{button:?}");
        }
    }

    #[test]
    fn a_press_on_the_title_bar_is_outside_the_client_area() {
        let viewport = gpui::size(px(800.0), px(600.0));
        // Windows sends a press on the native title bar above the client area.
        assert!(outside_client(point(px(300.0), px(-12.0)), viewport));
        assert!(outside_client(point(px(-3.0), px(100.0)), viewport));
        assert!(outside_client(point(px(800.0), px(100.0)), viewport));
        assert!(!outside_client(point(px(0.0), px(0.0)), viewport));
        assert!(!outside_client(point(px(799.0), px(599.0)), viewport));
        // Only a left press there closes popups; a right one opens the system menu.
        let title_bar = point(px(300.0), px(-12.0));
        assert!(closes_on_frame_press(MouseButton::Left, title_bar, viewport));
        assert!(!closes_on_frame_press(MouseButton::Right, title_bar, viewport));
        assert!(!closes_on_frame_press(MouseButton::Left, point(px(300.0), px(12.0)), viewport));
    }

    #[test]
    fn only_the_window_being_deactivated_closes_a_popup() {
        assert!(closes_on_activation(true, false));
        assert!(!closes_on_activation(true, true));
        // Opened in a window that isn't active (posted input), it stays until the window has been active.
        assert!(!closes_on_activation(false, false));
        assert!(!closes_on_activation(false, true));
    }
}
