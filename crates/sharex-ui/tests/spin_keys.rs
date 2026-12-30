//! Up, Down and the wheel step the number box that has the keyboard, as Avalonia's `ButtonSpinner` does.

mod common;

use gpui::component::input::InputState;
use gpui::{div, point, px, AppContext as _, Context, Entity, IntoElement, Modifiers, ParentElement as _, Render, ScrollDelta, ScrollEvent, Styled as _, VisualTestContext, Window};
use sharex_theme::ThemeKind;
use sharex_ui::form::{self, SpinKeys as _};
use sharex_ui::text_undo::SetText as _;
use sharex_ui::Theme;

const MAX: i32 = 12;

struct Boxes {
    /// The box of a settings window and one built by hand.
    states: [Entity<InputState>; 2],
    values: [i32; 2],
}

impl Boxes {
    fn step(&mut self, index: usize, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.values[index] += delta;
        self.states[index].clone().set_text(self.values[index].to_string(), window, cx);
        cx.notify();
    }
}

impl Render for Boxes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (p, density) = (Theme::get(cx).palette.clone(), Theme::get(cx).density.clone());
        let step = |index: usize, delta: i32| cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| this.step(index, delta, window, cx));
        let input = |index: usize| sharex_ui::text_menu::input(form::frame_input(&self.states[index]), &self.states[index]);
        let settings = form::number_box_spin("box", true, (self.values[0] < MAX, true), 130.0, input(0), &self.states[0], step(0, 1), step(0, -1), &p, &density);
        let by_hand = form::text_box_frame(true, &p).w(px(130.0)).spin_keys(&self.states[1], (self.values[1] < MAX).then(|| step(1, 1)), Some(step(1, -1))).child(input(1));
        div().size_full().child(settings).child(by_hand)
    }
}

fn open(cx: &mut gpui::TestAppContext) -> (Entity<Boxes>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|window, cx| Boxes { states: [(); 2].map(|_| cx.new(|cx| InputState::new(window, cx).default_value("10"))), values: [10; 2] });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (view, cx)
}

fn focus(view: &Entity<Boxes>, index: usize, cx: &mut VisualTestContext) {
    let state = view.read_with(cx, |v, _| v.states[index].clone());
    cx.update(|window, cx| state.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
}

#[gpui::test]
fn up_and_down_step_the_box_with_the_keyboard(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    for index in 0..2 {
        focus(&view, index, cx);
        let mut press = |keys: &str| {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            view.read_with(cx, |v, cx| (v.values[index], v.states[index].read(cx).value().to_string()))
        };
        assert_eq!(press("up"), (11, "11".into()));
        assert_eq!(press("up"), (12, "12".into()));
        assert_eq!(press("up"), (12, "12".into()), "the end of the range");
        assert_eq!(press("down"), (11, "11".into()));
        assert_eq!(press("shift-up"), (11, "11".into()), "selects the text");
    }
    assert_eq!(view.read_with(cx, |v, _| v.values), [11, 11]);
}

#[gpui::test]
fn the_wheel_steps_only_the_box_with_the_keyboard(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    focus(&view, 0, cx);
    let height = cx.update(|_, cx| Theme::get(cx).density.settings_number_box_height);
    let mut wheel = |y: f32, up: bool| {
        cx.simulate_event(ScrollEvent {
            position: point(px(20.0), px(y)),
            // More than a notch however many lines the system scrolls for one, which is still one step.
            delta: ScrollDelta::Lines(point(0.0, if up { 1000.0 } else { -1000.0 })),
            modifiers: Modifiers::none(),
            ..Default::default()
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| v.values)
    };
    assert_eq!(wheel(height / 2.0, true), [11, 10]);
    assert_eq!(wheel(height / 2.0, false), [10, 10]);
    assert_eq!(wheel(height + 16.0, true), [10, 10], "the box under the pointer has no keyboard");
}

/// Number boxes marked in one file and drawn in another: where they are drawn.
const DRAWN_ELSEWHERE: &[(&str, &str)] = &[("sharex-app/src/destination_settings_form_view.rs", "sharex-app/src/destination_s3_view.rs")];

/// Every file that makes a number box (`text_undo::number_box`) gives it its keys, by hand or with the settings'
/// `number_box_spin`.
#[test]
fn every_number_box_takes_the_keys() {
    let crates = common::crates_dir();
    let read = |rel: &str| common::without_tests(&std::fs::read_to_string(crates.join(rel)).unwrap()).to_string();
    let mut boxes = 0;
    for file in common::all_crate_sources() {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        if !read(&rel).contains("text_undo::number_box(") {
            continue;
        }
        boxes += 1;
        let drawn = DRAWN_ELSEWHERE.iter().find(|(made, _)| *made == rel).map_or(rel.as_str(), |(_, drawn)| drawn);
        let code = read(drawn);
        assert!(code.contains(".spin_keys(") || code.contains("number_box_spin("), "{drawn}: Up, Down and the wheel don't step its number boxes; use `sharex_ui::form::SpinKeys`");
    }
    assert!(boxes > 20, "found only {boxes} files with number boxes");
}
