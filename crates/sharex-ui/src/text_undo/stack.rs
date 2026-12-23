//! The undo steps of one text box, as Avalonia 12.2's `TextBox` keeps them (`UndoRedoHelper<UndoRedoState>` and the
//! `TextBox` code around it, `SnapshotUndoRedo`, `CoerceText`, `OnKeyDown`, `HandleTextInput`, `Undo`, `Redo`).
//!
//! The box keeps snapshots of its text and caret, at most [`UNDO_LIMIT`]. A snapshot is taken only where Avalonia
//! takes one, and only when the text differs from the snapshot the box is at:
//! - before every edit (`CoerceText`), of the text as it was: so typing undoes one character at a time. That also
//!   restarts the count of [`TYPING_RUN`] typed changes, which would otherwise take one every seventh;
//! - after the first edit when there was nothing to undo yet;
//! - before Space, Paste, Cut and Enter in a multi-line box, and before and after Backspace and Delete;
//! - before an undo (so the text as it is now can be redone);
//! - when the text is set from code: that clears the snapshots and starts again from the new text.

use std::collections::VecDeque;

/// `TextBox.UndoLimit`'s default (`UndoRedoHelper.DefaultUndoLimit`): the snapshots a box keeps.
pub const UNDO_LIMIT: usize = 10;

/// `_maxCharsBeforeUndoSnapshot`: typed changes take a snapshot every this many.
pub const TYPING_RUN: u32 = 7;

/// `UndoRedoState`: a box's text and caret (a UTF-8 byte offset). Two snapshots are the same when their text is.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub text: String,
    pub caret: usize,
}

impl Snapshot {
    pub fn new(text: impl Into<String>, caret: usize) -> Self {
        Snapshot { text: text.into(), caret }
    }
}

/// One box's undo steps. Each method is a place where Avalonia's `TextBox` touches its `UndoRedoHelper`.
#[derive(Clone, Debug)]
pub struct UndoStack {
    states: VecDeque<Snapshot>,
    /// The snapshot the box is at (`_currentNode`), an index into `states`.
    current: Option<usize>,
    /// `_selectedTextChangesMadeSinceLastUndoSnapshot`.
    typed_since_snapshot: u32,
    /// `_hasDoneSnapshotOnce`.
    snapshotted_once: bool,
    /// `_needsUndoRedoSnapshotAfterTextChange`: the next change of the text takes a snapshot of the text it leaves.
    snapshot_after_change: bool,
}

impl Default for UndoStack {
    fn default() -> Self {
        UndoStack::new()
    }
}

impl UndoStack {
    /// A box that has never had its text set: nothing to undo.
    pub fn new() -> Self {
        UndoStack { states: VecDeque::new(), current: None, typed_since_snapshot: 0, snapshotted_once: false, snapshot_after_change: false }
    }

    /// A box created with `now` as its text, which counts as text set from code.
    pub fn with_text(now: Snapshot) -> Self {
        let mut stack = UndoStack::new();
        stack.snapshot_after_change = true;
        stack.text_changed(&now);
        stack
    }

    /// `CanUndo`.
    pub fn can_undo(&self) -> bool {
        self.current.is_some_and(|i| i > 0)
    }

    /// `CanRedo`.
    pub fn can_redo(&self) -> bool {
        self.current.is_some_and(|i| i + 1 < self.states.len())
    }

    /// The caret moved while the text stayed `now.text` (`OnCaretIndexChanged`): the newest snapshot, when the box is at
    /// it and it holds this text, takes the caret.
    pub fn caret_moved(&mut self, now: &Snapshot) {
        if let Some(i) = self.current
            && i + 1 == self.states.len()
            && self.states[i].text == now.text
        {
            self.states[i].caret = now.caret;
        }
    }

    /// The text was set from code (`TextMutationKind.ExternalReplacement`): from `before` to `now`, which may be the same
    /// text (a `NumericUpDown` writes its text back when it is left or Enter is pressed). The snapshots are cleared;
    /// the new text is the first one, or, when the text didn't change, the next change takes the first two.
    pub fn set_from_code(&mut self, before: &str, now: &Snapshot) {
        self.clear();
        self.snapshot_after_change = true;
        if before != now.text {
            self.text_changed(now);
        }
    }

    /// `SnapshotUndoRedo()`, which Space, Paste, Cut, Enter in a multi-line box, Backspace and Delete take before they
    /// change anything, with the box as it is (`now`).
    pub fn before_key(&mut self, now: &Snapshot) {
        self.caret_moved(now);
        self.snapshot_if(true, now);
    }

    /// Text was typed or pasted (`HandleTextInput`): the text went from `before` to `now`.
    pub fn typed(&mut self, before: &Snapshot, now: &Snapshot) {
        self.caret_moved(before);
        self.typed_since_snapshot += 1;
        self.snapshot_if(false, before);
        self.edited_text(before, now);
        self.discard_redo();
    }

    /// Text was removed by Backspace or Delete, after [`UndoStack::before_key`]: a snapshot of what's left follows.
    pub fn deleted(&mut self, before: &Snapshot, now: &Snapshot) {
        self.caret_moved(before);
        self.edited_text(before, now);
        self.caret_moved(now);
        self.snapshot_if(true, now);
    }

    /// Text was removed some other way, Cut after [`UndoStack::before_key`] (`DeleteSelection`).
    pub fn edited(&mut self, before: &Snapshot, now: &Snapshot) {
        self.caret_moved(before);
        self.edited_text(before, now);
    }

    /// Ctrl+Z (`Undo`): the snapshot to show, when there is one before the box's. The box as it is (`now`) is kept
    /// first, so Ctrl+Y can come back to it.
    pub fn undo(&mut self, now: &Snapshot) -> Option<Snapshot> {
        if !self.can_undo() {
            return None;
        }
        self.caret_moved(now);
        self.snapshot_if(true, now);
        let i = self.current? - 1;
        self.current = Some(i);
        Some(self.states[i].clone())
    }

    /// Ctrl+Y or Ctrl+Shift+Z (`Redo`): the snapshot to show, when the box undid to one before it.
    pub fn redo(&mut self) -> Option<Snapshot> {
        if !self.can_redo() {
            return None;
        }
        let i = self.current? + 1;
        self.current = Some(i);
        Some(self.states[i].clone())
    }

    /// `SetTextFromEdit` (`CoerceText` with `TextMutationKind.Edit`, then `OnPropertyChanged`).
    fn edited_text(&mut self, before: &Snapshot, now: &Snapshot) {
        self.snapshot_if(true, before);
        if !self.can_undo() && before.text != now.text {
            self.snapshot_after_change = true;
        }
        if before.text != now.text {
            self.text_changed(now);
        }
    }

    /// `OnPropertyChanged` for `Text`.
    fn text_changed(&mut self, now: &Snapshot) {
        if self.snapshot_after_change {
            self.snapshot_after_change = false;
            self.snapshot_if(true, now);
        }
    }

    /// `SnapshotUndoRedo(ignoreChangeCount)`.
    fn snapshot_if(&mut self, ignore_change_count: bool, now: &Snapshot) {
        if ignore_change_count || !self.snapshotted_once || self.typed_since_snapshot >= TYPING_RUN {
            self.snapshot(now);
            self.typed_since_snapshot = 0;
            self.snapshotted_once = true;
        }
    }

    /// `UndoRedoHelper.Snapshot`.
    fn snapshot(&mut self, now: &Snapshot) {
        if self.current.is_some_and(|i| self.states[i].text == now.text) {
            return;
        }
        self.discard_redo();
        self.states.push_back(now.clone());
        if self.states.len() > UNDO_LIMIT {
            self.states.pop_front();
        }
        self.current = Some(self.states.len() - 1);
    }

    /// `UndoRedoHelper.DiscardRedo`.
    fn discard_redo(&mut self) {
        if let Some(i) = self.current {
            self.states.truncate(i + 1);
        }
    }

    /// `ClearUndoRedo`.
    fn clear(&mut self) {
        self.states.clear();
        self.current = None;
        self.typed_since_snapshot = 0;
        self.snapshotted_once = false;
    }
}

/// How a change from `before` to `after` that came with no key ShareX recognised looks, by what it did to the text:
/// one character typed (a space taking a snapshot first, as Space does), several pasted, or text cut.
pub fn infer(before: &str, after: &str) -> Inferred {
    let prefix = before.chars().zip(after.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum::<usize>();
    let (b, a) = (&before[prefix..], &after[prefix..]);
    let suffix = b.chars().rev().zip(a.chars().rev()).take_while(|(x, y)| x == y).map(|(x, _)| x.len_utf8()).sum::<usize>();
    let inserted = &a[..a.len() - suffix];
    match inserted.chars().count() {
        0 => Inferred::Cut,
        1 if inserted != " " => Inferred::Typed,
        _ => Inferred::Pasted,
    }
}

/// What [`infer`] makes of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inferred {
    /// [`UndoStack::typed`].
    Typed,
    /// [`UndoStack::before_key`], then [`UndoStack::typed`].
    Pasted,
    /// [`UndoStack::before_key`], then [`UndoStack::edited`].
    Cut,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box that runs the stack as Avalonia's `TextBox` would for keys: a caret at the end, no selection unless said.
    struct Box_ {
        text: String,
        stack: UndoStack,
    }

    impl Box_ {
        fn new(text: &str) -> Self {
            Box_ { text: text.into(), stack: UndoStack::with_text(snap(text)) }
        }

        fn now(&self) -> Snapshot {
            snap(&self.text)
        }

        fn type_str(&mut self, s: &str) {
            for c in s.chars() {
                let before = self.now();
                if c == ' ' {
                    self.stack.before_key(&before);
                }
                self.text.push(c);
                let now = self.now();
                self.stack.typed(&before, &now);
            }
        }

        fn backspace(&mut self) {
            let before = self.now();
            self.stack.before_key(&before);
            if self.text.pop().is_some() {
                let now = self.now();
                self.stack.deleted(&before, &now);
            }
        }

        /// Select all, then Backspace.
        fn clear_all(&mut self) {
            let before = self.now();
            self.stack.before_key(&before);
            if !self.text.is_empty() {
                self.text.clear();
                let now = self.now();
                self.stack.deleted(&before, &now);
            }
        }

        fn paste(&mut self, s: &str) {
            let before = self.now();
            self.stack.before_key(&before);
            self.text.push_str(s);
            let now = self.now();
            self.stack.typed(&before, &now);
        }

        fn set_from_code(&mut self, s: &str) {
            let before = std::mem::replace(&mut self.text, s.into());
            let now = self.now();
            self.stack.set_from_code(&before, &now);
        }

        fn undo(&mut self) -> bool {
            let now = self.now();
            match self.stack.undo(&now) {
                Some(s) => {
                    self.text = s.text;
                    true
                }
                None => false,
            }
        }

        fn redo(&mut self) -> bool {
            match self.stack.redo() {
                Some(s) => {
                    self.text = s.text;
                    true
                }
                None => false,
            }
        }

        /// The texts Ctrl+Z goes through until it does nothing, the text now first.
        fn undo_all(&mut self) -> Vec<String> {
            let mut seen = vec![self.text.clone()];
            while self.undo() {
                seen.push(self.text.clone());
            }
            seen
        }
    }

    fn snap(text: &str) -> Snapshot {
        Snapshot::new(text, text.len())
    }

    #[test]
    fn an_emptied_box_undoes_the_typing_then_back_to_its_old_text() {
        let mut b = Box_::new("100");
        b.clear_all();
        b.type_str("47");
        assert_eq!(b.undo_all(), ["47", "4", "", "100"]);
    }

    /// The number box was left while empty, which writes its text back (`NumericUpDown`'s `OnLostFocus`): its old text
    /// is gone from the steps.
    #[test]
    fn number_box_left_empty_then_typed_undoes_through_the_first_character() {
        let mut b = Box_::new("100");
        b.clear_all();
        b.set_from_code("");
        b.type_str("47");
        assert_eq!(b.undo_all(), ["47", "4", ""]);
    }

    #[test]
    fn a_new_empty_box_undoes_typing_one_character_at_a_time() {
        let mut b = Box_ { text: String::new(), stack: UndoStack::new() };
        b.type_str("abc");
        assert_eq!(b.undo_all(), ["abc", "ab", "a", ""]);
    }

    #[test]
    fn long_typing_keeps_the_last_ten_steps() {
        let mut b = Box_::new("");
        b.type_str("abcdefghijklmnopq");
        let seen = b.undo_all();
        assert_eq!(seen.len(), UNDO_LIMIT);
        assert_eq!(seen.first().map(String::as_str), Some("abcdefghijklmnopq"));
        assert_eq!(seen.last().map(String::as_str), Some("abcdefgh"));
    }

    #[test]
    fn backspace_and_delete_take_snapshots_on_both_sides() {
        let mut b = Box_::new("");
        b.type_str("abcd");
        b.backspace();
        b.backspace();
        assert_eq!(b.undo_all(), ["ab", "abc", "abcd", "abc", "ab", "a", ""]);
    }

    #[test]
    fn space_takes_a_snapshot_before_it() {
        let mut b = Box_::new("");
        b.type_str("ab cd");
        assert_eq!(b.undo_all(), ["ab cd", "ab c", "ab ", "ab", "a", ""]);
    }

    #[test]
    fn paste_takes_a_snapshot_before_it() {
        let mut b = Box_::new("");
        b.type_str("ab");
        b.paste("xyz");
        assert_eq!(b.undo_all(), ["abxyz", "ab", "a", ""]);
    }

    #[test]
    fn redo_comes_back_and_typing_drops_it() {
        let mut b = Box_::new("x");
        b.type_str("abc");
        assert!(b.undo());
        assert_eq!(b.text, "xab");
        assert!(b.redo());
        assert_eq!(b.text, "xabc");
        assert!(!b.redo());
        assert!(b.undo());
        b.type_str("z");
        assert!(!b.redo());
        assert_eq!(b.undo_all(), ["xabz", "xab", "xa", "x"]);
    }

    #[test]
    fn text_set_from_code_clears_the_steps() {
        let mut b = Box_::new("a");
        b.type_str(" b c");
        b.set_from_code("q");
        assert_eq!(b.undo_all(), ["q"]);
        // The same text written back clears them too.
        b.type_str(" r");
        b.set_from_code("q r");
        assert!(!b.undo());
    }

    /// What the hook does for an IME composition that replaced a selection and was cancelled (#1303): the text it
    /// leaves is an edit (as Cut is), not text set from code, so the steps before it stay.
    #[test]
    fn a_cancelled_composition_is_an_edit_not_text_set_from_code() {
        let mut b = Box_::new("");
        b.type_str("abc");
        let (before, now) = (b.now(), snap("a"));
        assert_eq!(infer(&before.text, &now.text), Inferred::Cut);
        b.stack.before_key(&before);
        b.stack.edited(&before, &now);
        b.text = now.text;
        assert_eq!(b.undo_all(), ["a", "abc", "ab", "a", ""]);
    }

    /// The same text set from code clears the steps as other text does (`CoerceText`), and the next change takes the
    /// text it leaves as the first step.
    #[test]
    fn the_same_text_set_from_code_clears_the_steps() {
        let mut b = Box_::new("");
        b.type_str("abc");
        b.set_from_code("abc");
        assert!(!b.stack.can_undo());
        b.type_str("d");
        assert_eq!(b.undo_all(), ["abcd", "abc"]);
    }

    #[test]
    fn keeps_at_most_ten_snapshots() {
        let mut b = Box_::new("");
        for _ in 0..15 {
            b.type_str(" ");
        }
        let seen = b.undo_all();
        assert_eq!(seen.len(), UNDO_LIMIT);
        assert_eq!(seen[0].len(), 15);
        assert_eq!(seen.last().unwrap().len(), 6);
    }

    #[test]
    fn undo_with_nothing_to_undo_does_nothing() {
        let mut b = Box_::new("abc");
        assert!(!b.undo());
        assert!(!b.redo());
        assert_eq!(b.text, "abc");
    }

    #[test]
    fn caret_follows_the_newest_snapshot_while_its_text_stays() {
        let mut stack = UndoStack::with_text(Snapshot::new("abc", 3));
        stack.caret_moved(&Snapshot::new("abc", 1));
        let before = Snapshot::new("abc", 1);
        stack.before_key(&before);
        stack.deleted(&before, &Snapshot::new("bc", 0));
        assert_eq!(stack.undo(&Snapshot::new("bc", 0)).map(|s| s.caret), Some(1));
    }

    #[test]
    fn infers_typing_pasting_and_cutting() {
        assert_eq!(infer("ab", "abc"), Inferred::Typed);
        assert_eq!(infer("ab", "a b"), Inferred::Pasted);
        assert_eq!(infer("ab", "abcd"), Inferred::Pasted);
        assert_eq!(infer("abcd", "ad"), Inferred::Cut);
        assert_eq!(infer("abc", "aXc"), Inferred::Typed);
        assert_eq!(infer("aa", "aaa"), Inferred::Typed);
        assert_eq!(infer("é", "éé"), Inferred::Typed);
    }
}
