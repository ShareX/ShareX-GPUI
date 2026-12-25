//! Ctrl+Z and Ctrl+Y in text boxes and text areas, in the steps Avalonia's `TextBox` takes (#1299).
//!
//! GPUI Kit's inputs keep their own undo history, which merges a run of typing into one step and keeps every step. The
//! reference's `TextBox` keeps at most ten snapshots of its text, taken at set places (`stack`): the text before
//! every edit (so typing undoes a character at a time), around Backspace and Delete, before Space and Paste, and it
//! starts again whenever the text is set from code. So the kit's history is left unused: every `InputState` and `TextareaState`
//! gets an `UndoStack` when it is created, fed from what happens to the box, and the undo keys run that instead.
//!
//! - The keys: Ctrl+Z undoes, Ctrl+Y and Ctrl+Shift+Z redo (Cmd on macOS), bound in the kit's `Input` key context
//!   after the kit's own bindings, so they win where the kit's would have run, and nowhere else.
//! - What a change was: a keystroke interceptor sees Backspace, Delete, Space, Enter (in a text area), Paste and Cut
//!   before the box does, takes the snapshot Avalonia takes before them, and tells the box's `Change` what it was. A
//!   change with no such key (typing, the text menu, code that edits through the kit) is read from what it did to the
//!   text (`stack::infer`).
//! - Text set from code: [`SetText::set_text`] sets it and clears the snapshots, as `TextMutationKind.ExternalReplacement`
//!   does, even when the text stays the same. Text set with the kit's `set_value`, which sends no `Change`, is found
//!   from the box's notification showing text that no `Change` explains, and clears them too; the same text set that
//!   way can't be told from a caret move, so it keeps them (#1303).
//! - An IME composition: its text is not the box's yet, and the kit sends no `Change` for it. One cancelled after it
//!   replaced a selection leaves the box without that selection and sends no `Change` either; the text it leaves is
//!   kept as an edit (as a `Change` would be), not as text set from code, so the snapshots before it stay (#1303).
//! - Number boxes: a `NumericUpDown` writes its text back to its `TextBox` when it is left and on Enter, which clears
//!   the snapshots even when the text stays the same. A box marked with [`number_box`] does the same.

mod stack;

use gpui::component::input::{InputContent, InputEvent, InputState, TextareaState};
use gpui::{AnyWindowHandle, App, Context, Entity, EntityId, FocusHandle, Focusable as _, Global, KeyBinding, KeystrokeEvent, Subscription, WeakEntity, Window};
use stack::{Inferred, Snapshot, UndoStack};
use std::collections::{HashMap, HashSet};

gpui::actions!(sharex_text_undo, [Undo, Redo]);

/// The key context of GPUI Kit's `Input` and `Textarea`.
const INPUT_CONTEXT: &str = "Input";

/// Makes every text box and text area undo in the reference's steps, once. Call it after `gpui::init`, so these key
/// bindings come after the kit's.
pub(crate) fn init(cx: &mut App) {
    if cx.has_global::<Boxes>() {
        return;
    }
    cx.set_global(Boxes::default());
    // The first binding of each is the key the macOS Edit menu shows and AppKit gives it (#1521): Redo's is
    // Cmd+Shift+Z there, as in every Mac app; Ctrl+Y elsewhere, as in the reference.
    let [undo, first_redo, other_redo] = if secondary(cx) == "cmd" { ["cmd-z", "cmd-shift-z", "cmd-y"] } else { ["ctrl-z", "ctrl-y", "ctrl-shift-z"] };
    cx.bind_keys([
        KeyBinding::new(undo, Undo, Some(INPUT_CONTEXT)),
        KeyBinding::new(first_redo, Redo, Some(INPUT_CONTEXT)),
        KeyBinding::new(other_redo, Redo, Some(INPUT_CONTEXT)),
    ]);
    cx.on_action(|_: &Undo, cx| step(false, cx));
    cx.on_action(|_: &Redo, cx| step(true, cx));
    let interceptor = cx.intercept_keystrokes(intercept);
    cx.set_global(Interceptor(interceptor));
    cx.observe_new(|s: &mut InputState, window, cx| register(s, window, cx)).detach();
    cx.observe_new(|s: &mut TextareaState, window, cx| register(s, window, cx)).detach();
}

/// The modifier the undo keys take, as GPUI names it in a keystroke: Cmd on macOS, Ctrl elsewhere. (A key binding
/// can't say `secondary`: GPUI parses that only with an operating system given.)
pub fn secondary(cx: &App) -> &'static str {
    if cx.platform_info().is_mac() { "cmd" } else { "ctrl" }
}

/// Marks `state` as the text box of a number box (`NumericUpDown`): leaving it and Enter in it clear its undo steps.
/// It may be marked in the update that creates it, before GPUI tells `register` about it.
pub fn number_box(state: &Entity<InputState>, cx: &mut App) {
    let id = state.entity_id();
    let Some(boxes) = entries(cx) else { return };
    match boxes.entries.get_mut(&id) {
        Some(entry) => entry.number_box = true,
        None => {
            boxes.marked.insert(id);
        }
    }
}

/// Sets a text box's or text area's text from code, as Avalonia's `TextBox.Text` setter does: the kit's `set_value`
/// (no `Change`, the caret at the end of a single line), and the box's undo steps start again from the new text even
/// when it is the text the box already had (`CoerceText` with `TextMutationKind.ExternalReplacement`). Use it instead
/// of `set_value` for text set from code.
pub trait SetText {
    fn set_text(&self, text: impl Into<InputContent>, window: &mut Window, cx: &mut App);

    /// [`set_text`](Self::set_text) only when the box doesn't already show `text`, as a box re-shows its committed
    /// value without adding an undo step for nothing.
    fn set_text_if_changed(&self, text: impl AsRef<str> + Into<InputContent>, window: &mut Window, cx: &mut App);
}

macro_rules! set_text {
    ($state:ty) => {
        impl SetText for Entity<$state> {
            fn set_text(&self, text: impl Into<InputContent>, window: &mut Window, cx: &mut App) {
                self.update(cx, |s, cx| s.set_value(text, window, cx));
                restart(self.entity_id(), cx);
            }

            fn set_text_if_changed(&self, text: impl AsRef<str> + Into<InputContent>, window: &mut Window, cx: &mut App) {
                if self.read(cx).value() != text.as_ref() {
                    self.set_text(text, window, cx);
                }
            }
        }
    };
}
set_text!(InputState);
set_text!(TextareaState);

/// Whether `state` has anything to undo (`TextBox.CanUndo`), for tests.
pub fn can_undo(state: &Entity<InputState>, cx: &App) -> bool {
    cx.try_global::<Boxes>().and_then(|b| b.entries.get(&state.entity_id())).is_some_and(|e| e.stack.can_undo())
}

/// The keystroke interceptor, kept for the app's life.
struct Interceptor(#[allow(dead_code)] Subscription);

impl Global for Interceptor {}

/// Every box's undo steps, by the id of its state.
#[derive(Default)]
struct Boxes {
    entries: HashMap<EntityId, Entry>,
    /// The box that had the focus when the last keystroke came, which an undo key acts on.
    target: Option<EntityId>,
    /// Whether a keystroke is being dispatched: an undo step without one is the Edit menu's.
    in_keystroke: bool,
    /// Number boxes marked before they were registered.
    marked: HashSet<EntityId>,
}

impl Global for Boxes {}

fn entries(cx: &mut App) -> Option<&mut Boxes> {
    cx.has_global::<Boxes>().then(|| cx.global_mut::<Boxes>())
}

struct Entry {
    stack: UndoStack,
    /// The box as the stack last saw it.
    last: Snapshot,
    window: AnyWindowHandle,
    focus: FocusHandle,
    state: BoxRef,
    number_box: bool,
    /// What the keystroke being handled is, for the change it makes.
    key: Option<Key>,
    /// The text an undo or redo set, whose `Change` is no edit.
    expect: Option<String>,
    /// An IME composition was seen since the stack last saw the box's text, so text that no `Change` explains is
    /// where it ended (cancelled after it replaced a selection), not text set from code.
    composed: bool,
}

/// A keystroke that changes how the change it makes is kept.
#[derive(Clone, Copy, Debug)]
enum Key {
    /// Space, or Enter in a text area, after the snapshot they take: the text they type.
    Typed,
    Pasted,
    Cut,
    /// Backspace or Delete, after the snapshot they take.
    Deleted,
}

/// A box's state, either kind.
#[derive(Clone)]
enum BoxRef {
    Input(WeakEntity<InputState>),
    Textarea(WeakEntity<TextareaState>),
}

/// What the stack needs of a box.
struct BoxNow {
    now: Snapshot,
    editable: bool,
    multi_line: bool,
    /// An IME composition is going on: its text is not the box's yet, and the kit sends no `Change` for it.
    composing: bool,
}

impl BoxRef {
    fn read(&self, cx: &App) -> Option<BoxNow> {
        match self {
            BoxRef::Input(s) => s.upgrade().map(|s| s.read(cx).box_now()),
            BoxRef::Textarea(s) => s.upgrade().map(|s| s.read(cx).box_now()),
        }
    }

    /// Shows `to`, as `UndoRedoState`'s setter does: the text (with a `Change`, as Avalonia raises `TextChanged`), the
    /// caret, no selection.
    fn show(&self, to: Snapshot, window: &mut Window, cx: &mut App) {
        match self {
            BoxRef::Input(s) => {
                if let Some(s) = s.upgrade() {
                    s.update(cx, |s, cx| s.show_snapshot(to, window, cx));
                }
            }
            BoxRef::Textarea(s) => {
                if let Some(s) = s.upgrade() {
                    s.update(cx, |s, cx| s.show_snapshot(to, window, cx));
                }
            }
        }
    }
}

/// The two kinds of box.
trait UndoBox: Sized + 'static + gpui::EventEmitter<InputEvent> {
    fn box_now(&self) -> BoxNow;
    fn caret(&self) -> usize;
    fn composing(&self) -> bool;
    fn text_is(&self, text: &str) -> bool;
    fn focus(&self, cx: &App) -> FocusHandle;
    fn reference(this: WeakEntity<Self>) -> BoxRef;
    fn show_snapshot(&mut self, to: Snapshot, window: &mut Window, cx: &mut Context<Self>);
}

macro_rules! undo_box {
    ($state:ty, $variant:ident) => {
        impl UndoBox for $state {
            fn box_now(&self) -> BoxNow {
                BoxNow { now: Snapshot::new(self.text().to_string(), self.cursor()), editable: self.is_editable(), multi_line: self.is_multi_line(), composing: self.is_composing() }
            }

            fn caret(&self) -> usize {
                self.cursor()
            }

            fn composing(&self) -> bool {
                self.is_composing()
            }

            /// Compared chunk by chunk, with no copy: this runs on every notification (a caret blink too).
            fn text_is(&self, text: &str) -> bool {
                let rope = self.text();
                if rope.len() != text.len() {
                    return false;
                }
                let mut rest = text.as_bytes();
                for chunk in rope.chunks() {
                    let Some((head, tail)) = rest.split_at_checked(chunk.len()) else { return false };
                    if head != chunk.as_bytes() {
                        return false;
                    }
                    rest = tail;
                }
                rest.is_empty()
            }

            fn focus(&self, cx: &App) -> FocusHandle {
                self.focus_handle(cx)
            }

            fn reference(this: WeakEntity<Self>) -> BoxRef {
                BoxRef::$variant(this)
            }

            fn show_snapshot(&mut self, to: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
                self.replace_all(to.text, window, cx);
                self.set_selected_range(to.caret..to.caret, cx);
            }
        }
    };
}
undo_box!(InputState, Input);
undo_box!(TextareaState, Textarea);

/// Gives a new box its undo steps, starting from the text it was created with (set from code).
fn register<S: UndoBox>(s: &mut S, window: Option<&mut Window>, cx: &mut Context<S>) {
    let Some(window) = window else { return };
    if !cx.has_global::<Boxes>() {
        return;
    }
    let id = cx.entity_id();
    let BoxNow { now, .. } = s.box_now();
    let (focus, state) = (s.focus(cx), S::reference(cx.weak_entity()));
    let boxes = cx.global_mut::<Boxes>();
    let entry = Entry {
        stack: UndoStack::with_text(now.clone()),
        last: now,
        window: window.window_handle(),
        focus,
        state,
        number_box: boxes.marked.remove(&id),
        key: None,
        expect: None,
        composed: false,
    };
    boxes.entries.insert(id, entry);
    cx.on_release(move |_, cx| {
        if let Some(boxes) = entries(cx) {
            boxes.entries.remove(&id);
            boxes.marked.remove(&id);
            if boxes.target == Some(id) {
                boxes.target = None;
            }
        }
    })
    .detach();
    cx.subscribe_self(move |s: &mut S, e: &InputEvent, cx| match e {
        InputEvent::Change => changed(id, s.box_now().now, cx),
        InputEvent::Blur => left(id, cx),
        _ => {}
    })
    .detach();
    cx.observe_self(move |s: &mut S, cx| observed(id, s, cx)).detach();
}

/// The box changed its text through the kit (typing, a key, the text menu, code editing through it, an undo).
fn changed(id: EntityId, now: Snapshot, cx: &mut App) {
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    entry.composed = false;
    if entry.expect.as_deref() == Some(now.text.as_str()) {
        entry.expect = None;
        entry.last = now;
        return;
    }
    if entry.last.text == now.text {
        entry.stack.caret_moved(&now);
        entry.last = now;
        return;
    }
    let before = std::mem::replace(&mut entry.last, now.clone());
    let stack = &mut entry.stack;
    let key = entry.key.take();
    let key = key.unwrap_or_else(|| match stack::infer(&before.text, &now.text) {
        Inferred::Typed => Key::Typed,
        Inferred::Pasted => Key::Pasted,
        Inferred::Cut => Key::Cut,
    });
    match key {
        Key::Typed => stack.typed(&before, &now),
        Key::Pasted => {
            stack.before_key(&before);
            stack.typed(&before, &now);
        }
        Key::Cut => {
            stack.before_key(&before);
            stack.edited(&before, &now);
        }
        Key::Deleted => stack.deleted(&before, &now),
    }
}

/// The box notified (an edit, the caret, a blink, text set from code): its caret, and text that no `Change` explains,
/// which a check after the change's events finds still unexplained.
fn observed<S: UndoBox>(id: EntityId, s: &S, cx: &mut App) {
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    if s.composing() {
        entry.composed = true;
        return;
    }
    if s.text_is(&entry.last.text) {
        entry.composed = false;
        let caret = s.caret();
        if caret != entry.last.caret {
            entry.last.caret = caret;
            let now = entry.last.clone();
            entry.stack.caret_moved(&now);
        }
        return;
    }
    cx.defer(move |cx| sync(id, cx));
}

/// Takes text that no `Change` explained since the stack last saw the box.
fn sync(id: EntityId, cx: &mut App) {
    let Some(state) = cx.try_global::<Boxes>().and_then(|b| b.entries.get(&id)).map(|e| e.state.clone()) else { return };
    let Some(BoxNow { now, composing: false, .. }) = state.read(cx) else { return };
    catch_up(id, now, cx);
}

/// The box shows `now`, which no `Change` explained: where an IME composition ended, kept as the edit a `Change` would
/// have been, or else text set from code, which starts the snapshots again from it.
fn catch_up(id: EntityId, now: Snapshot, cx: &mut App) {
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    if entry.last.text == now.text || entry.expect.as_deref() == Some(now.text.as_str()) {
        return;
    }
    if entry.composed {
        changed(id, now, cx);
        return;
    }
    entry.stack.set_from_code(&entry.last.text, &now);
    entry.last = now;
}

/// Text set from code with [`SetText`], or a number box's text written back (`NumericUpDown.CommitInput`, on Enter
/// and when it is left, after whatever else the box does then): the snapshots start again, from the text as it is
/// then, even when it is the same.
fn restart(id: EntityId, cx: &mut App) {
    let Some(state) = cx.try_global::<Boxes>().and_then(|b| b.entries.get(&id)).map(|e| e.state.clone()) else { return };
    let Some(BoxNow { now, .. }) = state.read(cx) else { return };
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    entry.stack.set_from_code(&entry.last.text, &now);
    entry.last = now;
    entry.expect = None;
    entry.composed = false;
}

/// The box lost the focus. GPUI also blurs it when its window is deactivated, where Avalonia keeps the focus and
/// `NumericUpDown` writes nothing back: a box that still has the focus then is left as it is.
fn left(id: EntityId, cx: &mut App) {
    let Some((window, focus)) = cx.try_global::<Boxes>().and_then(|b| b.entries.get(&id)).filter(|e| e.number_box).map(|e| (e.window, e.focus.clone())) else { return };
    cx.defer(move |cx| {
        if !window.update(cx, |_, window, _| focus.is_focused(window)).unwrap_or(false) {
            restart(id, cx);
        }
    });
}

/// Before GPUI dispatches a keystroke: which box it goes to, and the snapshot Avalonia's `OnKeyDown` takes for it.
fn intercept(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let Some(boxes) = entries(cx) else { return };
    boxes.target = None;
    boxes.in_keystroke = true;
    // Run once the keystroke's dispatch has ended.
    cx.defer(|cx| {
        if let Some(boxes) = entries(cx) {
            boxes.in_keystroke = false;
        }
    });
    let Some(boxes) = entries(cx) else { return };
    let Some((id, state)) = boxes.entries.iter().find(|(_, e)| e.window == handle && e.focus.is_focused(window)).map(|(id, e)| (*id, e.state.clone())) else { return };
    boxes.target = Some(id);
    let Some(BoxNow { now, editable, multi_line, composing: false }) = state.read(cx) else { return };
    let keystroke = &event.keystroke;
    let secondary = keystroke.modifiers.secondary(cx);
    let mac = cx.platform_info().is_mac();
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    entry.key = None;
    entry.expect = None;
    catch_up(id, now.clone(), cx);
    let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
    entry.stack.caret_moved(&now);
    entry.last = now.clone();
    if !editable {
        return;
    }
    let plain = !secondary && !keystroke.modifiers.alt;
    entry.key = match keystroke.key.as_str() {
        // Windows/Linux: Shift+Delete cuts the selection (gpui-kit#4896), matching Ctrl+X rather than Delete.
        "delete" if !mac && keystroke.modifiers == gpui::Modifiers::shift() => Some(Key::Cut),
        "backspace" | "delete" => {
            entry.stack.before_key(&now);
            Some(Key::Deleted)
        }
        "space" => {
            entry.stack.before_key(&now);
            Some(Key::Typed)
        }
        "enter" if multi_line => {
            entry.stack.before_key(&now);
            Some(Key::Typed)
        }
        "v" if secondary && !keystroke.modifiers.alt => Some(Key::Pasted),
        // Windows/Linux: Shift+Insert pastes from the clipboard (gpui-kit#4889), matching Ctrl+V.
        "insert" if !mac && keystroke.modifiers == gpui::Modifiers::shift() => Some(Key::Pasted),
        "x" if secondary && !keystroke.modifiers.alt => Some(Key::Cut),
        _ => None,
    };
    if keystroke.key == "enter" && plain && entry.number_box && !multi_line {
        cx.defer(move |cx| restart(id, cx));
    }
}

/// The registered box that has the focus in `window`.
fn focused_box(window: &Window, cx: &App) -> Option<(EntityId, BoxRef)> {
    let handle = window.window_handle();
    cx.try_global::<Boxes>()?.entries.iter().find(|(_, e)| e.window == handle && e.focus.is_focused(window)).map(|(id, e)| (*id, e.state.clone()))
}

/// Ctrl+Z (`redo` false) or Ctrl+Y in the box the keystroke went to. A box that can't be edited leaves the key to the
/// kit and the window, as before.
fn step(redo: bool, cx: &mut App) {
    // The Edit menu's item, with a save or open panel as the key window: the panel's text field undoes (#1521).
    if crate::sys::native::undo_in_system_panel(redo) {
        return;
    }
    let has_menu_bar = crate::sys::native::HAS_APP_MENU_BAR;
    let active = cx.active_window();
    // The Edit menu's item comes without a keystroke: it goes to the box that has the focus in the key window when it
    // runs, whichever box last got a key, and the read-only check is that box's too.
    if has_menu_bar && !cx.try_global::<Boxes>().is_some_and(|b| b.in_keystroke) {
        if let Some(window) = active {
            cx.defer(move |cx| step_in(window, redo, cx));
        }
        return;
    }
    // The box the keystroke went to. With a menu bar, a key the system gives the menu may come while another window
    // is the key window: the step needs the box in the key window. Elsewhere the window may not be reported active
    // (posted input, an X11 window manager without FocusIn), so the box's own window is enough.
    let Some((entry_window, state)) = cx
        .try_global::<Boxes>()
        .and_then(|b| b.target.and_then(|id| b.entries.get(&id)))
        .filter(|e| !has_menu_bar || Some(e.window) == active)
        .map(|e| (e.window, e.state.clone()))
    else {
        cx.propagate();
        return;
    };
    if !state.read(cx).is_some_and(|b| b.editable && !b.composing) {
        cx.propagate();
        return;
    }
    // The window is being dispatched to, so it can't be updated until the dispatch ends.
    cx.defer(move |cx| step_in(entry_window, redo, cx));
}

/// The undo step in the box that has the focus in `window`, when it can be edited.
fn step_in(window: AnyWindowHandle, redo: bool, cx: &mut App) {
    let _ = window.update(cx, |_, window, cx| {
        let Some((id, state)) = focused_box(window, cx) else { return };
        let Some(BoxNow { now, editable: true, composing: false, .. }) = state.read(cx) else { return };
        catch_up(id, now.clone(), cx);
        let Some(entry) = entries(cx).and_then(|b| b.entries.get_mut(&id)) else { return };
        let to = if redo { entry.stack.redo() } else { entry.stack.undo(&now) };
        let Some(to) = to else { return };
        entry.expect = Some(to.text.clone());
        state.show(to, window, cx);
    });
}
