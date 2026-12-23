//! Tab and Shift+Tab select all the text of the single-line text box they move the focus to, as Avalonia's
//! `TextBox.OnGotFocus` does for `NavigationMethod.Tab` (#1370), so typing replaces it. A multi-line box, and a box
//! focused any other way, keep the caret.

use gpui::component::input::{Input, InputState, Textarea, TextareaState};
use gpui::{div, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render, VisualTestContext, Window};
use sharex_theme::ThemeKind;
use sharex_ui::Theme;
use std::ops::Range;

struct Boxes {
    width: Entity<InputState>,
    height: Entity<InputState>,
    area: Entity<TextareaState>,
    empty: Entity<InputState>,
}

impl Render for Boxes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::focus::tab_navigation(div())
            .child(Input::new(&self.width))
            .child(Input::new(&self.height))
            .child(Textarea::new(&self.area))
            .child(Input::new(&self.empty))
    }
}

fn open(cx: &mut gpui::TestAppContext) -> (Entity<Boxes>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|window, cx| Boxes {
        width: cx.new(|cx| InputState::new(window, cx).default_value("200")),
        height: cx.new(|cx| InputState::new(window, cx).default_value("150")),
        area: cx.new(|cx| TextareaState::new(window, cx).default_value("one\ntwo")),
        empty: cx.new(|cx| InputState::new(window, cx)),
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (view, cx)
}

fn boxes(view: &Entity<Boxes>, cx: &mut VisualTestContext) -> (Entity<InputState>, Entity<InputState>, Entity<TextareaState>, Entity<InputState>) {
    view.read_with(cx, |v, _| (v.width.clone(), v.height.clone(), v.area.clone(), v.empty.clone()))
}

fn selection(input: &Entity<InputState>, cx: &mut VisualTestContext) -> Range<usize> {
    input.read_with(cx, |s, _| s.selected_range())
}

fn text(input: &Entity<InputState>, cx: &mut VisualTestContext) -> String {
    input.read_with(cx, |s, _| s.value().to_string())
}

fn focused(input: &Entity<InputState>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| input.read(cx).focus_handle(cx).is_focused(window))
}

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

/// The issue's case: Tab from the width box selects the height box's `150`, and a typed 7 replaces it.
#[gpui::test]
fn tab_selects_the_next_box_and_typing_replaces_it(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    let (width, height, _, _) = boxes(&view, cx);
    cx.update(|window, cx| width.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();

    press("tab", cx);
    assert!(focused(&height, cx));
    assert_eq!(selection(&height, cx), 0..3);
    cx.simulate_input("7");
    cx.run_until_parked();
    assert_eq!(text(&height, cx), "7");
}

/// Shift+Tab is `NavigationMethod.Tab` too.
#[gpui::test]
fn shift_tab_selects_the_previous_box(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    let (width, height, _, _) = boxes(&view, cx);
    cx.update(|window, cx| height.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();

    press("shift-tab", cx);
    assert!(focused(&width, cx));
    assert_eq!(selection(&width, cx), 0..3);
}

/// A multi-line box (`AcceptsReturn`) keeps its caret, and an empty box has nothing to select.
#[gpui::test]
fn a_text_area_and_an_empty_box_keep_their_caret(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    let (_, height, area, empty) = boxes(&view, cx);
    let area_caret = area.read_with(cx, |s, _| s.selected_range());
    cx.update(|window, cx| height.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();

    press("tab", cx);
    assert!(cx.update(|window, cx| area.read(cx).focus_handle(cx).is_focused(window)));
    assert_eq!(area.read_with(cx, |s, _| s.selected_range()), area_caret);

    press("tab", cx);
    assert!(focused(&empty, cx));
    assert!(selection(&empty, cx).is_empty());
}

/// Focus from code (a click, an access key, a window giving a box the focus) keeps the caret where it was.
#[gpui::test]
fn focus_from_code_keeps_the_caret(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    let (width, height, _, _) = boxes(&view, cx);
    cx.update(|_, cx| height.update(cx, |s, cx| s.set_selected_range(1..1, cx)));
    cx.update(|window, cx| width.update(cx, |s, cx| s.focus(window, cx)));
    cx.update(|window, cx| height.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    assert!(focused(&height, cx));
    assert_eq!(selection(&height, cx), 1..1);
}

/// Selecting adds no undo step (Avalonia's `SelectAll` doesn't): undo after the typed 7 gives the old text back.
#[gpui::test]
fn undo_after_typing_over_the_selection_gives_the_old_text(cx: &mut gpui::TestAppContext) {
    let (view, cx) = open(cx);
    let (width, height, _, _) = boxes(&view, cx);
    cx.update(|window, cx| width.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();

    press("tab", cx);
    assert!(!cx.update(|_, cx| sharex_ui::text_undo::can_undo(&height, cx)), "selecting is not an undo step");
    cx.simulate_input("7");
    cx.run_until_parked();
    let undo = format!("{}-z", cx.update(|_, cx| sharex_ui::text_undo::secondary(cx)));
    press(&undo, cx);
    assert_eq!(text(&height, cx), "150");
}
