//! How a cascading pop-up menu answers the keyboard and the pointer, measured on the C# app's navigation flyouts and
//! task menus (#443):
//!
//! - A menu opens with nothing highlighted and the keyboard on the menu itself. The first Down, Right or Page Down
//!   highlights the first item; Up, Left or Page Up the last one.
//! - Up and Down move the highlight and wrap around; Home and End go to the first and last item. Separators and
//!   disabled items are never highlighted by a key.
//! - Once an item is highlighted, Page Up and Page Down scroll the menu by a page and the highlight stays put.
//! - Right or Enter on an item with a submenu opens it at its first item; Left in a submenu closes it and goes back to
//!   the item it belongs to. A key a submenu has no answer for is answered by that item instead, so Right on a plain
//!   item of a submenu goes back to the submenu's first item.
//! - Enter on a plain item runs it; Escape closes one level, and on the top level the whole menu.
//! - Tab moves to the next item and shows the focus ring on it: within a submenu it wraps around; on the top level it
//!   goes from the last item to the menu itself (the item stays highlighted) and then to the first.
//! - The pointer and the keys share one highlight: pointing at an item highlights it and gives it the keyboard, so the
//!   keys carry on from there; leaving a plain item clears its highlight but the keyboard stays on it.
//!
//! Levels are numbered from 0 (the menu itself). The rows of a level come from a function of its path: the rows whose
//! submenus are open on the way down to it.

/// One row of a menu, as far as the keys and the pointer are concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Separator,
    Item { enabled: bool, submenu: bool },
}

/// The keys an open menu answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Escape,
    Tab,
    BackTab,
}

impl Key {
    /// The menu key for a GPUI key name (Shift turns Tab into Shift+Tab), or none for a key the menu doesn't answer.
    pub(crate) fn from_name(key: &str, shift: bool) -> Option<Key> {
        Some(match key {
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            "tab" if shift => Key::BackTab,
            "tab" => Key::Tab,
            _ => return None,
        })
    }
}

/// What a menu that has the keyboard does with a key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    /// The key isn't the menu's: it goes on to the window.
    Pass,
    /// The menu keeps the key from the window, and answers it if it is one of its keys.
    Keep(Option<Key>),
}

/// What a menu with the keyboard does with `key` (a GPUI key name) pressed with these modifiers. Keys pressed with Alt
/// go on to the window, so the system's Alt shortcuts (Alt+F4) and the window's access keys keep working while a menu
/// is open. Alt+Escape is the exception: the C# menu closes on it as on Escape (checked on Windows with a posted
/// `WM_SYSKEYDOWN`, #558). Every other key stays with the menu, as no key pressed in a C# menu reaches its window.
pub(crate) fn press(key: &str, alt: bool, shift: bool) -> Press {
    match key {
        "escape" => Press::Keep(Some(Key::Escape)),
        _ if alt => Press::Pass,
        _ => Press::Keep(Key::from_name(key, shift)),
    }
}

/// What the menu has to do after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing changed.
    Ignored,
    /// The highlight, the keyboard or the open submenus changed.
    Moved,
    /// Run item `index` of level `depth`, as a click on it does.
    Activate { depth: usize, index: usize },
    /// Scroll level `depth` by a page.
    Page { depth: usize, up: bool },
    /// Close the whole menu.
    Close,
}

impl Row {
    /// Whether the arrow keys and Tab can move the highlight onto this row.
    fn takeable(self) -> bool {
        matches!(self, Row::Item { enabled: true, .. })
    }

    fn has_submenu(self) -> bool {
        matches!(self, Row::Item { submenu: true, .. })
    }
}

/// Row `index` of `rows`, a separator when it is past the end.
fn row(rows: &[Row], index: usize) -> Row {
    rows.get(index).copied().unwrap_or(Row::Separator)
}

/// The state of one open level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Level {
    /// The highlighted row.
    selected: Option<usize>,
    /// Where the arrow keys carry on from while the keyboard is outside this level: the row last given the keyboard.
    resume: Option<usize>,
    /// The row whose submenu is open (the next level).
    open: Option<usize>,
}

/// Which rows of a menu are highlighted, which have the keyboard and the focus ring, and which submenus are open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Nav {
    /// One entry per open level, the menu itself first (the tests read its length).
    levels: Vec<Level>,
    /// The row with the keyboard as `(level, row)`, or none while the menu itself has it.
    focus: Option<(usize, usize)>,
    /// Whether the focused row shows the focus ring (it got the keyboard by Tab or Shift+Tab).
    ring: bool,
}

impl Default for Nav {
    /// A menu just opened: only the menu itself, nothing highlighted or open, the keyboard on the menu.
    fn default() -> Self {
        Self { levels: vec![Level::default()], focus: None, ring: false }
    }
}

/// The rows of the level a path leads to.
type Rows<'a> = &'a dyn Fn(&[usize]) -> Vec<Row>;

/// A direction the highlight moves in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

impl Move {
    fn of(key: Key) -> Option<Move> {
        Some(match key {
            Key::Up => Move::Up,
            Key::Down => Move::Down,
            Key::Left => Move::Left,
            Key::Right => Move::Right,
            Key::Home => Move::Home,
            Key::End => Move::End,
            Key::PageUp => Move::PageUp,
            Key::PageDown => Move::PageDown,
            _ => return None,
        })
    }
}

/// The row a move lands on in `rows`, starting from `start`, or none.
fn target(rows: &[Row], start: Option<usize>, dir: Move) -> Option<usize> {
    let n = rows.len();
    if n == 0 {
        return None;
    }

    /// The first takeable row of a walk.
    fn first(rows: &[Row], mut walk: impl Iterator<Item = usize>) -> Option<usize> {
        walk.find(|&i| row(rows, i).takeable())
    }
    let takeable = |i: usize| row(rows, i).takeable();
    let last = n - 1;
    match (dir, start) {
        (Move::PageDown, _) => takeable(0).then_some(0),
        (Move::PageUp, _) => takeable(last).then_some(last),
        // An end row that can't be taken, moved from itself, goes nowhere.
        (Move::Home, _) | (Move::Down | Move::Right, None) if !takeable(0) && start == Some(0) => None,
        (Move::Home, _) | (Move::Down | Move::Right, None) => first(rows, 0..n),
        (Move::End, _) | (Move::Up | Move::Left, None) if !takeable(last) && start == Some(last) => None,
        (Move::End, _) | (Move::Up | Move::Left, None) => first(rows, (0..n).rev()),
        (Move::Left | Move::Right, Some(_)) => None,
        // From past the end, Down starts at the top and Up at the bottom.
        (Move::Down, Some(s)) if s >= n => first(rows, 0..n),
        (Move::Up, Some(s)) if s >= n => first(rows, (0..n).rev()),
        // Wrapping around, back to the start row itself last.
        (Move::Down, Some(s)) => first(rows, (1..=n).map(|k| (s + k) % n)),
        (Move::Up, Some(s)) => first(rows, (1..=n).map(|k| (s + n - k) % n)),
    }
}

impl Nav {
    /// The highlighted row of level `depth`.
    pub(crate) fn selected(&self, depth: usize) -> Option<usize> {
        self.levels.get(depth).and_then(|l| l.selected)
    }

    /// The row of level `depth` whose submenu is open.
    pub(crate) fn open(&self, depth: usize) -> Option<usize> {
        self.levels.get(depth).and_then(|l| l.open)
    }

    /// The row of level `depth` that shows the focus ring (it got the keyboard by Tab).
    pub(crate) fn adorned(&self, depth: usize) -> Option<usize> {
        match self.focus {
            Some((d, r)) if d == depth && self.ring => Some(r),
            _ => None,
        }
    }

    /// The row with the keyboard, as its level and index, for scrolling it into view. None while the menu itself has it.
    pub(crate) fn focus(&self) -> Option<(usize, usize)> {
        self.focus
    }

    /// The path to level `depth`: the rows whose submenus are open on the way to it.
    pub(crate) fn path(&self, depth: usize) -> Vec<usize> {
        self.levels.iter().take(depth).map(|l| l.open.unwrap_or(0)).collect()
    }

    /// A press on a submenu row opens its submenu, with nothing in it highlighted. Returns whether anything changed.
    pub(crate) fn press_submenu(&mut self, depth: usize, index: usize, rows: Rows) -> bool {
        if depth >= self.levels.len() {
            return false;
        }
        let before = self.clone();
        self.open_submenu(depth, index, false, rows);
        *self != before
    }

    /// A screen reader collapsed submenu row `index` of level `depth`: its submenu closes if it is open. Returns whether
    /// anything changed.
    pub(crate) fn collapse_submenu(&mut self, depth: usize, index: usize) -> bool {
        if self.open(depth) != Some(index) {
            return false;
        }
        self.close_submenu(depth);
        true
    }

    /// The pointer moved onto row `index` of level `depth`: it is highlighted and takes the keyboard unless it was
    /// highlighted already, and its submenu opens, or the one open beside it closes. Returns whether anything changed.
    pub(crate) fn pointer_enter(&mut self, depth: usize, index: usize, rows: Rows) -> bool {
        if depth >= self.levels.len() {
            return false;
        }
        let before = self.clone();
        if self.levels[depth].selected != Some(index) {
            self.focus_row(depth, index, false);
        }
        // The rows leading to it highlight their submenus' rows again.
        for level in (0..depth).rev() {
            let Some(open) = self.levels[level].open else { break };
            if self.levels[level].selected != Some(open) {
                self.focus_row(level, open, false);
            }
        }
        if row(&self.rows_of(depth, rows), index).has_submenu() {
            self.open_submenu(depth, index, false, rows);
        } else if self.levels[depth].open.is_some() {
            self.close_submenu(depth);
        }
        *self != before
    }

    /// The pointer left row `index` of level `depth`: a plain item loses its highlight, a submenu item keeps it, and the
    /// keyboard stays where it is. Returns whether anything changed.
    pub(crate) fn pointer_leave(&mut self, depth: usize, index: usize, rows: Rows) -> bool {
        if self.selected(depth) != Some(index) || row(&self.rows_of(depth, rows), index).has_submenu() {
            return false;
        }
        self.levels[depth].selected = None;
        true
    }

    /// The menu opens with row `index` of its top level given the keyboard from code: highlighted, without the focus
    /// ring.
    pub(crate) fn focus_initial(&mut self, index: usize) {
        self.focus_row(0, index, false);
    }

    /// A key pressed while the menu has the keyboard.
    pub(crate) fn key(&mut self, key: Key, rows: Rows) -> Outcome {
        if matches!(key, Key::Tab | Key::BackTab) {
            return self.tab(key == Key::Tab, rows);
        }
        let Some((mut level, mut index)) = self.focus else {
            return match key {
                Key::Escape => Outcome::Close,
                Key::Enter => Outcome::Ignored,
                _ => match Move::of(key) {
                    Some(dir) if self.move_highlight(0, dir, rows) => Outcome::Moved,
                    _ => Outcome::Ignored,
                },
            };
        };
        // The focused row answers first; a key it passes on goes to the row whose submenu its level is.
        let mut changed = false;
        loop {
            if let Some(outcome) = self.answer(key, level, index, &mut changed, rows) {
                return outcome;
            }
            let parent = level.checked_sub(1).and_then(|p| Some((p, self.levels[p].open?)));
            match parent {
                Some((p, open)) => (level, index) = (p, open),
                None => return if changed { Outcome::Moved } else { Outcome::Ignored },
            }
        }
    }

    /// The rows of level `depth` (the deepest open level when it is past them), from the current state.
    fn rows_of(&self, depth: usize, rows: Rows) -> Vec<Row> {
        rows(&self.path(depth))
    }

    /// Row `index` of level `depth` takes the keyboard and the highlight; deeper levels lose theirs but stay open.
    fn focus_row(&mut self, depth: usize, index: usize, ring: bool) {
        self.focus = Some((depth, index));
        self.ring = ring;
        let level = &mut self.levels[depth];
        level.selected = Some(index);
        level.resume = Some(index);
        for deeper in &mut self.levels[depth + 1..] {
            deeper.selected = None;
        }
    }

    /// Closes the submenu open in level `depth`, and everything below it. A keyboard that was down there goes to the row
    /// whose submenu closed.
    fn close_submenu(&mut self, depth: usize) {
        let closed = self.levels[depth].open.take();
        self.levels.truncate(depth + 1);
        if let (Some((d, _)), Some(closed)) = (self.focus, closed)
            && d > depth
        {
            self.focus = Some((depth, closed));
            self.ring = false;
        }
    }

    /// Opens the submenu of row `index` in level `depth`, with its first takeable row highlighted when `first` is set.
    /// Returns false when the row has no submenu.
    fn open_submenu(&mut self, depth: usize, index: usize, first: bool, rows: Rows) -> bool {
        if !row(&self.rows_of(depth, rows), index).has_submenu() {
            return false;
        }
        if self.levels[depth].open != Some(index) {
            self.close_submenu(depth);
            self.levels[depth].open = Some(index);
            self.levels.push(Level::default());
            if self.levels[depth].selected != Some(index) {
                self.focus_row(depth, index, false);
            }
        }
        if first {
            self.move_highlight(depth + 1, Move::Home, rows);
        }
        true
    }

    /// Moves the highlight of level `depth`, from the focused row when it is in that level and from the level's resume
    /// row otherwise. Returns whether a row was found.
    fn move_highlight(&mut self, depth: usize, dir: Move, rows: Rows) -> bool {
        let start = match self.focus {
            Some((d, r)) if d == depth => Some(r),
            _ => self.levels[depth].resume,
        };
        match target(&self.rows_of(depth, rows), start, dir) {
            Some(t) => {
                self.focus_row(depth, t, false);
                true
            }
            None => false,
        }
    }

    /// Leaves the submenu that level `depth` (above 0) is, back to the row it belongs to.
    fn leave(&mut self, depth: usize) {
        let parent = depth - 1;
        if let Some(open) = self.levels[parent].open {
            self.close_submenu(parent);
            self.focus_row(parent, open, false);
        }
    }

    /// Tab (`forward`) or Shift+Tab: the next or previous takeable row of the focused level, with the focus ring.
    fn tab(&mut self, forward: bool, rows: Rows) -> Outcome {
        let (depth, from) = match self.focus {
            Some((d, r)) => (d, Some(r)),
            None => (0, None),
        };
        let level_rows = self.rows_of(depth, rows);
        let n = level_rows.len();
        let takeable = |i: &usize| level_rows[*i].takeable();
        let first = || (0..n).find(takeable);
        let last = || (0..n).rev().find(takeable);
        let mut found = match (forward, from) {
            (true, Some(r)) => (r.saturating_add(1).min(n)..n).find(takeable),
            (false, Some(r)) => (0..r.min(n)).rev().find(takeable),
            (true, None) => first(),
            (false, None) => last(),
        };
        // A submenu wraps around; the top level stops on the menu itself.
        if found.is_none() && depth > 0 {
            found = if forward { first() } else { last() };
        }
        match found {
            Some(t) => {
                self.focus_row(depth, t, true);
                Outcome::Moved
            }
            None if self.focus.is_none() => Outcome::Ignored,
            None => {
                self.focus = None;
                self.ring = false;
                Outcome::Moved
            }
        }
    }

    /// A highlight move answered by level `depth`, with the top level's open submenu following it. Returns whether it
    /// found a row.
    fn step(&mut self, depth: usize, dir: Move, rows: Rows) -> bool {
        let before = self.focus;
        if !self.move_highlight(depth, dir, rows) {
            return false;
        }
        if depth == 0
            && let Some((0, from)) = before
            && self.levels[0].open == Some(from)
            && let Some(now) = self.levels[0].selected.filter(|&now| now != from)
        {
            self.close_submenu(0);
            self.open_submenu(0, now, true, rows);
        }
        true
    }

    /// Row `index` of level `depth` answers `key`: an outcome, or none to pass it on to the row above.
    fn answer(&mut self, key: Key, depth: usize, index: usize, changed: &mut bool, rows: Rows) -> Option<Outcome> {
        let here = row(&self.rows_of(depth, rows), index);
        match key {
            Key::Left => {
                let below_unlit = self.levels.get(depth + 1).is_none_or(|l| l.selected.is_none());
                if self.levels[depth].open == Some(index) && below_unlit {
                    self.close_submenu(depth);
                    *changed = true;
                    None
                } else if depth > 0 {
                    self.leave(depth);
                    Some(Outcome::Moved)
                } else {
                    self.step(0, Move::Left, rows).then_some(Outcome::Moved)
                }
            }
            Key::Right | Key::Enter if here.has_submenu() => {
                self.open_submenu(depth, index, true, rows);
                Some(Outcome::Moved)
            }
            Key::Right => self.step(depth, Move::Right, rows).then_some(Outcome::Moved),
            Key::Enter => Some(Outcome::Activate { depth, index }),
            Key::Escape if depth == 0 => Some(Outcome::Close),
            Key::Escape => {
                self.leave(depth);
                Some(Outcome::Moved)
            }
            Key::PageUp | Key::PageDown => Some(Outcome::Page { depth, up: key == Key::PageUp }),
            Key::Up | Key::Down | Key::Home | Key::End => {
                let dir = Move::of(key)?;
                self.step(depth, dir, rows).then_some(Outcome::Moved)
            }
            // Answered before a row is asked.
            Key::Tab | Key::BackTab => Some(Outcome::Ignored),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::*;

    const ITEM: Row = Row::Item { enabled: true, submenu: false };
    const SUB: Row = Row::Item { enabled: true, submenu: true };
    const OFF: Row = Row::Item { enabled: false, submenu: false };
    const SEP: Row = Row::Separator;

    #[test]
    fn alt_keys_go_to_the_window_except_alt_escape() {
        // Alt+F4 and Alt with a letter (an access key) are the window's.
        assert_eq!(press("f4", true, false), Press::Pass);
        assert_eq!(press("c", true, false), Press::Pass);
        assert_eq!(press("down", true, false), Press::Pass);
        // Alt+Escape closes the menu, as Escape does; Shift doesn't change that.
        assert_eq!(press("escape", true, false), Press::Keep(Some(Key::Escape)));
        assert_eq!(press("escape", true, true), Press::Keep(Some(Key::Escape)));
        assert_eq!(press("escape", false, false), Press::Keep(Some(Key::Escape)));
        // Without Alt the menu keeps every key, and answers its own.
        assert_eq!(press("down", false, false), Press::Keep(Some(Key::Down)));
        assert_eq!(press("tab", false, true), Press::Keep(Some(Key::BackTab)));
        assert_eq!(press("c", false, false), Press::Keep(None));
    }

    /// The Capture flyout's shape: Fullscreen, Window >, Monitor >, three items, a separator, Show cursor and
    /// Screenshot delay >. Every submenu has three items.
    fn capture(path: &[usize]) -> Vec<Row> {
        match path {
            [] => vec![ITEM, SUB, SUB, ITEM, ITEM, ITEM, SEP, ITEM, SUB],
            [_] => vec![ITEM, ITEM, ITEM],
            _ => vec![],
        }
    }

    fn keys(nav: &mut Nav, rows: Rows, keys: &[Key]) -> Outcome {
        keys.iter().fold(Outcome::Ignored, |_, k| nav.key(*k, rows))
    }

    /// The highlighted row of every open level.
    fn shown(nav: &Nav) -> Vec<Option<usize>> {
        (0..nav.levels.len()).map(|d| nav.selected(d)).collect()
    }

    #[test]
    fn a_screen_reader_expands_and_collapses_a_submenu() {
        let mut nav = Nav::default();
        // Expand is a press: the submenu opens with nothing highlighted in it.
        assert!(nav.press_submenu(0, 2, &capture));
        assert_eq!(nav.open(0), Some(2));
        // Collapsing another row, or one that is not open, changes nothing.
        assert!(!nav.collapse_submenu(0, 1));
        assert!(!nav.collapse_submenu(1, 0));
        assert!(nav.collapse_submenu(0, 2));
        assert_eq!(nav.open(0), None);
        assert!(!nav.collapse_submenu(0, 2));
    }

    #[test]
    fn a_menu_opens_with_nothing_highlighted() {
        let nav = Nav::default();
        assert_eq!(shown(&nav), vec![None]);
        assert_eq!(nav.focus(), None);
    }

    #[test]
    fn a_menu_can_open_with_an_item_focused() {
        // The Quick task menu: Continue, a separator, two presets.
        let quick = |path: &[usize]| if path.is_empty() { vec![ITEM, SEP, ITEM, ITEM] } else { vec![] };
        let mut nav = Nav::default();
        nav.focus_initial(0);
        assert_eq!((shown(&nav), nav.focus(), nav.adorned(0)), (vec![Some(0)], Some((0, 0)), None));
        assert_eq!(nav.clone().key(Enter, &quick), Outcome::Activate { depth: 0, index: 0 });
        assert_eq!(nav.clone().key(Escape, &quick), Outcome::Close);
        nav.key(Down, &quick);
        assert_eq!(shown(&nav), vec![Some(2)]);
    }

    #[test]
    fn the_first_key_picks_an_end() {
        for (key, row) in [(Down, 0), (Right, 0), (PageDown, 0), (Home, 0), (Up, 8), (Left, 8), (PageUp, 8), (End, 8)] {
            let mut nav = Nav::default();
            assert_eq!(nav.key(key, &capture), Outcome::Moved, "{key:?}");
            assert_eq!(shown(&nav), vec![Some(row)], "{key:?}");
        }
    }

    #[test]
    fn up_and_down_wrap_and_skip_separators() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Down, Up]);
        assert_eq!(shown(&nav), vec![Some(8)]);
        nav.key(Down, &capture);
        assert_eq!(shown(&nav), vec![Some(0)]);
        keys(&mut nav, &capture, &[End, Up, Up]);
        // Past the separator at 6.
        assert_eq!(shown(&nav), vec![Some(5)]);
        nav.key(Down, &capture);
        assert_eq!(shown(&nav), vec![Some(7)]);
    }

    #[test]
    fn disabled_items_are_skipped_by_every_move() {
        let rows = |_: &[usize]| vec![OFF, ITEM, OFF, SEP, ITEM, OFF];
        let mut nav = Nav::default();
        nav.key(Down, &rows);
        assert_eq!(shown(&nav), vec![Some(1)]);
        nav.key(Down, &rows);
        assert_eq!(shown(&nav), vec![Some(4)]);
        nav.key(Down, &rows);
        assert_eq!(shown(&nav), vec![Some(1)]);
        nav.key(End, &rows);
        assert_eq!(shown(&nav), vec![Some(4)]);
        nav.key(Home, &rows);
        assert_eq!(shown(&nav), vec![Some(1)]);
        let mut nav = Nav::default();
        nav.key(Up, &rows);
        assert_eq!(shown(&nav), vec![Some(4)]);
    }

    #[test]
    fn a_menu_with_nothing_to_take_ignores_the_keys() {
        let rows = |_: &[usize]| vec![OFF, SEP, OFF];
        for key in [Down, Up, Home, End, PageDown, PageUp, Tab, BackTab, Enter, Right, Left] {
            let mut nav = Nav::default();
            assert_eq!(nav.key(key, &rows), Outcome::Ignored, "{key:?}");
            assert_eq!(shown(&nav), vec![None]);
        }
        assert_eq!(Nav::default().key(Escape, &rows), Outcome::Close);
    }

    #[test]
    fn page_keys_scroll_once_an_item_is_highlighted() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Down, Down]);
        assert_eq!(nav.key(PageDown, &capture), Outcome::Page { depth: 0, up: false });
        assert_eq!(nav.key(PageUp, &capture), Outcome::Page { depth: 0, up: true });
        assert_eq!(shown(&nav), vec![Some(1)]);
    }

    #[test]
    fn right_and_enter_open_a_submenu_at_its_first_item() {
        for key in [Right, Enter] {
            let mut nav = Nav::default();
            keys(&mut nav, &capture, &[Up]);
            assert_eq!(nav.key(key, &capture), Outcome::Moved);
            assert_eq!(nav.open(0), Some(8));
            assert_eq!(shown(&nav), vec![Some(8), Some(0)]);
            assert_eq!(nav.focus(), Some((1, 0)));
        }
    }

    #[test]
    fn left_closes_the_submenu_and_goes_back_to_its_item() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Up, Right, Down, Left]);
        assert_eq!(nav.open(0), None);
        assert_eq!(shown(&nav), vec![Some(8)]);
        assert_eq!(nav.focus(), Some((0, 8)));
        // Left on the top level does nothing.
        assert_eq!(nav.key(Left, &capture), Outcome::Ignored);
        assert_eq!(shown(&nav), vec![Some(8)]);
    }

    #[test]
    fn right_on_a_plain_item_does_nothing_on_the_top_level_and_restarts_a_submenu() {
        let mut nav = Nav::default();
        nav.key(Down, &capture);
        assert_eq!(nav.key(Right, &capture), Outcome::Ignored);
        keys(&mut nav, &capture, &[Up, Right, Down, Down]);
        assert_eq!(shown(&nav), vec![Some(8), Some(2)]);
        // The submenu does not take Right, so its item does: it opens (already open) and highlights the first row.
        assert_eq!(nav.key(Right, &capture), Outcome::Moved);
        assert_eq!(shown(&nav), vec![Some(8), Some(0)]);
    }

    #[test]
    fn keys_move_within_the_submenu_that_has_the_focus() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Up, Right, Up]);
        assert_eq!(shown(&nav), vec![Some(8), Some(2)]);
        keys(&mut nav, &capture, &[Down]);
        assert_eq!(shown(&nav), vec![Some(8), Some(0)]);
        keys(&mut nav, &capture, &[End]);
        assert_eq!(shown(&nav), vec![Some(8), Some(2)]);
        assert_eq!(nav.key(PageDown, &capture), Outcome::Page { depth: 1, up: false });
    }

    #[test]
    fn escape_closes_one_level_at_a_time() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Up, Right]);
        assert_eq!(nav.key(Escape, &capture), Outcome::Moved);
        assert_eq!(nav.open(0), None);
        assert_eq!(shown(&nav), vec![Some(8)]);
        assert_eq!(nav.key(Escape, &capture), Outcome::Close);
    }

    #[test]
    fn enter_runs_a_plain_item_and_nothing_without_a_highlight() {
        let mut nav = Nav::default();
        assert_eq!(nav.key(Enter, &capture), Outcome::Ignored);
        keys(&mut nav, &capture, &[Down]);
        assert_eq!(nav.key(Enter, &capture), Outcome::Activate { depth: 0, index: 0 });
        keys(&mut nav, &capture, &[Up, Right, Down]);
        assert_eq!(nav.key(Enter, &capture), Outcome::Activate { depth: 1, index: 1 });
    }

    #[test]
    fn tab_wraps_in_a_submenu_and_stops_on_the_menu_at_the_top_level() {
        let mut nav = Nav::default();
        nav.key(Tab, &capture);
        assert_eq!((shown(&nav), nav.adorned(0)), (vec![Some(0)], Some(0)));
        // Arrow keys move without the adorner.
        nav.key(Down, &capture);
        assert_eq!((shown(&nav), nav.adorned(0)), (vec![Some(1)], None));
        // From the last row the focus goes to the menu, and the last row stays highlighted.
        keys(&mut nav, &capture, &[End, Tab]);
        assert_eq!((shown(&nav), nav.focus(), nav.adorned(0)), (vec![Some(8)], None, None));
        assert_eq!(nav.key(Enter, &capture), Outcome::Ignored);
        nav.key(Tab, &capture);
        assert_eq!((shown(&nav), nav.adorned(0)), (vec![Some(0)], Some(0)));
        // Down from the menu goes on from the last highlight.
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[End, Tab, Down]);
        assert_eq!(shown(&nav), vec![Some(0)]);
        // In a submenu Tab wraps around.
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Up, Right, Tab, Tab, Tab]);
        assert_eq!((shown(&nav), nav.adorned(1)), (vec![Some(8), Some(0)], Some(0)));
        keys(&mut nav, &capture, &[BackTab]);
        assert_eq!((shown(&nav), nav.adorned(1)), (vec![Some(8), Some(2)], Some(2)));
    }

    #[test]
    fn the_pointer_and_the_keys_share_the_highlight() {
        let mut nav = Nav::default();
        assert!(nav.pointer_enter(0, 4, &capture));
        assert_eq!((shown(&nav), nav.focus()), (vec![Some(4)], Some((0, 4))));
        nav.key(Down, &capture);
        assert_eq!(shown(&nav), vec![Some(5)]);
        // The pointer leaving the item it no longer highlights changes nothing.
        assert!(!nav.pointer_leave(0, 4, &capture));
        // Leaving a highlighted plain item clears the highlight; the keys go on from it.
        nav.pointer_enter(0, 3, &capture);
        assert!(nav.pointer_leave(0, 3, &capture));
        assert_eq!((shown(&nav), nav.focus()), (vec![None], Some((0, 3))));
        nav.key(Down, &capture);
        assert_eq!(shown(&nav), vec![Some(4)]);
        // Entering the highlighted item again changes nothing.
        assert!(!nav.pointer_enter(0, 4, &capture));
    }

    #[test]
    fn pointing_opens_and_closes_submenus_without_a_highlight_in_them() {
        let mut nav = Nav::default();
        nav.pointer_enter(0, 2, &capture);
        assert_eq!((nav.open(0), shown(&nav)), (Some(2), vec![Some(2), None]));
        // A submenu item keeps its highlight when the pointer leaves it.
        assert!(!nav.pointer_leave(0, 2, &capture));
        nav.pointer_enter(1, 1, &capture);
        assert_eq!((shown(&nav), nav.focus()), (vec![Some(2), Some(1)], Some((1, 1))));
        // Back on a plain item of the top level: the submenu closes.
        nav.pointer_enter(0, 3, &capture);
        assert_eq!((nav.open(0), shown(&nav), nav.focus()), (None, vec![Some(3)], Some((0, 3))));
    }

    #[test]
    fn keys_after_pointing_at_a_submenu_item() {
        // Left closes the submenu the pointer opened.
        let mut nav = Nav::default();
        nav.pointer_enter(0, 2, &capture);
        assert_eq!(nav.key(Left, &capture), Outcome::Moved);
        assert_eq!((nav.open(0), shown(&nav)), (None, vec![Some(2)]));
        // Right goes into it.
        let mut nav = Nav::default();
        nav.pointer_enter(0, 2, &capture);
        nav.key(Right, &capture);
        assert_eq!((shown(&nav), nav.focus()), (vec![Some(2), Some(0)], Some((1, 0))));
        // Down closes it and opens the next item's submenu at its first row (Avalonia moves an open top-level
        // submenu along with the highlight).
        let mut nav = Nav::default();
        nav.pointer_enter(0, 1, &capture);
        nav.key(Down, &capture);
        assert_eq!((nav.open(0), shown(&nav), nav.focus()), (Some(2), vec![Some(2), Some(0)], Some((1, 0))));
        // Onto a plain item it just closes.
        let mut nav = Nav::default();
        nav.pointer_enter(0, 2, &capture);
        nav.key(Down, &capture);
        assert_eq!((nav.open(0), shown(&nav)), (None, vec![Some(3)]));
        // Escape with the focus on the pointed item closes the whole menu.
        let mut nav = Nav::default();
        nav.pointer_enter(0, 2, &capture);
        assert_eq!(nav.key(Escape, &capture), Outcome::Close);
    }

    #[test]
    fn pointing_at_the_open_item_leaves_the_focus_in_its_submenu() {
        let mut nav = Nav::default();
        keys(&mut nav, &capture, &[Up, Right, Down]);
        // Already highlighted, so it does not take the focus.
        assert!(!nav.pointer_enter(0, 8, &capture));
        assert_eq!(nav.focus(), Some((1, 1)));
    }

    #[test]
    fn a_grid_submenu_has_nothing_to_highlight() {
        let rows = |path: &[usize]| match path {
            [] => vec![ITEM, SUB],
            _ => vec![],
        };
        let mut nav = Nav::default();
        keys(&mut nav, &rows, &[Up, Right]);
        assert_eq!((nav.open(0), shown(&nav), nav.focus()), (Some(1), vec![Some(1), None], Some((0, 1))));
        // Left closes it again: nothing in it is highlighted.
        assert_eq!(nav.key(Left, &rows), Outcome::Moved);
        assert_eq!(nav.open(0), None);
    }

    #[test]
    fn key_names_map_to_menu_keys() {
        assert_eq!(Key::from_name("down", false), Some(Down));
        assert_eq!(Key::from_name("tab", true), Some(BackTab));
        assert_eq!(Key::from_name("tab", false), Some(Tab));
        assert_eq!(Key::from_name("space", false), None);
        assert_eq!(Key::from_name("a", false), None);
    }
}
