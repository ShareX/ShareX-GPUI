//! A number box's spinner button steps again and again while it is held, as Avalonia's `RepeatButton` does: after
//! 300ms, then every 100ms, and once more for the click itself when it is let go.

use gpui::{div, point, px, Context, IntoElement, Modifiers, MouseButton, ParentElement as _, Render, Styled as _, VisualTestContext, Window};
use sharex_theme::ThemeKind;
use sharex_ui::{form, Theme};
use std::time::Duration;

struct Spinner {
    value: i32,
    max: i32,
}

impl Render for Spinner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Theme::get(cx).palette.clone();
        let value = self.value;
        // The value as drawn, so a repeat that kept the press's own click would step to the same one again.
        let step = cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
            this.value = value + 1;
            cx.notify();
        });
        div().h(px(40.0)).flex().child(form::spin_button("up", true, value < self.max, &p, step))
    }
}

fn open(cx: &mut gpui::TestAppContext, max: i32) -> (gpui::Entity<Spinner>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(move |_, _| Spinner { value: 0, max });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (view, cx)
}

/// Lets `ms` pass in steps of 50ms, with the window drawn after each.
fn wait(ms: u64, cx: &mut VisualTestContext) {
    for _ in 0..ms / 50 {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_held_spinner_button_repeats(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx, 100);
    let on = point(px(17.0), px(20.0));
    let value = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.value);
    cx.simulate_mouse_down(on, MouseButton::Left, Modifiers::none());
    wait(250, cx);
    assert_eq!(value(cx), 0, "nothing before the delay");
    wait(400, cx);
    assert_eq!(value(cx), 4, "at 300, 400, 500 and 600ms");
    cx.simulate_mouse_up(on, MouseButton::Left, Modifiers::none());
    wait(1000, cx);
    assert_eq!(value(cx), 5, "the click itself, and nothing after it");
    cx.simulate_click(on, Modifiers::none());
    wait(1000, cx);
    assert_eq!(value(cx), 6, "a short click steps once");
}

#[gpui::test]
fn a_held_spinner_button_stops_at_the_end_of_the_range(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx, 3);
    let on = point(px(17.0), px(20.0));
    cx.simulate_mouse_down(on, MouseButton::Left, Modifiers::none());
    wait(2000, cx);
    assert_eq!(view.read_with(cx, |v, _| v.value), 3);
    // Room again while the button is still down: its press is over.
    view.update(cx, |v, cx| {
        v.max = 100;
        cx.notify();
    });
    wait(1000, cx);
    assert_eq!(view.read_with(cx, |v, _| v.value), 3);
}

#[gpui::test]
fn a_button_let_go_elsewhere_stops_repeating(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx, 100);
    let away = point(px(300.0), px(300.0));
    cx.simulate_mouse_down(point(px(17.0), px(20.0)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::none());
    wait(450, cx);
    assert_eq!(view.read_with(cx, |v, _| v.value), 2, "it repeats wherever the pointer goes");
    cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
    wait(1000, cx);
    assert_eq!(view.read_with(cx, |v, _| v.value), 2, "and no click where it isn't released on the button");
}
