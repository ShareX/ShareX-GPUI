//! The settings page list as a tree (`SettingsNavigation`'s `TreeView` of `SettingsNavigationItem`s), without a
//! window: which pages the search shows, which parents it expands, which rows are listed, which page it picks, and
//! what Left, Right and Enter do. Pages are a flat list with a nesting level, parents before their children.
//!
//! What the C# app does (Avalonia 12.1.6 `TreeView`/`TreeViewItem`, checked on screen in Task settings):
//! - Every parent starts expanded (`_isExpanded = true`), per window: nothing is remembered between openings.
//! - The search (`SettingsNavigationItem.ApplyFilter`) splits the query on spaces; a page matches when every term is in
//!   its text, ignoring case. A page is listed when it matches or one of its children is listed, and a parent with a
//!   child listed is expanded, every time the filter runs: on each change of the query and of the selected page. An
//!   empty query lists every page and leaves the parents as they are, so one expanded by a search stays expanded.
//! - A collapsed parent hides its children; the selection stays where it is, even on a hidden child.
//! - When the selected page isn't listed, the first listed page without children is picked, else the first listed.

/// Whether page `i` has children: the page after it is nested deeper (`Children.Count > 0`, whether listed or not).
pub(crate) fn has_children(levels: &[u8], i: usize) -> bool {
    levels.get(i + 1).is_some_and(|next| *next > levels[i])
}

/// The page `i` is nested in: the nearest page before it that is less deep.
pub(crate) fn parent(levels: &[u8], i: usize) -> Option<usize> {
    (0..i).rev().find(|&p| levels[p] < levels[i])
}

/// `text` as the searches compare it: in lower case, with the apostrophes that texts are written with (`’`, `ʼ`) as the
/// one a keyboard types.
pub fn search_key(text: &str) -> String {
    text.to_lowercase().replace(['\u{2019}', '\u{2BC}'], "'")
}

/// The query's terms (`Split(' ', RemoveEmptyEntries | TrimEntries)`), as [`search_key`] has them.
pub(crate) fn terms(query: &str) -> Vec<String> {
    query.split(' ').map(str::trim).filter(|t| !t.is_empty()).map(search_key).collect()
}

/// Whether a page whose searchable texts are `texts` matches every term (`terms.All(term => SearchText.Contains(term,
/// CurrentCultureIgnoreCase))`). The C# text is the texts joined with spaces, and a term has no space, so a term found
/// in the joined text is found in one of the texts.
pub(crate) fn matches_terms<'a>(terms: &[String], texts: impl Iterator<Item = &'a str> + Clone) -> bool {
    terms.iter().all(|t| texts.clone().any(|s| search_key(s).contains(t.as_str())))
}

/// Which pages the search lists, from whether each matches itself: a page that matches, or has a listed child.
pub(crate) fn listed(levels: &[u8], matches: &[bool]) -> Vec<bool> {
    let mut listed = matches.to_vec();
    // From the end, so a child is settled before its parent.
    for i in (0..levels.len()).rev() {
        if let Some(p) = parent(levels, i)
            && listed[i]
        {
            listed[p] = true;
        }
    }
    listed
}

/// The parents a search for a non-empty query expands: those with a listed child.
pub(crate) fn expanded_by_search(levels: &[u8], listed: &[bool]) -> Vec<usize> {
    (0..levels.len()).filter(|&i| has_children(levels, i) && (i + 1..levels.len()).take_while(|&c| levels[c] > levels[i]).any(|c| listed[c] && parent(levels, c) == Some(i))).collect()
}

/// The rows of the list: listed pages whose parents are all expanded, in order.
pub(crate) fn rows(levels: &[u8], listed: &[bool], expanded: impl Fn(usize) -> bool) -> Vec<usize> {
    (0..levels.len())
        .filter(|&i| {
            let mut at = i;
            while let Some(p) = parent(levels, at) {
                if !expanded(p) {
                    return false;
                }
                at = p;
            }
            listed[i]
        })
        .collect()
}

/// The page to pick when the selected page `selected` isn't listed (`SettingsNavigation.ApplyFilter`): the first
/// listed page without children, else the first listed. `None` while the selected page is listed, or nothing is.
pub(crate) fn pick(levels: &[u8], listed: &[bool], selected: Option<usize>) -> Option<usize> {
    if selected.is_some_and(|s| listed[s]) {
        return None;
    }
    (0..levels.len()).find(|&i| listed[i] && !has_children(levels, i)).or_else(|| (0..levels.len()).find(|&i| listed[i]))
}

/// What a key does on the focused page of the tree (`TreeViewItem.OnKeyDown`, bubbling to its parents and then to
/// the `TreeView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeKey {
    /// Collapse page `i`.
    Collapse(usize),
    /// Expand page `i`.
    Expand(usize),
    /// Move the focus to page `i`, which selects it (`Focus(NavigationMethod.Directional)`).
    Focus(usize),
    /// Move as Down does.
    Down,
    /// Nothing.
    None,
}

/// What `key` ("left", "right", "enter", or the numeric keypad's "add", "subtract", "multiply" and "divide") does on
/// focused page `focused`, with `expanded` telling which parents are expanded. A key no item takes bubbles to the parent
/// item, then to the `TreeView`:
/// - Left collapses an expanded parent; on a child it moves to its parent (the parent's `FocusAwareCollapseItem`
///   focuses it when it isn't focused); on a collapsed parent or a page without children at the top it does nothing.
///   While `pressed` (the list's focus came from a press on the item, which leaves Avalonia's focus inside the item, not
///   on it), Left on an expanded parent only focuses it, with the adorner ([`still_pressed`]); the next Left collapses it.
/// - Right expands a collapsed parent; otherwise it moves as Down does (no item takes it, so the `TreeView` moves in
///   the `Right` direction, which is `Down`'s), which on an expanded parent is its first child.
/// - Enter collapses or expands a parent; on a child it collapses the parent (`Return` bubbles to it), and on a page
///   without children at the top it does nothing.
/// - The keypad's - (`Key.Subtract`) does what Left does, without Left's move: `FocusAwareCollapseItem` too, so it also
///   only focuses an expanded parent while `pressed`.
/// - The keypad's + and * (`Key.Add`, `Key.Multiply`: expand the item, or its subtree) expand a collapsed parent and
///   do nothing anywhere else: an expanded parent's children have none, and a child's parent is expanded.
/// - The keypad's / (`Key.Divide`, collapse the subtree) collapses an expanded parent, and on a child its parent (the
///   key bubbles to it); on a collapsed parent at the top, or a page without children there, it does nothing.
///
/// The main keyboard's +, -, * and / do nothing (`Key.OemPlus` and the rest).
pub(crate) fn tree_key(key: &str, levels: &[u8], focused: usize, pressed: bool, expanded: impl Fn(usize) -> bool) -> TreeKey {
    let parent_of = parent(levels, focused);
    match key {
        "left" | "subtract" if pressed && has_children(levels, focused) && expanded(focused) => TreeKey::Focus(focused),
        "left" if has_children(levels, focused) && expanded(focused) => TreeKey::Collapse(focused),
        "left" => parent_of.map_or(TreeKey::None, TreeKey::Focus),
        "right" if has_children(levels, focused) && !expanded(focused) => TreeKey::Expand(focused),
        "right" => TreeKey::Down,
        "enter" if has_children(levels, focused) => {
            if expanded(focused) {
                TreeKey::Collapse(focused)
            } else {
                TreeKey::Expand(focused)
            }
        }
        "enter" => parent_of.map_or(TreeKey::None, TreeKey::Collapse),
        "subtract" if has_children(levels, focused) && expanded(focused) => TreeKey::Collapse(focused),
        "subtract" => parent_of.map_or(TreeKey::None, TreeKey::Focus),
        "add" | "multiply" if has_children(levels, focused) && !expanded(focused) => TreeKey::Expand(focused),
        "divide" if has_children(levels, focused) && expanded(focused) => TreeKey::Collapse(focused),
        "divide" => parent_of.map_or(TreeKey::None, TreeKey::Collapse),
        _ => TreeKey::None,
    }
}

/// Whether the list's focus still comes from a press on its item after a key did `action`: a key that moves the focus
/// to an item (`Focus`, `Down`, as Up, Down, Home and End do) puts it on the item itself, while one that collapses,
/// expands or does nothing leaves it where the press put it (checked on screen: Enter, the keypad's + and more chevron
/// presses keep it).
pub(crate) fn still_pressed(pressed: bool, action: TreeKey) -> bool {
    pressed && !matches!(action, TreeKey::Focus(_) | TreeKey::Down)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Task settings for a hotkey: Task, General (Notifications), Image (Effects, Thumbnail), Capture (Region capture),
    // Actions.
    const LEVELS: [u8; 9] = [0, 0, 1, 0, 1, 1, 0, 1, 0];
    const TASK: usize = 0;
    const GENERAL: usize = 1;
    const NOTIFICATIONS: usize = 2;
    const IMAGE: usize = 3;
    const EFFECTS: usize = 4;
    const THUMBNAIL: usize = 5;
    const CAPTURE: usize = 6;
    const REGION: usize = 7;
    const ACTIONS: usize = 8;

    fn only(pages: &[usize]) -> Vec<bool> {
        (0..LEVELS.len()).map(|i| pages.contains(&i)).collect()
    }

    #[test]
    fn the_tree_follows_the_levels() {
        assert!(has_children(&LEVELS, GENERAL) && has_children(&LEVELS, IMAGE));
        assert!(!has_children(&LEVELS, TASK) && !has_children(&LEVELS, ACTIONS) && !has_children(&LEVELS, THUMBNAIL));
        assert_eq!(parent(&LEVELS, THUMBNAIL), Some(IMAGE));
        assert_eq!(parent(&LEVELS, CAPTURE), None);
    }

    #[test]
    fn an_apostrophe_typed_on_a_keyboard_finds_a_typographic_one() {
        for text in ["Copier l’image", "Copier l'image"] {
            assert!(matches_terms(&terms("L'IMAGE"), std::iter::once(text)));
            assert!(matches_terms(&terms("l’image"), std::iter::once(text)));
        }
        assert!(!matches_terms(&terms("limage"), std::iter::once("Copier l’image")));
    }

    #[test]
    fn a_query_is_split_on_spaces_and_every_term_must_match() {
        assert_eq!(terms("  Region   Capture "), ["region", "capture"]);
        assert!(terms(" ").is_empty());
        let texts = ["Region capture", "Show magnifier"];
        assert!(matches_terms(&terms("magnifier region"), texts.iter().copied()));
        assert!(matches_terms(&terms("region magnifier"), texts.iter().copied()));
        assert!(!matches_terms(&terms("region clipboard"), texts.iter().copied()));
        // Tabs aren't separators: "a\tb" is one term.
        assert!(!matches_terms(&terms("region\tcapture"), texts.iter().copied()));
        // An empty query matches everything.
        assert!(matches_terms(&terms(""), std::iter::empty()));
    }

    #[test]
    fn a_child_that_matches_lists_and_expands_its_parent_and_the_selection_moves_to_a_listed_leaf() {
        // "magnifier" matches Region capture only.
        let listed = listed(&LEVELS, &only(&[REGION]));
        assert_eq!(listed, only(&[CAPTURE, REGION]));
        assert_eq!(expanded_by_search(&LEVELS, &listed), [CAPTURE]);
        // Notifications isn't listed: the first listed page without children is picked, not its parent.
        assert_eq!(pick(&LEVELS, &listed, Some(NOTIFICATIONS)), Some(REGION));
        assert_eq!(pick(&LEVELS, &listed, Some(REGION)), None);
        // A parent that matches only itself is listed without its children, and isn't expanded by the search.
        let listed = super::listed(&LEVELS, &only(&[IMAGE]));
        assert_eq!(listed, only(&[IMAGE]));
        assert!(expanded_by_search(&LEVELS, &listed).is_empty());
        // With no page without children listed, the first listed page.
        assert_eq!(pick(&LEVELS, &listed, Some(TASK)), Some(IMAGE));
        // Nothing listed: nothing to pick.
        assert_eq!(pick(&LEVELS, &only(&[]), Some(TASK)), None);
    }

    #[test]
    fn a_collapsed_parent_hides_its_children_but_a_search_lists_only_what_matches() {
        let all = vec![true; LEVELS.len()];
        let collapsed = [IMAGE];
        assert_eq!(rows(&LEVELS, &all, |p| !collapsed.contains(&p)), [TASK, GENERAL, NOTIFICATIONS, IMAGE, CAPTURE, REGION, ACTIONS]);
        // A search listing Effects lists it under its expanded parent.
        let listed = listed(&LEVELS, &only(&[EFFECTS]));
        assert_eq!(rows(&LEVELS, &listed, |_| true), [IMAGE, EFFECTS]);
    }

    #[test]
    fn arrow_keys_move_between_listed_pages() {
        // "magnifier" lists Capture, Region capture and a parent below them; Down on Region capture goes to the next
        // listed page, not to a hidden sibling (D081).
        let levels = [0, 1, 1, 0];
        let listed = listed(&levels, &[false, true, false, true]);
        let rows = rows(&levels, &listed, |_| true);
        assert_eq!(rows, [0, 1, 3]);
        assert_eq!(crate::focus::list_step("down", false, rows.len(), Some(1)), Some(2));
        assert_eq!(tree_key("right", &levels, 1, false, |_| true), TreeKey::Down);
    }

    #[test]
    fn left_right_and_enter_do_what_the_tree_view_item_does() {
        let expanded = |p: usize| p != IMAGE;
        // An expanded parent: Left collapses it, Right moves to its first child, Enter collapses it.
        assert_eq!(tree_key("left", &LEVELS, CAPTURE, false, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("right", &LEVELS, CAPTURE, false, expanded), TreeKey::Down);
        assert_eq!(tree_key("enter", &LEVELS, CAPTURE, false, expanded), TreeKey::Collapse(CAPTURE));
        // A collapsed parent: Left does nothing, Right and Enter expand it.
        assert_eq!(tree_key("left", &LEVELS, IMAGE, false, expanded), TreeKey::None);
        assert_eq!(tree_key("right", &LEVELS, IMAGE, false, expanded), TreeKey::Expand(IMAGE));
        assert_eq!(tree_key("enter", &LEVELS, IMAGE, false, expanded), TreeKey::Expand(IMAGE));
        // A child: Left goes to its parent, Right moves down, Enter collapses its parent.
        assert_eq!(tree_key("left", &LEVELS, REGION, false, expanded), TreeKey::Focus(CAPTURE));
        assert_eq!(tree_key("right", &LEVELS, NOTIFICATIONS, false, expanded), TreeKey::Down);
        assert_eq!(tree_key("enter", &LEVELS, NOTIFICATIONS, false, expanded), TreeKey::Collapse(GENERAL));
        // A page without children at the top (and every page of Application settings): Right moves down, Left and Enter
        // do nothing.
        assert_eq!(tree_key("left", &LEVELS, TASK, false, expanded), TreeKey::None);
        assert_eq!(tree_key("right", &LEVELS, ACTIONS, false, expanded), TreeKey::Down);
        assert_eq!(tree_key("enter", &LEVELS, ACTIONS, false, expanded), TreeKey::None);
        assert_eq!(tree_key("up", &LEVELS, ACTIONS, false, expanded), TreeKey::None);
    }

    #[test]
    fn after_a_press_on_an_expanded_parent_the_first_left_only_focuses_it() {
        let expanded = |p: usize| p != IMAGE;
        // Pressed: Left and the keypad's - focus the expanded parent (with the adorner) instead of collapsing it.
        assert_eq!(tree_key("left", &LEVELS, CAPTURE, true, expanded), TreeKey::Focus(CAPTURE));
        assert_eq!(tree_key("subtract", &LEVELS, CAPTURE, true, expanded), TreeKey::Focus(CAPTURE));
        // That moved the focus onto the item: the state ends, so the next Left collapses it.
        assert!(!still_pressed(true, TreeKey::Focus(CAPTURE)));
        assert_eq!(tree_key("left", &LEVELS, CAPTURE, false, expanded), TreeKey::Collapse(CAPTURE));
        // The other keys do what they do anyway: Right moves to the first child, Enter and / collapse, + does nothing.
        assert_eq!(tree_key("right", &LEVELS, CAPTURE, true, expanded), TreeKey::Down);
        assert_eq!(tree_key("enter", &LEVELS, CAPTURE, true, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("divide", &LEVELS, CAPTURE, true, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("add", &LEVELS, CAPTURE, true, expanded), TreeKey::None);
        // Keys that don't move the focus keep the state: after Enter, + or a collapse and expand, Left still only focuses.
        for action in [TreeKey::Collapse(CAPTURE), TreeKey::Expand(CAPTURE), TreeKey::None] {
            assert!(still_pressed(true, action), "{action:?}");
        }
        // Moving to another item ends it: Right to the first child, Up and Down.
        assert!(!still_pressed(true, TreeKey::Down));
        // Only an expanded parent changes: a collapsed one, a child (Left goes to its parent) and a page without
        // children (Application settings) do what they do without the press.
        assert_eq!(tree_key("left", &LEVELS, IMAGE, true, expanded), TreeKey::None);
        assert_eq!(tree_key("left", &LEVELS, REGION, true, expanded), TreeKey::Focus(CAPTURE));
        assert_eq!(tree_key("subtract", &LEVELS, REGION, true, expanded), TreeKey::Focus(CAPTURE));
        assert_eq!(tree_key("left", &LEVELS, ACTIONS, true, expanded), TreeKey::None);
        assert_eq!(tree_key("subtract", &LEVELS, TASK, true, expanded), TreeKey::None);
        // Without a press nothing changes.
        assert!(!still_pressed(false, TreeKey::None));
    }

    #[test]
    fn the_keypads_keys_expand_and_collapse_as_the_tree_view_item_does() {
        let expanded = |p: usize| p != IMAGE;
        // An expanded parent: - and / collapse it, + and * do nothing.
        assert_eq!(tree_key("subtract", &LEVELS, CAPTURE, false, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("divide", &LEVELS, CAPTURE, false, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("add", &LEVELS, CAPTURE, false, expanded), TreeKey::None);
        assert_eq!(tree_key("multiply", &LEVELS, CAPTURE, false, expanded), TreeKey::None);
        // A collapsed parent: + and * expand it, - and / do nothing.
        assert_eq!(tree_key("add", &LEVELS, IMAGE, false, expanded), TreeKey::Expand(IMAGE));
        assert_eq!(tree_key("multiply", &LEVELS, IMAGE, false, expanded), TreeKey::Expand(IMAGE));
        assert_eq!(tree_key("subtract", &LEVELS, IMAGE, false, expanded), TreeKey::None);
        assert_eq!(tree_key("divide", &LEVELS, IMAGE, false, expanded), TreeKey::None);
        // A child: - goes to its parent, / collapses its parent, + and * do nothing.
        assert_eq!(tree_key("subtract", &LEVELS, REGION, false, expanded), TreeKey::Focus(CAPTURE));
        assert_eq!(tree_key("divide", &LEVELS, REGION, false, expanded), TreeKey::Collapse(CAPTURE));
        assert_eq!(tree_key("add", &LEVELS, REGION, false, expanded), TreeKey::None);
        assert_eq!(tree_key("multiply", &LEVELS, REGION, false, expanded), TreeKey::None);
        // A page without children at the top: nothing.
        for key in ["add", "subtract", "multiply", "divide"] {
            assert_eq!(tree_key(key, &LEVELS, ACTIONS, false, expanded), TreeKey::None, "{key}");
        }
        // The main keyboard's keys: nothing, on any page.
        for key in ["+", "-", "*", "/", "="] {
            for page in [IMAGE, CAPTURE, REGION, ACTIONS] {
                assert_eq!(tree_key(key, &LEVELS, page, false, expanded), TreeKey::None, "{key} on {page}");
            }
        }
    }
}
