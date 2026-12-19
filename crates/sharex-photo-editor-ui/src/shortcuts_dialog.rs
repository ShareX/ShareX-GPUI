//! Edit > Keyboard Shortcuts (`ShortcutsDialog`): every command with its gesture, searchable, each gesture box taking
//! the key combination pressed in it; a gesture moves away from any other command that had it; Use Defaults; OK
//! keeps the gestures that differ from the defaults.

use sharex_ui::border::ScaledBorder;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use gpui::component::input::{InputEvent, InputState};
use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, KeyDownEvent, SharedString, Subscription, WeakEntity, Window, div, px};
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;

use crate::commands::{self, Command, Gesture};
use crate::window::PhotoEditorWindow;

/// The gestures being edited, by command id (`edits`): an entry overrides the default; an empty one removes it.
pub(crate) type Edits = BTreeMap<String, String>;

/// A command's gesture text as the box shows it: its edit, else its default.
pub(crate) fn current<'a>(edits: &'a Edits, command: &'a Command) -> &'a str {
    edits.get(&command.id).map(String::as_str).unwrap_or_else(|| command.gesture.as_deref().unwrap_or(""))
}

/// `CommandRegistry.Commands.Values.OrderBy(c => c.Id)`: the culture's order, which for these ids is the letters'
/// order ignoring case, then lower case first.
pub(crate) fn ordered() -> Vec<&'static Command> {
    let mut all: Vec<&'static Command> = commands::all().iter().collect();
    all.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()).then_with(|| b.id.cmp(&a.id)));
    all
}

/// Whether a command shows for the search text: its text or its id contains it, ignoring case.
pub(crate) fn shown(command: &Command, term: &str) -> bool {
    let term = term.to_lowercase();
    term.is_empty() || command.text.to_lowercase().contains(&term) || command.id.to_lowercase().contains(&term)
}

/// The Avalonia `Key` name of a GPUI key (what the box records), or `None` for a key it doesn't record.
pub(crate) fn avalonia_key(key: &str) -> Option<String> {
    let named = match key {
        "=" => "OemPlus",
        "-" => "OemMinus",
        "," => "OemComma",
        "." => "OemPeriod",
        "/" => "OemQuestion",
        ";" => "OemSemicolon",
        "'" => "OemQuotes",
        "[" => "OemOpenBrackets",
        "]" => "OemCloseBrackets",
        // The name the defaults and the key matching use for it (Edit Mask's Ctrl+OemBackslash).
        "\\" => "OemBackslash",
        "`" => "OemTilde",
        // The keypad's, as X11 and Wayland name them (Windows reports the main keyboard's).
        "add" => "Add",
        "subtract" => "Subtract",
        "multiply" => "Multiply",
        "divide" => "Divide",
        "decimal" => "Decimal",
        "backspace" => "Back",
        "enter" => "Enter",
        "escape" => "Escape",
        "space" => "Space",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase().to_string()),
        (Some(c), None) if c.is_ascii_digit() => Some(format!("D{c}")),
        _ if key.len() > 1 && key.starts_with('f') && key[1..].chars().all(|c| c.is_ascii_digit()) => Some(key.to_uppercase()),
        _ => None,
    }
}

/// What a key press in a gesture box does (`gesture.KeyDown`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Press {
    /// Tab: the keyboard moves on.
    Pass,
    /// Backspace alone: no gesture.
    Clear,
    /// The combination, recorded.
    Record(Gesture),
    /// A key the box doesn't record.
    Ignore,
}

/// The key and Shift of a shifted character as the platform reports it (Windows, X11 and Wayland give the shifted
/// character of a digit or punctuation key and leave Shift out): its key on a US layout, with Shift.
pub(crate) fn unshifted(key: &str) -> Option<&'static str> {
    Some(match key {
        ":" => ";",
        "\"" => "'",
        "<" => ",",
        ">" => ".",
        "?" => "/",
        "{" => "[",
        "}" => "]",
        "|" => "\\",
        "+" => "=",
        "_" => "-",
        "~" => "`",
        "!" => "1",
        "@" => "2",
        "#" => "3",
        "$" => "4",
        "%" => "5",
        "^" => "6",
        "&" => "7",
        "*" => "8",
        "(" => "9",
        ")" => "0",
        _ => return None,
    })
}

/// What a press can mean, likeliest first: a shifted character read as its US key with Shift (what Windows, X11 and
/// Wayland report for one), then the key as reported. The dialog keeps the first gesture the editor would run on the
/// same press, so a layout where the character has a key of its own records that key.
pub(crate) fn presses(key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool) -> Vec<Press> {
    let mut out = Vec::new();
    if let Some(k) = unshifted(key) {
        out.push(press(k, ctrl, true, alt, meta));
    }
    out.push(press(key, ctrl, shift, alt, meta));
    out
}

pub(crate) fn press(key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool) -> Press {
    let plain = !(ctrl || shift || alt || meta);
    if key == "backspace" && plain {
        return Press::Clear;
    }
    if key == "tab" {
        return Press::Pass;
    }
    match avalonia_key(key) {
        Some(k) => Press::Record(Gesture { ctrl, shift, alt, meta, key: k }),
        None => Press::Ignore,
    }
}

/// The keys a gesture box can record by name, for finding the one a press is on a layout that isn't US.
pub(crate) const KEY_NAMES: &[&str] = &[
    "D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "D8", "D9", "OemPlus", "OemMinus", "OemComma", "OemPeriod", "OemQuestion", "OemSemicolon", "OemQuotes",
    "OemOpenBrackets", "OemCloseBrackets", "OemBackslash", "OemTilde", "Add", "Subtract", "Multiply", "Divide", "Decimal",
];

/// What a press in a gesture box records: Tab and Backspace as they are; else the first reading the editor would run
/// on this press (`fires`); else, on another layout where a character is on a key of another name (AZERTY's `&` on
/// the 1 key, German `+`), the named key the editor runs on it, Shift as pressed and then with it; else nothing.
pub(crate) fn choose(key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool, fires: &dyn Fn(&Gesture) -> bool) -> Press {
    let readings = presses(key, ctrl, shift, alt, meta);
    if let Some(p) = readings.iter().find(|p| match p {
        Press::Record(g) => fires(g),
        Press::Ignore => false,
        _ => true,
    }) {
        return p.clone();
    }
    [shift, true]
        .iter()
        .find_map(|&shift| KEY_NAMES.iter().map(|k| Gesture { ctrl, shift, alt, meta, key: (*k).to_string() }).find(|g| fires(g)).map(Press::Record))
        .unwrap_or(Press::Ignore)
}

/// Records `gesture` for `id`, and takes away from every other command the gestures that are it or that the editor
/// would run on the same press (`same_press`), so the press runs this command (a gesture runs one command). Returns
/// whether one moved.
pub(crate) fn record(edits: &mut Edits, id: &str, gesture: &Gesture, same_press: impl Fn(&Gesture) -> bool) -> bool {
    // `recorded.ToString()`: the key by its name ("Ctrl+Shift+OemPlus"), which the settings keep and read back.
    edits.insert(id.to_string(), commands::invariant(gesture));
    let mut moved = false;
    for other in commands::all() {
        if other.id == id {
            continue;
        }
        let text = current(edits, other).to_string();
        let parts: Vec<String> = text.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        let kept: Vec<String> = parts.iter().filter(|p| !commands::parse(p).is_some_and(|g| g == *gesture || same_press(&g))).cloned().collect();
        if kept.len() == parts.len() {
            continue;
        }
        edits.insert(other.id.clone(), kept.join(", "));
        moved = true;
    }
    moved
}

/// OK: the edits that differ from the defaults.
pub(crate) fn changed_only(edits: &Edits) -> Edits {
    edits.iter().filter(|(id, v)| commands::get(id).map(|c| c.gesture.as_deref().unwrap_or("")) != Some(v.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The dialog's body: the search box, then the commands.
pub(crate) struct ShortcutsView {
    edits: Rc<RefCell<Edits>>,
    filter: Entity<InputState>,
    focus: HashMap<String, FocusHandle>,
    scroll: gpui::ScrollHandle,
    _subscription: Subscription,
}

impl ShortcutsView {
    fn new(edits: Rc<RefCell<Edits>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&filter, window, |_, _, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                cx.notify();
            }
        });
        filter.update(cx, |s, cx| s.focus(window, cx));
        ShortcutsView { edits, filter, focus: HashMap::new(), scroll: gpui::ScrollHandle::new(), _subscription: subscription }
    }

    fn key_down(&mut self, id: &str, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        // The first meaning the editor would run on this very press (`menu_bar::keystroke_matches`, as the window
        // matches its shortcuts), so the gesture recorded is one that works.
        let fires = |g: &Gesture| crate::menu_bar::keystroke_matches(g, &e.keystroke, cx);
        match choose(&e.keystroke.key, m.control, m.shift, m.alt, m.platform, &fires) {
            Press::Pass | Press::Ignore => {}
            Press::Clear => {
                self.edits.borrow_mut().insert(id.to_string(), String::new());
                cx.stop_propagation();
                cx.notify();
            }
            Press::Record(g) => {
                // Only the gestures that are this press as pressed move: a Ctrl+Z elsewhere stays when Cmd+Z is
                // recorded, as an exact Cmd+Z wins over Cmd read as Ctrl (`menu_bar::first_match`).
                record(&mut self.edits.borrow_mut(), id, &g, |g: &Gesture| crate::menu_bar::keystroke_is(g, &e.keystroke, cx));
                cx.stop_propagation();
                cx.notify();
            }
        }
    }
}

impl Render for ShortcutsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let accent = crate::controls::accent_border(cx);
        let term = self.filter.read(cx).value().to_string();
        let filter_focused = gpui::Focusable::focus_handle(self.filter.read(cx), cx).is_focused(window);
        // The theme's 22 high `TextBox`, rounded up to whole device pixels (28 at 125%, where the rows were 29 apart
        // instead of 30 and 31).
        let field = |focused: bool| {
            div().h(crate::controls::up(22.0)).rounded(px(2.0)).bg(hsla(c::FIELD)).text_color(hsla(c::TEXT)).flex().items_center().map(move |d| {
                if focused { d.scaled_border(2.0).border_color(hsla(accent)).px(px(4.0)) } else { d.scaled_border(1.0).border_color(hsla(c::FIELD_BORDER)).px(px(5.0)) }
            })
        };
        // Its placeholder starts where the text does: the border and the 5px padding (4px and the 2px focus border).
        let inset = if filter_focused { 4.0 } else { 5.0 };
        let search = field(filter_focused)
            .relative()
            .w_full()
            .flex_none()
            .child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(gpui::component::Sizable::with_size(sharex_ui::fields::input(&self.filter), gpui::component::Size::XSmall).h(px(16.0)), tr(s::ShortcutsDialog_SearchCommands)),
                &self.filter,
            ))
            .children(crate::controls::watermark(&self.filter, tr(s::ShortcutsDialog_SearchCommands), inset, cx));
        let edits = self.edits.borrow().clone();
        let mut rows = Vec::new();
        for command in ordered().into_iter().filter(|c| shown(c, &term)) {
            let focus = self.focus.entry(command.id.clone()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone();
            let focused = focus.is_focused(window);
            let text = current(&edits, command).to_string();
            let id = command.id.clone();
            // `TextBox { Width = 200, PlaceholderText = "none" }`, taking the keys pressed in it.
            let gesture = field(focused)
                .id(SharedString::from(format!("pe-shortcut-{}", command.id)))
                .track_focus(&focus)
                .flex_none()
                .w(px(200.0))
                .cursor_text()
                .on_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| v.key_down(&id, e, cx)))
                // The list's scroll viewer brings the box with the keyboard into view.
                .child(sharex_ui::focus::reveal(&focus))
                .child(if text.is_empty() { div().text_color(hsla(c::PLACEHOLDER)).child(tr(s::ShortcutsDialog_None)) } else { div().whitespace_nowrap().overflow_hidden().child(text) });
            let name = format!("{}  ({})", command.text.replace("...", ""), command.id);
            rows.push(div().flex().items_center().gap(px(0.0)).child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(name)).child(gesture).into_any_element());
        }
        // `StackPanel { Spacing = 2 }`: the spacing added unrounded before each row's origin is rounded (rows 30 and 31
        // device pixels apart at 125%, where a flex gap rounds the 2.5 on its own).
        let scale = window.scale_factor();
        let sizes = vec![f32::from(crate::controls::up(22.0)); rows.len()];
        let (gaps, _) = sharex_ui::layout_round::stack(&sizes, 2.0, scale);
        let rows = rows.into_iter().enumerate().map(|(i, row)| div().when(i > 0, |d| d.mt(px(gaps[i - 1]))).child(row));
        let list = sharex_ui::focus::scroll_viewer(div(), &self.scroll).id("pe-shortcuts-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(div().flex().flex_col().children(rows));
        // `DockPanel { Height = 520 }`: the search box, then the list 8 below it.
        div()
            .h(px(520.0))
            .flex()
            .flex_col()
            .child(search)
            .child(sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().mt(px(8.0)).flex_1().min_h_0().flex().child(list), &self.scroll, cx))
    }
}

impl PhotoEditorWindow {
    /// Edit > Keyboard Shortcuts... (`ShortcutsDialog.ShowAsync`).
    pub(crate) fn keyboard_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let edits = Rc::new(RefCell::new(self.settings.shortcuts.clone()));
        let view: Rc<RefCell<Option<WeakEntity<ShortcutsView>>>> = Rc::default();
        let (for_view, for_reset, for_close) = (edits.clone(), edits.clone(), edits);
        let (set_view, reset_view) = (view.clone(), view);
        // `Use Defaults`: every gesture back to its default.
        let reset = crate::dialogs::ExtraButton {
            // `new Button { Content = ... }`, no class.
            plain: true,
            text: tr(s::ShortcutsDialog_UseDefaults).to_string(),
            on_click: Rc::new(move |_: &mut Window, cx: &mut App| {
                for_reset.borrow_mut().clear();
                if let Some(v) = reset_view.borrow().as_ref() {
                    let _ = v.update(cx, |_, cx| cx.notify());
                }
            }),
        };
        crate::dialogs::show_with(
            handle.into(),
            tr(s::ShortcutsDialog_Title).to_string(),
            move |window, cx| {
                let entity = cx.new(|cx| ShortcutsView::new(for_view, window, cx));
                *set_view.borrow_mut() = Some(entity.downgrade());
                entity.into()
            },
            640.0,
            Some(tr(s::DialogBuilder_OK).to_string()),
            vec![reset],
            move |ok, cx| {
                if !ok {
                    return;
                }
                let kept = changed_only(&for_close.borrow());
                let _ = handle.update(cx, |v, window, cx| {
                    v.settings.shortcuts = kept;
                    v.save_settings(window, cx);
                    // `RebuildMenu`: the menus read the gestures as they open.
                    cx.notify();
                });
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_record_as_avalonia_names_them() {
        assert_eq!(avalonia_key("a"), Some("A".into()));
        assert_eq!(avalonia_key("7"), Some("D7".into()));
        assert_eq!(avalonia_key("f11"), Some("F11".into()));
        assert_eq!(avalonia_key("="), Some("OemPlus".into()));
        assert_eq!(avalonia_key("pagedown"), Some("PageDown".into()));
        assert_eq!(avalonia_key("shift"), None);
        assert_eq!(press("backspace", false, false, false, false), Press::Clear);
        assert_eq!(press("backspace", true, false, false, false), Press::Record(Gesture { ctrl: true, shift: false, alt: false, meta: false, key: "Back".into() }));
        assert_eq!(press("tab", false, false, false, false), Press::Pass);
        // A shifted character comes with Shift left out: first its US key, with Shift; then as reported.
        let comma = presses("<", true, false, false, false);
        assert_eq!(comma[0], Press::Record(Gesture { ctrl: true, shift: true, alt: false, meta: false, key: "OemComma".into() }));
        assert_eq!(comma.len(), 2);
        assert_eq!(presses("!", true, false, false, false)[0], Press::Record(Gesture { ctrl: true, shift: true, alt: false, meta: false, key: "D1".into() }));
        assert_eq!(presses("a", true, false, false, false).len(), 1);
        assert_eq!(avalonia_key("\\"), Some("OemBackslash".into()));
        // AZERTY: Ctrl+& is the 1 key, which the editor runs Ctrl+D1 on.
        let azerty = |g: &Gesture| g.key == "D1" && g.ctrl && !g.shift;
        assert_eq!(choose("&", true, false, false, false, &azerty), Press::Record(Gesture { ctrl: true, shift: false, alt: false, meta: false, key: "D1".into() }));
        // US: Ctrl+< is Ctrl+Shift+, which the editor runs as such.
        let us = |g: &Gesture| g.key == "OemComma" && g.ctrl && g.shift;
        assert_eq!(choose("<", true, false, false, false, &us), Press::Record(Gesture { ctrl: true, shift: true, alt: false, meta: false, key: "OemComma".into() }));
        // Backspace clears whatever the editor would run; a key nothing runs on records nothing.
        assert_eq!(choose("backspace", false, false, false, false, &|_| false), Press::Clear);
        assert_eq!(choose("é", true, false, false, false, &|_| false), Press::Ignore);
        assert_eq!(avalonia_key("add"), Some("Add".into()));
    }

    #[test]
    fn a_recorded_gesture_moves_away_from_other_commands() {
        let undo = commands::get("edit.undo").unwrap();
        let default = undo.gesture.clone().unwrap();
        let g = commands::first(&default).unwrap();
        let mut edits = Edits::new();
        assert!(record(&mut edits, "edit.preferences", &g, |_| false));
        assert_eq!(edits.get("edit.preferences").map(String::as_str), Some(commands::invariant(&g).as_str()));
        // Stored by the key's name, which reads back: Ctrl+= is "Ctrl+OemPlus", not the menu's "Ctrl++".
        let plus = Gesture { ctrl: true, shift: false, alt: false, meta: false, key: "OemPlus".into() };
        record(&mut edits, "edit.fade", &plus, |_| false);
        // A gesture the editor runs on the same press goes too (Zoom In's Ctrl+Add for Ctrl+Shift+=, as "+").
        let mut fill = Edits::new();
        let shift_plus = Gesture { ctrl: true, shift: true, alt: false, meta: false, key: "OemPlus".into() };
        record(&mut fill, "view.fill", &shift_plus, |g| g.key == "Add" && g.ctrl && !g.shift);
        let zoom_in = commands::get("view.zoomIn").unwrap();
        assert!(!current(&fill, zoom_in).contains("Add"));
        assert_eq!(edits.get("edit.fade").map(String::as_str), Some("Ctrl+OemPlus"));
        assert_eq!(commands::parse("Ctrl+OemPlus"), Some(plus));
        // Undo loses the gesture it had.
        assert!(!current(&edits, undo).split(',').any(|p| commands::parse(p).is_some_and(|p| p == g)));
        // Only what differs from the defaults is kept.
        let mut same = Edits::new();
        same.insert("edit.undo".into(), default);
        assert!(changed_only(&same).is_empty());
        // The list is sorted by id ignoring case, and the search matches text or id.
        let ids: Vec<String> = ordered().iter().map(|c| c.id.to_lowercase()).collect();
        assert!(ids.windows(2).all(|w| w[0] <= w[1]));
        assert!(shown(undo, "EDIT.UND") && shown(undo, "") && !shown(undo, "zzz-nothing"));
    }
}
