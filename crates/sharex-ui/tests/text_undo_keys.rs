//! Ctrl+Z and Ctrl+Y in text boxes go through ShareX's undo steps (`sharex_ui::text_undo`), which take the steps
//! Avalonia's `TextBox` takes, not GPUI Kit's own history (#1299).

use gpui::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui::{div, AppContext as _, Context, Entity, EntityInputHandler as _, IntoElement, ParentElement as _, Render, VisualTestContext, Window};
use sharex_theme::ThemeKind;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::{text_undo, Theme};
use std::{cell::RefCell, rc::Rc};

struct Boxes {
    input: Entity<InputState>,
    area: Entity<TextareaState>,
}

impl Render for Boxes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(Input::new(&self.input)).child(Textarea::new(&self.area))
    }
}

/// The two boxes, the text box focused; `number` marks it as a number box in the update that creates it, as the
/// editors' panels do.
fn open<'a>(cx: &'a mut gpui::TestAppContext, text: &str, number: bool) -> (Entity<InputState>, Entity<TextareaState>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let text = text.to_string();
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        if number {
            text_undo::number_box(&input, cx);
        }
        Boxes { input, area: cx.new(|cx| TextareaState::new(window, cx)) }
    });
    let (input, area) = view.read_with(cx, |v, _| (v.input.clone(), v.area.clone()));
    cx.update(|window, _| window.activate_window());
    cx.update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    (input, area, cx)
}

fn text(input: &Entity<InputState>, cx: &mut VisualTestContext) -> String {
    input.read_with(cx, |s, _| s.value().to_string())
}

/// `keys` with `secondary` as Ctrl, or Cmd on macOS.
fn keys(keys: &str, cx: &mut VisualTestContext) -> String {
    let secondary = cx.update(|_, cx| text_undo::secondary(cx));
    keys.replace("secondary", secondary)
}

/// Presses `keys` and gives the text after each.
fn press(keys_: &[&str], input: &Entity<InputState>, cx: &mut VisualTestContext) -> Vec<String> {
    keys_
        .iter()
        .map(|k| {
            let k = keys(k, cx);
            cx.simulate_keystrokes(&k);
            cx.run_until_parked();
            text(input, cx)
        })
        .collect()
}

/// The issue's case: a box at 100 emptied and 47 typed in it undoes to 4, then empty, then 100, as C# does, and redoes
/// back. Each step reaches the box's subscribers as a change, as Avalonia's `TextChanged` reaches `NumericUpDown`.
#[gpui::test]
fn typing_undoes_a_character_at_a_time(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "100", false);
    let changes = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        let changes = changes.clone();
        cx.subscribe(&input, move |s, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                changes.borrow_mut().push(s.read(cx).value().to_string());
            }
        })
        .detach();
    });
    cx.update(|window, cx| input.update(cx, |s, cx| s.select_all(window, cx)));
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("47");
    cx.run_until_parked();
    assert_eq!(text(&input, cx), "47");
    changes.borrow_mut().clear();

    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-z", "secondary-z"], &input, cx), ["4", "", "100", "100"]);
    assert_eq!(*changes.borrow(), ["4", "", "100"]);
    assert_eq!(press(&["secondary-y", "secondary-shift-z", "secondary-y", "secondary-y"], &input, cx), ["", "4", "47", "47"]);
}

/// Backspace and Delete take a step on both sides; Space takes one before it.
#[gpui::test]
fn backspace_and_space_take_their_own_steps(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", false);
    cx.simulate_input("ab");
    cx.simulate_keystrokes("space");
    cx.simulate_input("c");
    cx.simulate_keystrokes("backspace backspace");
    cx.run_until_parked();
    assert_eq!(text(&input, cx), "ab");
    let steps = press(&["secondary-z"; 7], &input, cx);
    assert_eq!(steps, ["ab ", "ab c", "ab ", "ab", "a", "", ""]);
}

/// Text set from code clears the steps (`TextMutationKind.ExternalReplacement`), and an undo after it does nothing.
#[gpui::test]
fn text_set_from_code_starts_the_steps_again(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "abc", false);
    cx.simulate_input("de");
    cx.run_until_parked();
    cx.update(|window, cx| input.update(cx, |s, cx| s.set_value("xyz", window, cx)));
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| text_undo::can_undo(&input, cx)));
    assert_eq!(press(&["secondary-z"], &input, cx), ["xyz"]);
    cx.simulate_input("1");
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z", "secondary-z"], &input, cx), ["xyz", "xyz"]);
}

/// Text set from code with `set_text` clears the steps even when it is the box's text already (`CoerceText`), in a
/// text box and a text area; the kit's own `set_value` with the same text can't be seen, and keeps them (#1303).
#[gpui::test]
fn the_same_text_set_from_code_starts_the_steps_again(cx: &mut gpui::TestAppContext) {
    let (input, area, cx) = open(cx, "abc", false);
    cx.simulate_input("de");
    cx.run_until_parked();
    cx.update(|window, cx| input.set_text("abcde", window, cx));
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| text_undo::can_undo(&input, cx)));
    assert_eq!(press(&["secondary-z"], &input, cx), ["abcde"]);
    cx.simulate_input("f");
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z", "secondary-z"], &input, cx), ["abcde", "abcde"]);

    cx.update(|window, cx| input.set_text("q", window, cx));
    cx.simulate_input("r");
    cx.run_until_parked();
    cx.update(|window, cx| input.update(cx, |s, cx| s.set_value("qr", window, cx)));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| text_undo::can_undo(&input, cx)));

    cx.update(|window, cx| area.update(cx, |s, cx| s.focus(window, cx)));
    cx.simulate_input("xy");
    cx.run_until_parked();
    cx.update(|window, cx| area.set_text("xy", window, cx));
    cx.run_until_parked();
    let undo = keys("secondary-z", cx);
    cx.simulate_keystrokes(&undo);
    cx.run_until_parked();
    assert_eq!(area.read_with(cx, |s, _| s.value().to_string()), "xy");
}

/// A number box writes its text back when it is left, which clears its steps even when the text stays the same: an
/// emptied box left and typed in again undoes no further than empty (`NumericUpDown.OnLostFocus`).
#[gpui::test]
fn a_number_box_left_forgets_its_steps(cx: &mut gpui::TestAppContext) {
    let (input, area, cx) = open(cx, "100", true);
    cx.update(|window, cx| input.update(cx, |s, cx| s.select_all(window, cx)));
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    cx.update(|window, cx| area.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    cx.simulate_input("47");
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-z"], &input, cx), ["4", "", ""]);
    // Enter writes it back too.
    cx.simulate_input("5");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z"], &input, cx), ["5"]);
}

/// GPUI blurs a box when its window is deactivated, where Avalonia keeps the focus: a number box keeps its steps then.
#[gpui::test]
fn a_number_box_keeps_its_steps_when_its_window_is_deactivated(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", true);
    cx.simulate_input("12");
    cx.run_until_parked();
    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-z"], &input, cx), ["1", "", ""]);
}

/// An IME composition's text is not the box's until it is committed: the steps before it stay, and the committed text
/// undoes to the text before the composition.
#[gpui::test]
fn an_ime_composition_takes_one_step_when_committed(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", false);
    cx.simulate_input("ab");
    cx.run_until_parked();
    for marked in ["k", "ka"] {
        cx.update(|window, cx| input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, marked, None, window, cx)));
        cx.run_until_parked();
    }
    cx.update(|window, cx| input.update(cx, |s, cx| s.replace_text_in_range(None, "\u{304B}", window, cx)));
    cx.run_until_parked();
    assert_eq!(text(&input, cx), "ab\u{304B}");
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-z", "secondary-z"], &input, cx), ["ab", "a", "", ""]);
}

/// An IME composition that replaced a selection and was cancelled (the preedit set to empty) leaves the box without
/// the selection and sends no `Change`. That is no text set from code: the steps before it stay, and Ctrl+Z brings
/// back what the composition replaced (#1303).
#[gpui::test]
fn a_cancelled_ime_composition_keeps_the_steps(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", false);
    cx.simulate_input("abc");
    cx.run_until_parked();
    cx.update(|_, cx| input.update(cx, |s, cx| s.set_selected_range(1..3, cx)));
    cx.run_until_parked();
    for marked in ["k", ""] {
        cx.update(|window, cx| input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, marked, None, window, cx)));
        cx.run_until_parked();
    }
    assert_eq!(text(&input, cx), "a");
    assert!(cx.update(|_, cx| text_undo::can_undo(&input, cx)));
    assert_eq!(press(&["secondary-z"; 5], &input, cx), ["abc", "ab", "a", "", ""]);
}

/// A text area takes the same steps, with Enter taking one before the line break it types.
#[gpui::test]
fn a_text_area_undoes_in_the_same_steps(cx: &mut gpui::TestAppContext) {
    let (_, area, cx) = open(cx, "", false);
    cx.update(|window, cx| area.update(cx, |s, cx| s.focus(window, cx)));
    cx.simulate_input("ab");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("c");
    cx.run_until_parked();
    let mut steps = Vec::new();
    let undo = keys("secondary-z", cx);
    for _ in 0..5 {
        cx.simulate_keystrokes(&undo);
        cx.run_until_parked();
        steps.push(area.read_with(cx, |s, _| s.value().to_string()));
    }
    assert_eq!(steps, ["ab\n", "ab", "a", "", ""]);
}

/// Outside macOS, Shift+Delete cuts the selection to the clipboard (gpui-kit#4896) and undoes in the exact same steps
/// as Ctrl+X (not Delete).
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn shift_delete_cuts_and_undoes_like_ctrl_x(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", false);
    cx.simulate_input("abcdef");
    cx.run_until_parked();
    cx.update(|_, cx| input.update(cx, |s, cx| s.set_selected_range(2..5, cx)));
    cx.simulate_keystrokes("shift-delete");
    cx.run_until_parked();
    assert_eq!(text(&input, cx), "abf");
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("cde"));
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-y"], &input, cx), ["abcdef", "abcde", "abcdef"]);
}

/// Outside macOS, Ctrl+Insert copies and Shift+Insert pastes (gpui-kit#4889), taking a single paste undo step.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_insert_and_shift_insert_copy_paste_with_undo(cx: &mut gpui::TestAppContext) {
    let (input, _, cx) = open(cx, "", false);
    cx.simulate_input("ab");
    cx.run_until_parked();
    cx.update(|_, cx| input.update(cx, |s, cx| s.set_selected_range(0..2, cx)));
    cx.simulate_keystrokes("ctrl-insert");
    cx.run_until_parked();
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("ab"));

    cx.update(|_, cx| input.update(cx, |s, cx| s.set_selected_range(2..2, cx)));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("xyz".into()));
    cx.simulate_keystrokes("shift-insert");
    cx.run_until_parked();
    assert_eq!(text(&input, cx), "abxyz");
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-y"], &input, cx), ["ab", "a", "ab"]);
}

/// Leaving a box with an in-progress IME composition commits the preedit (gpui-kit#4823): a regular box keeps the
/// committed composition as one undo step after its earlier steps, while a number box clears its undo stack on blur.
#[gpui::test]
fn ime_composition_committed_on_blur_keeps_clean_undo_steps(cx: &mut gpui::TestAppContext) {
    let (input, area, cx) = open(cx, "", false);
    cx.simulate_input("ab");
    cx.run_until_parked();
    cx.update(|window, cx| input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "ni", None, window, cx)));
    cx.run_until_parked();
    assert!(input.read_with(cx, |s, _| s.is_composing()));

    cx.update(|window, cx| area.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    assert!(!input.read_with(cx, |s, _| s.is_composing()));
    assert_eq!(text(&input, cx), "abni");

    cx.update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    assert_eq!(press(&["secondary-z", "secondary-z", "secondary-z", "secondary-z"], &input, cx), ["ab", "a", "", ""]);

    let (number, area, cx) = open(cx, "", true);
    cx.simulate_input("1");
    cx.run_until_parked();
    cx.update(|window, cx| number.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "2", None, window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| area.update(cx, |s, cx| s.focus(window, cx)));
    cx.run_until_parked();
    assert!(!number.read_with(cx, |s, _| s.is_composing()));
    assert_eq!(text(&number, cx), "12");
    assert!(!cx.update(|_, cx| text_undo::can_undo(&number, cx)));
}
