//! A held button that repeats (Avalonia's `RepeatButton`): [`crate::scroll_bar::REPEAT_DELAY`] after the left press it
//! runs its click, then every [`crate::scroll_bar::REPEAT_INTERVAL`] until the button comes up, wherever the pointer
//! goes. The click of the press itself stays the button's own.

use crate::scroll_bar::{REPEAT_DELAY, REPEAT_INTERVAL};
use gpui::{
    App, Bounds, ClickEvent, Context, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Task, Window,
};
use std::rc::Rc;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Repeats `click` while the button it is a child of is held. The button is `relative` or otherwise positioned and has
/// an id, under which the press is kept from frame to frame. `None` is a button that does nothing now (a number box's at
/// the end of its range): a held one stops there, as a disabled `RepeatButton` loses its press. Add it in both cases.
pub fn hold_repeat(click: Option<Click>) -> impl IntoElement {
    HoldRepeat { click }
}

struct HoldRepeat {
    click: Option<Click>,
}

#[derive(Default)]
struct Held {
    /// The click as the button was last drawn, so that a repeat goes on from the value the last one left.
    click: Option<Click>,
    /// Repeats the click while the button is held; dropping it ends that.
    repeat: Option<Task<()>>,
    /// Ends the press when the window stops being active, where the button can come up unseen.
    _activation: Option<gpui::Subscription>,
}

impl Held {
    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repeat = Some(cx.spawn_in(window, async move |this, cx| {
            let mut delay = REPEAT_DELAY;
            loop {
                cx.background_executor().timer(delay).await;
                delay = REPEAT_INTERVAL;
                let Ok(Some(click)) = this.read_with(cx, |held, _| held.click.clone()) else { break };
                if cx.update(|window, cx| click(&ClickEvent::default(), window, cx)).is_err() {
                    break;
                }
            }
        }));
    }
}

impl Element for HoldRepeat {
    type RequestLayoutState = ();
    type PrepaintState = (gpui::Entity<Held>, Hitbox);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        let state = window.use_keyed_state("hold-repeat", cx, |window, cx| Held {
            _activation: Some(cx.observe_window_activation(window, |held: &mut Held, window, _| {
                if !window.is_window_active() {
                    held.repeat = None;
                }
            })),
            ..Held::default()
        });
        let click = self.click.take();
        state.update(cx, |held, _| {
            if click.is_none() {
                held.repeat = None;
            }
            held.click = click;
        });
        (state, window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), (state, hitbox): &mut Self::PrepaintState, window: &mut Window, _: &mut App) {
        let (pressed, hitbox) = (state.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                pressed.update(cx, |held, cx| {
                    if held.click.is_some() {
                        held.press(window, cx);
                    }
                });
            }
        });
        // In the capture phase, as the button can come up over anything.
        let released = state.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && e.button == MouseButton::Left && released.read(cx).repeat.is_some() {
                released.update(cx, |held, _| held.repeat = None);
            }
        });
        // The button came up where the window couldn't see it.
        let moved = state.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && e.pressed_button != Some(MouseButton::Left) && moved.read(cx).repeat.is_some() {
                moved.update(cx, |held, _| held.repeat = None);
            }
        });
    }
}
