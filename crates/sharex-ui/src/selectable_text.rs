//! Text that lays out like a wrapped `TextBlock` and can be selected with the mouse and copied: Avalonia 12.1.6's
//! `SelectableTextBlock`, with ShareX's style for it (`ControlStyles.axaml`).
//!
//! - The text is drawn as the plain label it replaces (the same `TextLayout`), so lines break where they did and the
//!   height is the same. The selection is a highlight over it: `SelectionBrush` `ShareX.Brush.Accent.Start` behind
//!   the selected text and `SelectionForegroundBrush` `ShareX.Brush.Accent.Foreground` for it. There is no caret.
//! - A left press puts an empty selection where it lands (`TextLayout.HitTestPoint`: the nearest character boundary
//!   on the line under the pointer; above the text the first line, below it the last). Shift+press extends the
//!   selection from its start, by words after a double click. Dragging moves its end, by words after a double click.
//!   A double click selects the word (`StringUtils`), a triple click all of the text.
//! - The right button keeps a selection when it is released inside it and otherwise moves the empty selection there,
//!   then opens the context flyout (`SelectableTextBlockContextFlyout`): Copy, with the copy gesture, enabled while
//!   something is selected. There is no Select all item.
//! - It is focusable and a tab stop (`FocusableProperty` true), with Fluent's focus adorner after keyboard
//!   navigation. While it has the focus, Ctrl+C and Ctrl+Insert copy (⌘C on macOS) and Ctrl+A selects all. The
//!   keyboard does not move or extend the selection. When the focus leaves, the selection goes, unless the flyout is
//!   open.
//! - The pointer is an I-beam over it.
//!
//! Screen readers see a `Label` node with the text as its value, as the message box text had before it was
//! selectable.

use crate::{
    focus,
    line_text::{LineText, LineTextLayout},
    hsla,
    flyout::{FlyoutEntry, FlyoutMenu},
    Theme,
};
use gpui::{
    div, point, prelude::FluentBuilder, px, App, AppContext, ClipboardItem, Bounds, Context, CursorStyle, Div, DispatchPhase, Entity, MouseDownEvent, WeakEntity, FocusHandle, HighlightStyle,
    InteractiveElement, KeyDownEvent, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
};
use std::{ops::Range, rc::Rc};

/// Avalonia's `IsBreakChar`: the characters that end a line.
fn is_break_char(c: char) -> bool {
    matches!(c, '\n' | '\u{B}' | '\u{C}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_eol(c: char) -> bool {
    c == '\r' || c == '\n'
}

/// The general categories `IsStartOfWord` and `IsEndOfWord` count as a word's first character: letters with case,
/// numbers, and dash, initial and open punctuation, currency and math symbols. Rust's standard library has no general
/// category, so the punctuation and symbols are listed: exact for Latin-1, the common ones beyond it.
fn word_category(c: char) -> bool {
    (c.is_alphabetic() && (c.is_lowercase() || c.is_uppercase()))
        || c.is_numeric()
        || matches!(c,
            // Dash punctuation.
            '-' | '\u{58A}' | '\u{5BE}' | '\u{2010}'..='\u{2015}' | '\u{2E3A}' | '\u{2E3B}' | '\u{301C}' | '\u{FE58}' | '\u{FE63}' | '\u{FF0D}'
            // Initial punctuation.
            | '\u{AB}' | '\u{2018}' | '\u{201B}' | '\u{201C}' | '\u{201F}' | '\u{2039}'
            // Open punctuation.
            | '(' | '[' | '{' | '\u{201A}' | '\u{201E}' | '\u{2045}' | '\u{207D}' | '\u{208D}' | '\u{2329}'
            | '\u{3008}' | '\u{300A}' | '\u{300C}' | '\u{300E}' | '\u{3010}' | '\u{FF08}' | '\u{FF3B}' | '\u{FF5B}'
            // Currency symbols.
            | '$' | '\u{A2}'..='\u{A5}' | '\u{20A0}'..='\u{20C0}' | '\u{FF04}'
            // Math symbols.
            | '+' | '<' | '=' | '>' | '|' | '~' | '\u{AC}' | '\u{B1}' | '\u{D7}' | '\u{F7}' | '\u{2190}'..='\u{2194}' | '\u{2200}'..='\u{22FF}')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Unknown,
    Whitespace,
    AlphaNumeric,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() {
        CharClass::AlphaNumeric
    } else {
        CharClass::Unknown
    }
}

fn line_begin(text: &[char], mut pos: usize) -> usize {
    while pos > 0 && !is_eol(text[pos - 1]) {
        pos -= 1;
    }
    pos
}

fn line_end(text: &[char], mut cursor: usize) -> usize {
    while cursor < text.len() && !is_eol(text[cursor]) {
        cursor += 1;
    }
    cursor
}

/// `StringUtils.IsStartOfWord`.
pub fn is_start_of_word(text: &[char], index: usize) -> bool {
    let Some(&c) = text.get(index) else { return false };
    if index > 0 {
        let previous = text[index - 1];
        if !previous.is_whitespace() {
            return false;
        }
        if is_break_char(previous) {
            return true;
        }
    }
    word_category(c)
}

/// `StringUtils.IsEndOfWord`.
pub fn is_end_of_word(text: &[char], index: usize) -> bool {
    let Some(&c) = text.get(index) else { return true };
    if !c.is_whitespace() {
        return false;
    }
    if index > 0 {
        match text.get(index + 1) {
            Some(&next) if is_break_char(next) => return true,
            Some(_) => {}
            None => return true,
        }
    }
    !word_category(c)
}

/// `StringUtils.PreviousWord`: the start of the word, punctuation or whitespace before `cursor` (and of the word before
/// that whitespace), or the end of the previous line from the start of a line.
pub fn previous_word(text: &[char], cursor: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let cursor = cursor.min(text.len());
    let lf = line_begin(text, cursor) as isize - 1;
    let cr = if lf > 0 && text[lf as usize] == '\n' && text[lf as usize - 1] == '\r' { lf - 1 } else { lf };
    if cursor as isize - 1 == lf {
        return cr.max(0) as usize;
    }
    let begin = (lf + 1) as usize;
    let mut i = cursor;
    let mut class = char_class(text[cursor - 1]);
    while i > begin && char_class(text[i - 1]) == class {
        i -= 1;
    }
    if class == CharClass::Whitespace && i > begin {
        class = char_class(text[i - 1]);
        while i > begin && char_class(text[i - 1]) == class {
            i -= 1;
        }
    }
    i
}

/// `StringUtils.NextWord`: past any whitespace, then to the end of the word or punctuation after `cursor`, or the
/// start of the next line from the end of a line.
pub fn next_word(text: &[char], cursor: usize) -> usize {
    let cr = line_end(text, cursor);
    if cursor >= text.len() {
        return cursor;
    }
    let lf = if cr < text.len() && text[cr] == '\r' && cr + 1 < text.len() && text[cr + 1] == '\n' { cr + 1 } else { cr };
    if cursor == cr || cursor == lf {
        return if lf < text.len() { lf + 1 } else { cursor };
    }
    let mut i = cursor;
    while i < cr && text[i].is_whitespace() {
        i += 1;
    }
    if i >= cr {
        return i;
    }
    let class = char_class(text[i]);
    while i < cr && char_class(text[i]) == class {
        i += 1;
    }
    i
}

/// The selection, in characters: `SelectionStart`, `SelectionEnd` (either way round) and the start of the word a
/// double click selected, which Shift+press and dragging then extend by words (`_wordSelectionStart`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
    word_start: Option<usize>,
}

impl Selection {
    /// The selected characters, start first.
    pub fn range(&self) -> Range<usize> {
        self.start.min(self.end)..self.start.max(self.end)
    }

    /// A left press at character `index`, the `clicks`th in a row (`OnPointerPressed`).
    pub fn press(&mut self, text: &[char], index: usize, clicks: usize, shift: bool) {
        let index = index.min(text.len());
        match clicks {
            1 if shift => match self.word_start {
                Some(word_start) => {
                    let previous = previous_word(text, index);
                    if index > word_start {
                        self.end = next_word(text, index);
                    }
                    if index < word_start || previous == word_start {
                        self.start = previous;
                    }
                }
                None => {
                    let old = self.start;
                    self.start = old.min(index);
                    self.end = old.max(index);
                }
            },
            1 => {
                self.start = index;
                self.end = index;
                self.word_start = None;
            }
            2 => {
                if !is_start_of_word(text, index) {
                    self.start = previous_word(text, index);
                }
                self.word_start = Some(self.start);
                if !is_end_of_word(text, index) {
                    self.end = next_word(text, index);
                }
            }
            3 => {
                self.word_start = None;
                self.select_all(text.len());
            }
            _ => {}
        }
        self.coerce(text.len());
    }

    /// The pointer moved to character `index` with the left button held (`OnPointerMoved`).
    pub fn drag(&mut self, text: &[char], index: usize) {
        let index = index.min(text.len());
        match self.word_start {
            Some(word_start) => {
                if index <= word_start {
                    self.start = previous_word(text, index);
                }
                if index >= word_start {
                    self.start = word_start;
                    self.end = next_word(text, index);
                }
            }
            None => self.end = index,
        }
        self.coerce(text.len());
    }

    /// The right button released at character `index` (`OnPointerReleased`): a selection holding it stays, otherwise
    /// the empty selection moves there.
    pub fn right_release(&mut self, len: usize, index: usize) {
        let index = index.min(len);
        let range = self.range();
        let inside = !range.is_empty() && range.start <= index && index <= range.end;
        if !inside {
            self.start = index;
            self.end = index;
        }
    }

    pub fn select_all(&mut self, len: usize) {
        self.start = 0;
        self.end = len;
    }

    /// `ClearSelection`: the selection collapses to its start.
    pub fn clear(&mut self) {
        self.end = self.start;
    }

    /// `OnLostFocus`: the selection goes, unless the context flyout took the focus.
    pub fn focus_lost(&mut self, menu_open: bool) {
        if !menu_open {
            self.clear();
        }
    }

    /// Keeps the selection inside a text of `len` characters (`CoerceCaretIndex`).
    pub fn coerce(&mut self, len: usize) {
        self.start = self.start.min(len);
        self.end = self.end.min(len);
        self.word_start = self.word_start.map(|w| w.min(len));
    }

    /// `CanCopy`: something is selected.
    pub fn can_copy(&self, len: usize) -> bool {
        let range = self.range();
        !range.is_empty() && len > 0 && range.end <= len
    }

    /// `SelectedText`, or `None` when nothing is selected.
    pub fn selected(&self, text: &[char]) -> Option<String> {
        self.can_copy(text.len()).then(|| text[self.range()].iter().collect())
    }
}

/// A key the text takes while it has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCommand {
    Copy,
    SelectAll,
}

/// What a key press does (`PlatformHotkeyConfiguration`): Copy is the command key with C, or Ctrl+Insert; Select all
/// the command key with A. The command key is Ctrl, or ⌘ on macOS. A gesture matches only its exact modifiers.
pub fn key_command(key: &str, m: &Modifiers, mac: bool) -> Option<KeyCommand> {
    let only = |control: bool, platform: bool| m.control == control && m.platform == platform && !m.alt && !m.shift && !m.function;
    let command = if mac { only(false, true) } else { only(true, false) };
    match key {
        "c" if command => Some(KeyCommand::Copy),
        "insert" if only(true, false) => Some(KeyCommand::Copy),
        "a" if command => Some(KeyCommand::SelectAll),
        _ => None,
    }
}

/// The Copy item's input gesture (`TextBox.CopyGesture`, the first Copy gesture).
pub fn copy_gesture(mac: bool) -> &'static str {
    if mac { "\u{2318}C" } else { "Ctrl+C" }
}

/// The context flyout's items: Copy (`StringTextFlyoutCopyText`, in the language of the app's Edit menu), enabled
/// while something is selected. Each is its header and whether it is enabled.
pub fn menu_items(can_copy: bool) -> [(&'static str, bool); 1] {
    [(crate::text_menu::Command::Copy.label(), can_copy)]
}

fn char_to_byte(text: &str, index: usize) -> usize {
    text.char_indices().nth(index).map_or(text.len(), |(b, _)| b)
}

fn byte_to_char(text: &str, byte: usize) -> usize {
    text.char_indices().take_while(|(b, _)| *b < byte).count()
}

/// The state of one selectable text, kept across frames under its id.
struct SelectableTextState {
    focus: FocusHandle,
    text: SharedString,
    chars: Vec<char>,
    selection: Selection,
    /// The left button went down on the text and has not come up yet.
    dragging: bool,
    /// The right button went down on the text.
    right_pressed: bool,
    /// The left press was a single click without Shift, so its release may run the text's click action.
    plain_click: bool,
    /// The open context flyout and where it opened.
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    /// The text had the focus when it was last drawn.
    had_focus: bool,
}

impl SelectableTextState {
    fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        Self {
            focus,
            text: SharedString::default(),
            chars: Vec::new(),
            selection: Selection::default(),
            dragging: false,
            right_pressed: false,
            plain_click: false,
            menu: None,
            had_focus: false,
        }
    }

    fn set_text(&mut self, text: &SharedString) {
        if &self.text != text {
            self.text = text.clone();
            self.chars = text.chars().collect();
            self.selection.coerce(self.chars.len());
        }
    }

    /// Whether the text has the focus now, checked as it is drawn. GPUI's blur event is not used: it also comes when
    /// the window is deactivated, where Avalonia keeps the focus and the selection.
    fn focus_now(&mut self, focused: bool) {
        if std::mem::replace(&mut self.had_focus, focused) && !focused {
            self.dragging = false;
            self.selection.focus_lost(self.menu.is_some());
        }
    }

    fn index(&self, byte: usize) -> usize {
        byte_to_char(&self.text, byte)
    }

    fn byte_range(&self) -> Range<usize> {
        let range = self.selection.range();
        char_to_byte(&self.text, range.start)..char_to_byte(&self.text, range.end)
    }

    fn selected_text(&self) -> Option<String> {
        self.selection.selected(&self.chars)
    }
}

/// `Copy`: the selected text of `state` to the clipboard, when there is some.
fn copy(state: &gpui::Entity<SelectableTextState>, cx: &mut App) {
    if let Some(text) = state.read(cx).selected_text() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

/// The context flyout's menu. `SelectableTextBlockContextFlyout` is a Fluent `MenuFlyout`, not a ShareX `ContextMenu`,
/// so it has the presenter's frame (#537).
fn context_flyout(
    id: SharedString,
    source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> FlyoutMenu {
    FlyoutMenu::menu_flyout(id, source, on_close)
}

/// Opens the context flyout at `position` (`SelectableTextBlockContextFlyout`, its top-left at the pointer as the C#
/// one opens): Copy with its gesture, enabled while something is selected. It takes the keyboard as the C# flyout does,
/// with Copy highlighted when it is enabled, and gives the focus back when it closes.
fn open_menu(state: &Entity<SelectableTextState>, id: &SharedString, position: Point<Pixels>, mac: bool, cx: &mut App) {
    let can_copy = {
        let s = state.read(cx);
        s.selection.can_copy(s.chars.len())
    };
    let (copy_state, close_state) = (state.downgrade(), state.downgrade());
    let menu = cx.new(|_| {
        let menu = context_flyout(
            SharedString::from(format!("{id}-menu")),
            move |_| {
                menu_items(can_copy)
                    .into_iter()
                    .map(|(label, enabled)| {
                        let copy_state = copy_state.clone();
                        FlyoutEntry::item(label, "", move |cx| {
                            if let Some(state) = copy_state.upgrade() {
                                copy(&state, cx);
                            }
                        })
                        .enabled(enabled)
                        .gesture(copy_gesture(mac))
                    })
                    .collect()
            },
            move |_, cx| close_menu(&close_state, cx),
        );
        if can_copy { menu.focused(0) } else { menu }
    });
    state.update(cx, |s, cx| {
        s.menu = Some((position, menu));
        cx.notify();
    });
}

fn close_menu(state: &WeakEntity<SelectableTextState>, cx: &mut App) {
    let _ = state.update(cx, |s, cx| {
        if s.menu.take().is_some() {
            cx.notify();
        }
    });
}

/// A selection rectangle rounded outward to whole pixels, as `RenderTextLayout` fills it (`PixelRect.FromRect(rect, 1)`):
/// left, top, right and bottom.
pub fn outward(left: f32, top: f32, right: f32, bottom: f32) -> (f32, f32, f32, f32) {
    (left.floor(), top.floor(), right.ceil(), bottom.ceil())
}

/// The rectangles the selected bytes `range` cover (`TextLayout.HitTestTextRange`): one per row they touch, from the
/// first selected character to the end of the last, `height` tall from the row's top. A row's line break is not drawn.
fn selection_rects(layout: &LineTextLayout, range: Range<usize>, height: f32) -> Vec<Bounds<Pixels>> {
    layout
        .with(|bounds, line_height, lines| {
            let mut rects = Vec::new();
            let mut top = bounds.top();
            let mut line_start = 0;
            for line in lines {
                let unwrapped = &line.unwrapped_layout;
                let mut rows = vec![0];
                rows.extend(line.wrap_boundaries.iter().map(|b| unwrapped.runs[b.run_ix].glyphs[b.glyph_ix].index));
                // Each row's glyphs as they are painted: byte index and x.
                let glyphs: Vec<(usize, f32)> =
                    unwrapped.runs.iter().flat_map(|run| run.glyphs.iter()).map(|g| (g.index, f32::from(g.position.x))).collect();
                let row_firsts: Vec<usize> = std::iter::once(0)
                    .chain(line.wrap_boundaries.iter().map(|b| {
                        unwrapped.runs[..b.run_ix].iter().map(|run| run.glyphs.len()).sum::<usize>() + b.glyph_ix
                    }))
                    .collect();
                // Right-to-left text's glyphs are in visual order, not byte order, and a row then holds bytes from
                // anywhere in the line: its glyphs decide what it highlights.
                let ordered = glyphs.windows(2).all(|w| w[0].0 <= w[1].0);
                for (r, &row_start) in rows.iter().enumerate() {
                    let bytes = row_bytes(ordered, &rows, r, line.len());
                    let start = range.start.max(line_start + bytes.start);
                    let end = range.end.min(line_start + bytes.end);
                    if start < end {
                        let y = top + px(crate::line_text::row_top(r, f32::from(line_height)));
                        let row_glyphs = &glyphs[row_firsts[r]..row_firsts.get(r + 1).copied().unwrap_or(glyphs.len())];
                        let row_end_x = glyphs.get(row_firsts.get(r + 1).copied().unwrap_or(usize::MAX)).map_or(f32::from(unwrapped.width), |g| g.1);
                        let x = |i: usize| f32::from(unwrapped.x_for_index(i));
                        let origin = if ordered { x(row_start) } else { row_glyphs.first().map_or(0.0, |g| g.1) };
                        let spans = if ordered {
                            vec![(x(start - line_start), x(end - line_start))]
                        } else {
                            visual_spans(row_glyphs, row_end_x, start - line_start..end - line_start)
                        };
                        for (left, right) in spans {
                            let left = f32::from(bounds.left()) + left - origin;
                            let right = f32::from(bounds.left()) + right - origin;
                            let (l, t, r, b) = outward(left, f32::from(y), right, f32::from(y) + height);
                            rects.push(Bounds::from_corners(point(px(l), px(t)), point(px(r), px(b))));
                        }
                    }
                }
                top += line.size(line_height).height;
                line_start += line.len() + 1;
            }
            rects
        })
        .unwrap_or_default()
}

/// The bytes of a line (`len` long) that row `r` may show, the rows starting at the bytes `rows`: its own when the
/// line's glyphs are in byte order, else any (right-to-left text, wrapped in visual order).
fn row_bytes(ordered: bool, rows: &[usize], r: usize, len: usize) -> Range<usize> {
    match ordered {
        true => rows[r]..rows.get(r + 1).copied().unwrap_or(len),
        false => 0..len,
    }
}

/// The x spans the selected bytes `range` cover in a row whose glyphs (byte index and x, in the order they are painted)
/// aren't in byte order, as right-to-left text's are: each character's glyphs reach to the next character's, the last
/// to `row_end_x`, and neighbouring selected characters make one span.
fn visual_spans(glyphs: &[(usize, f32)], row_end_x: f32, range: Range<usize>) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = Vec::new();
    let mut previous: Option<usize> = None;
    for (i, &(index, x)) in glyphs.iter().enumerate() {
        if previous == Some(index) {
            continue;
        }
        previous = Some(index);
        let next_x = glyphs[i + 1..].iter().find(|g| g.0 != index).map_or(row_end_x, |g| g.1).max(x);
        if !range.contains(&index) {
            continue;
        }
        match spans.last_mut() {
            Some(span) if (span.1 - x).abs() < 0.01 => span.1 = next_x,
            _ => spans.push((x, next_x)),
        }
    }
    spans
}

/// The byte index of the character boundary nearest to `position` (`TextLayout.HitTestPoint`): on the line under it,
/// the first line above the text and the last one below it.
fn index_at(layout: &LineTextLayout, position: Point<Pixels>) -> usize {
    layout
        .with(|bounds, line_height, lines| {
            let mut top = bounds.top();
            let mut start = 0;
            for (i, line) in lines.iter().enumerate() {
                let height = line.size(line_height).height;
                if position.y < top + height || i + 1 == lines.len() {
                    let y = (position.y - top).min(height - px(0.5)).max(px(0.0));
                    let index = match line.closest_index_for_position(point(position.x - bounds.left(), y), line_height) {
                        Ok(i) | Err(i) => i,
                    };
                    return start + index.min(line.len());
                }
                top += height;
                start += line.len() + 1;
            }
            0
        })
        .unwrap_or(0)
}

/// A `SelectableTextBlock` showing `text`, kept across frames under `id` (unique in its view). Style it as the label
/// it replaces (size, line height, weight, colour, flex); the text wraps as that label's did.
pub fn selectable_text(id: impl Into<SharedString>, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    build(id.into(), text.into(), None, false, window, cx)
}

/// A [`selectable_text`] whose lines are the line height apart without rounding it to device pixels, as Avalonia's
/// `TextLayout` places them ([`crate::line_text`]), and whose height is rounded up once. For a `TextBlock` with the
/// font's own line spacing (no `LineHeight`), such as the message box's text.
pub fn selectable_text_exact_lines(id: impl Into<SharedString>, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    build(id.into(), text.into(), None, true, window, cx)
}

/// A [`selectable_text_exact_lines`] that also runs `on_click` when a single left click is released on it without having
/// selected anything, so dragging over it still selects. For a value drawn as a link: the Metadata window's URLs (D041),
/// a `SelectableTextBlock` with the font's own line spacing.
pub fn selectable_link(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    build(id.into(), text.into(), Some(Rc::new(on_click)), true, window, cx)
}

/// Whether a left release runs the click action: the press was a plain single click and nothing is selected.
pub fn runs_click(plain_click: bool, selection: &Selection) -> bool {
    plain_click && selection.range().is_empty()
}

/// What a link does on a plain click.
type ClickAction = Rc<dyn Fn(&mut Window, &mut App)>;

fn build(id: SharedString, text: SharedString, on_click: Option<ClickAction>, exact: bool, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let state = window.use_keyed_state(SharedString::from(format!("{id}-selection")), cx, SelectableTextState::new);
    let focused = state.read(cx).focus.is_focused(window);
    state.update(cx, |s, _| {
        s.set_text(&text);
        s.focus_now(focused);
    });
    let p = Theme::get(cx).palette.clone();
    let mac = cx.platform_info().is_mac();
    let (focus, range, menu) = {
        let s = state.read(cx);
        (s.focus.clone(), s.byte_range(), s.menu.clone())
    };

    // The selected text in `SelectionForegroundBrush`; its background is painted under the text, below.
    let mut styled = LineText::new(text.clone()).exact(exact);
    if !range.is_empty() {
        let highlight = HighlightStyle { color: Some(hsla(p.accent_foreground)), ..Default::default() };
        styled = styled.with_highlights([(range.clone(), highlight)]);
    }
    let layout = styled.layout().clone();
    // `SelectionBrush` behind the selected text, painted before it (the text's layout is placed by then).
    let selection = (!range.is_empty()).then(|| {
        let (layout, brush) = (layout.clone(), hsla(p.accent_start));
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                // A row's rectangle is a TextBlock line tall, rounded outward to whole pixels: Segoe UI 13px's 17.3 to
                // 18, where `StyledText` rounds the line to the nearest (17).
                let style = window.text_style();
                let height = f32::from(style.line_height.to_pixels(style.font_size, window.rem_size()));
                let height = if exact { height } else { height.ceil() };
                for rect in selection_rects(&layout, range, height) {
                    window.paint_quad(gpui::fill(rect, brush));
                }
            },
        )
        .absolute()
        .size_0()
    });

    let press = (state.clone(), layout.clone());
    let right_press = state.clone();
    let right_release = (state.clone(), layout.clone());
    let keys = state.clone();
    div()
        .id(id.clone())
        .track_focus(&focus)
        .role(gpui::Role::Label)
        .aria_value(text)
        .cursor(CursorStyle::IBeam)
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            let (state, layout) = &press;
            let byte = index_at(layout, e.position);
            state.update(cx, |s, cx| {
                let index = s.index(byte);
                let chars = std::mem::take(&mut s.chars);
                s.selection.press(&chars, index, e.click_count, e.modifiers.shift);
                s.chars = chars;
                s.dragging = true;
                s.plain_click = e.click_count == 1 && !e.modifiers.shift;
                cx.notify();
            });
        })
        // A right press does not move the focus (Avalonia focuses on a left press only), so a selection elsewhere stays.
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            window.prevent_default();
            right_press.update(cx, |s, _| s.right_pressed = true);
        })
        .when_some(on_click, |d, on_click| {
            let state = state.clone();
            d.on_mouse_up(MouseButton::Left, move |_, window, cx| {
                let run = state.update(cx, |s, _| runs_click(std::mem::take(&mut s.plain_click), &s.selection));
                if run {
                    on_click(window, cx);
                }
            })
        })
        .on_mouse_up(MouseButton::Right, {
            let id = id.clone();
            move |e, _, cx| {
                let (state, layout) = &right_release;
                let byte = index_at(layout, e.position);
                let open = state.update(cx, |s, _| {
                    let pressed = std::mem::take(&mut s.right_pressed);
                    if pressed {
                        let index = s.index(byte);
                        s.selection.right_release(s.chars.len(), index);
                    }
                    pressed
                });
                if open {
                    open_menu(state, &id, e.position, mac, cx);
                }
            }
        })
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            match key_command(&e.keystroke.key, &e.keystroke.modifiers, mac) {
                Some(KeyCommand::Copy) => copy(&keys, cx),
                Some(KeyCommand::SelectAll) => keys.update(cx, |s, cx| {
                    s.selection.select_all(s.chars.len());
                    cx.notify();
                }),
                None => return,
            }
            cx.stop_propagation();
        })
        .children(selection)
        .child(styled)
        .child(focus::adorner_for(&focus, &p))
        // The pointer is captured to the text while the left button is held: a move anywhere in the window moves the
        // selection's end, and the release ends it. Registered every frame, so a release or a move that comes before
        // the next frame still counts. Any press first forgets an earlier press on this text (capture phase, before the
        // text's own press listeners), so a release over it after a press elsewhere neither opens a link nor the flyout.
        .child({
            let (state, layout) = (state.clone(), layout);
            gpui::canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let (pressed, moved, released) = (state.clone(), state.clone(), state);
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            pressed.update(cx, |s, _| {
                                s.plain_click = false;
                                s.right_pressed = false;
                                // A drag whose release never reached the window ends with the next left press.
                                if e.button == MouseButton::Left {
                                    s.dragging = false;
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble || !moved.read(cx).dragging {
                            return;
                        }
                        if e.pressed_button != Some(MouseButton::Left) {
                            // Released where no release reached the window.
                            moved.update(cx, |s, _| s.dragging = false);
                            return;
                        }
                        let byte = index_at(&layout, e.position);
                        moved.update(cx, |s, cx| {
                            let index = s.index(byte);
                            let before = s.selection;
                            let chars = std::mem::take(&mut s.chars);
                            s.selection.drag(&chars, index);
                            s.chars = chars;
                            if s.selection != before {
                                cx.notify();
                            }
                        });
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && released.read(cx).dragging {
                            released.update(cx, |s, _| s.dragging = false);
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        })
        .when_some(menu, |d, (position, menu)| {
            // A press of any button outside the flyout closes it and goes no further (a `MenuFlyout`'s light dismiss).
            let state = state.downgrade();
            d.child(crate::dismiss::window_layer(
                SharedString::from(format!("{id}-dismiss")),
                crate::dismiss::Kind::Popup,
                2,
                window.viewport_size(),
                move |_, cx| close_menu(&state, cx),
            ))
            .child(crate::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "שלום" painted right to left (ם, ו, ל, ש from the left): its first letter is the rightmost glyph, so selecting it
    /// highlights that glyph, and "ab שלום" selected from "b" to "ל" is two pieces.
    #[test]
    fn right_to_left_selection_covers_the_selected_glyphs() {
        let shalom = [(6, 0.0), (4, 13.88), (2, 19.24), (0, 30.26)];
        assert_eq!(visual_spans(&shalom, 45.95, 0..2), vec![(30.26, 45.95)]);
        assert_eq!(visual_spans(&shalom, 45.95, 0..4), vec![(19.24, 45.95)]);
        // A mark keeps its letter's span.
        assert_eq!(visual_spans(&[(2, 0.0), (0, 6.0), (0, 6.4)], 12.0, 0..1), vec![(6.0, 12.0)]);
        let mixed = [(0, 0.0), (1, 10.0), (2, 20.0), (9, 25.0), (7, 35.0), (5, 40.0), (3, 50.0)];
        assert_eq!(visual_spans(&mixed, 60.0, 1..7), vec![(10.0, 25.0), (40.0, 60.0)]);
        // Wrapped before byte 2, "שלום"'s first row shows ם and ו (bytes 6 and 4): Select All highlights both.
        let all = row_bytes(false, &[0, 2], 0, 8);
        assert_eq!(visual_spans(&shalom[..2], 19.24, all), vec![(0.0, 19.24)]);
        assert_eq!(row_bytes(true, &[0, 2], 0, 8), 0..2);
    }

    #[test]
    fn the_copy_flyout_is_a_menu_flyout() {
        assert!(context_flyout("text-menu".into(), |_| Vec::new(), |_, _| {}).is_menu_flyout());
    }

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn selected(text: &str, s: &Selection) -> String {
        chars(text)[s.range()].iter().collect()
    }

    #[test]
    fn words_end_where_avalonia_ends_them() {
        let t = chars("foo bar, baz");
        assert_eq!(next_word(&t, 0), 3);
        assert_eq!(next_word(&t, 3), 7);
        assert_eq!(next_word(&t, 7), 8);
        assert_eq!(previous_word(&t, 7), 4);
        assert_eq!(previous_word(&t, 4), 0);
        assert_eq!(previous_word(&t, 9), 7, "from whitespace it goes back over the punctuation before it, not the word");
        assert_eq!(next_word(&t, 12), 12);
        let lines = chars("ab\r\ncd");
        assert_eq!(next_word(&lines, 2), 4, "from a line's end to the next line's start");
        assert_eq!(previous_word(&lines, 4), 2, "from a line's start to the previous line's end");
    }

    #[test]
    fn word_starts_and_ends() {
        let t = chars("foo (bar) .x");
        assert!(is_start_of_word(&t, 0));
        assert!(!is_start_of_word(&t, 1));
        assert!(is_start_of_word(&t, 4), "open punctuation after a space starts a word");
        assert!(!is_start_of_word(&t, 10), "a full stop does not");
        assert!(is_end_of_word(&t, 3));
        assert!(!is_end_of_word(&t, 2));
        assert!(is_end_of_word(&t, 12));
    }

    #[test]
    fn a_click_puts_an_empty_selection_and_shift_extends_it_from_its_start() {
        let t = chars("C:\\Program Files\\ShareX");
        let mut s = Selection::default();
        s.press(&t, 3, 1, false);
        assert_eq!(s.range(), 3..3);
        s.press(&t, 10, 1, true);
        assert_eq!(s.range(), 3..10);
        s.press(&t, 1, 1, true);
        assert_eq!(s.range(), 1..3, "the old start is the new end");
    }

    #[test]
    fn a_drag_moves_the_end() {
        let t = chars("hello world");
        let mut s = Selection::default();
        s.press(&t, 8, 1, false);
        s.drag(&t, 2);
        assert_eq!(selected("hello world", &s), "llo wo");
        assert_eq!((s.start, s.end), (8, 2));
        s.drag(&t, 99);
        assert_eq!(s.range(), 8..11);
    }

    #[test]
    fn a_double_click_selects_the_word_and_a_drag_then_goes_by_words() {
        let text = "the failing path here";
        let t = chars(text);
        let mut s = Selection::default();
        s.press(&t, 6, 1, false);
        s.press(&t, 6, 2, false);
        assert_eq!(selected(text, &s), "failing");
        s.drag(&t, 14);
        assert_eq!(selected(text, &s), "failing path");
        s.drag(&t, 1);
        assert_eq!(selected(text, &s), "the failing path", "back before the word, only the start moves (OnPointerMoved)");
        let mut s = Selection::default();
        s.press(&t, 6, 1, false);
        s.press(&t, 6, 2, false);
        s.drag(&t, 1);
        assert_eq!(selected(text, &s), "the failing");
        // Shift+click after a double click extends by words too.
        let mut s = Selection::default();
        s.press(&t, 6, 1, false);
        s.press(&t, 6, 2, false);
        s.press(&t, 19, 1, true);
        assert_eq!(selected(text, &s), "failing path here");
    }

    #[test]
    fn a_double_click_on_a_word_start_keeps_the_start() {
        let text = "foo bar";
        let t = chars(text);
        let mut s = Selection::default();
        s.press(&t, 4, 1, false);
        s.press(&t, 4, 2, false);
        assert_eq!(selected(text, &s), "bar");
        let mut s = Selection::default();
        s.press(&t, 3, 1, false);
        s.press(&t, 3, 2, false);
        assert_eq!(selected(text, &s), "foo", "the space after a word selects the word before it");
    }

    #[test]
    fn a_triple_click_selects_everything_and_a_fourth_changes_nothing() {
        let t = chars("one two");
        let mut s = Selection::default();
        s.press(&t, 1, 1, false);
        s.press(&t, 1, 2, false);
        s.press(&t, 1, 3, false);
        assert_eq!(s.range(), 0..7);
        s.press(&t, 1, 4, false);
        assert_eq!(s.range(), 0..7);
    }

    #[test]
    fn the_right_button_keeps_a_selection_it_lands_in() {
        let mut s = Selection { start: 2, end: 6, word_start: None };
        s.right_release(10, 4);
        assert_eq!(s.range(), 2..6);
        s.right_release(10, 6);
        assert_eq!(s.range(), 2..6, "the selection's end counts as inside");
        s.right_release(10, 8);
        assert_eq!(s.range(), 8..8);
        s.right_release(10, 50);
        assert_eq!(s.range(), 10..10, "past the text it clamps to the end");
    }

    #[test]
    fn copy_takes_the_selected_text_and_needs_a_selection() {
        let t = chars("Größe: 12 KB");
        let mut s = Selection::default();
        assert_eq!(s.selected(&t), None);
        assert_eq!(menu_items(s.can_copy(t.len())), [("Copy", false)]);
        s.start = 7;
        s.end = 12;
        assert_eq!(s.selected(&t).as_deref(), Some("12 KB"));
        assert_eq!(menu_items(s.can_copy(t.len())), [("Copy", true)]);
        s.clear();
        assert_eq!(s.range(), 7..7, "clearing collapses to the start");
        assert_eq!(s.selected(&t), None);
    }

    #[test]
    fn losing_the_focus_clears_the_selection_unless_the_flyout_took_it() {
        let mut s = Selection { start: 2, end: 6, word_start: None };
        s.focus_lost(true);
        assert_eq!(s.range(), 2..6);
        s.focus_lost(false);
        assert_eq!(s.range(), 2..2);
    }

    #[test]
    fn a_shorter_text_clamps_the_selection() {
        let mut s = Selection { start: 3, end: 9, word_start: Some(3) };
        s.coerce(5);
        assert_eq!(s.range(), 3..5);
    }

    #[test]
    fn the_keys_are_the_platform_copy_and_select_all_gestures() {
        let ctrl = Modifiers { control: true, ..Default::default() };
        let cmd = Modifiers { platform: true, ..Default::default() };
        let ctrl_shift = Modifiers { control: true, shift: true, ..Default::default() };
        assert_eq!(key_command("c", &ctrl, false), Some(KeyCommand::Copy));
        assert_eq!(key_command("insert", &ctrl, false), Some(KeyCommand::Copy));
        assert_eq!(key_command("a", &ctrl, false), Some(KeyCommand::SelectAll));
        assert_eq!(key_command("c", &ctrl_shift, false), None, "a gesture needs its exact modifiers");
        assert_eq!(key_command("c", &cmd, false), None);
        assert_eq!(key_command("c", &cmd, true), Some(KeyCommand::Copy));
        assert_eq!(key_command("a", &ctrl, true), None);
        assert_eq!(key_command("insert", &ctrl, true), Some(KeyCommand::Copy));
        assert_eq!(key_command("left", &Modifiers { shift: true, ..Default::default() }, false), None, "the keyboard does not move the selection");
        assert_eq!(copy_gesture(false), "Ctrl+C");
    }

    #[test]
    fn a_link_opens_on_a_plain_click_only() {
        let t = chars("see https://getsharex.com");
        let mut s = Selection::default();
        s.press(&t, 6, 1, false);
        assert!(runs_click(true, &s));
        s.drag(&t, 12);
        assert!(!runs_click(true, &s), "a drag that selected something does not open it");
        assert!(!runs_click(false, &Selection::default()), "nor does a double click or Shift+click");
    }

    #[test]
    fn selection_rectangles_round_outward_to_whole_pixels() {
        assert_eq!(outward(250.4, 278.0, 310.2, 295.29), (250.0, 278.0, 311.0, 296.0));
        assert_eq!(outward(10.0, 17.29, 20.0, 34.58), (10.0, 17.0, 20.0, 35.0), "rows overlap by a pixel, as in Avalonia");
    }

    #[test]
    fn bytes_and_characters_convert_both_ways() {
        let text = "aé€b";
        assert_eq!(char_to_byte(text, 2), 3);
        assert_eq!(char_to_byte(text, 4), text.len());
        assert_eq!(byte_to_char(text, 3), 2);
        assert_eq!(byte_to_char(text, text.len()), 4);
    }
}
