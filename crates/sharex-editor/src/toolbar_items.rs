//! The customizable toolbar layout (`ToolbarCustomizationItemViewModel`, `ToolbarHostItemDefinition`,
//! `ToolbarHotkeyHelper`): which items the toolbar shows, in which order, with which group separators, spacers and
//! hotkeys. It is read from and written to `ImageEditorOptions.ToolbarItems` (or Region Capture's `ToolbarItems`).

use crate::tools::{ItemDefinition, ToolbarItem, DEFAULT_ITEMS};
use sharex_annotate::{EditorTool, ToolbarItemOptions};
use sharex_l10n::{image_editor as s, tr, Key};

/// `ToolbarCustomizationItemViewModel.MaxSpacerWidth`: the most extra space a group separator can have.
pub const MAX_SPACER_WIDTH: i32 = 96;

/// A toolbar button that an embedding host, such as Region Capture, adds in front of the editor's own items
/// (`ToolbarHostItemDefinition`).
#[derive(Clone, Copy, Debug)]
pub struct HostItem {
    pub id: &'static str,
    pub name: Key,
    pub icon: &'static str,
    pub hotkey: &'static str,
    pub secondary_hotkey: &'static str,
    pub visible_by_default: bool,
    pub begin_group_by_default: bool,
}

/// What a toolbar item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Builtin(ToolbarItem),
    Host(&'static str),
}

impl ItemKind {
    pub fn tool(self) -> Option<EditorTool> {
        match self {
            ItemKind::Builtin(item) => item.tool(),
            ItemKind::Host(_) => None,
        }
    }
}

/// The id an item is saved under: the tool's name, `File`, `CanvasSize`, `Background`, `ImageEffects`, or the host
/// item's id.
pub fn builtin_id(item: ToolbarItem) -> String {
    match item {
        ToolbarItem::File => "File".into(),
        ToolbarItem::Tool(t) => format!("{t:?}"),
        ToolbarItem::CanvasSize => "CanvasSize".into(),
        ToolbarItem::Background => "Background".into(),
        ToolbarItem::ImageEffects => "ImageEffects".into(),
    }
}

/// One item of the toolbar layout.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutItem {
    pub kind: ItemKind,
    pub id: String,
    pub name: Key,
    pub icon: &'static str,
    pub hotkey: String,
    pub secondary_hotkey: String,
    pub visible: bool,
    pub begin_group: bool,
    pub spacer_width: i32,
    pub show_spacer_line: bool,
    /// False for the File menu, which has no hotkey.
    pub hotkey_editable: bool,
    /// False for items that must stay on the toolbar, such as the File menu.
    pub visibility_editable: bool,
}

impl LayoutItem {
    pub fn is_host_item(&self) -> bool {
        matches!(self.kind, ItemKind::Host(_))
    }

    /// The trimmed hotkeys, primary first.
    pub fn hotkeys(&self) -> Vec<&str> {
        if !self.hotkey_editable {
            return Vec::new();
        }
        [self.hotkey.trim(), self.secondary_hotkey.trim()].into_iter().filter(|h| !h.is_empty()).collect()
    }

    /// `Rectangle (R, NumPad1)`: the name with its hotkeys, as the toolbar tooltip shows it.
    pub fn tooltip(&self) -> String {
        let mut hotkeys: Vec<&str> = Vec::new();
        for h in self.hotkeys() {
            if !hotkeys.iter().any(|x| x.eq_ignore_ascii_case(h)) {
                hotkeys.push(h);
            }
        }
        let name = tr(self.name);
        let header = if hotkeys.is_empty() { name.to_string() } else { format!("{name} ({})", hotkeys.join(", ")) };
        // The hotkeys are saved as `Ctrl+...`; the tooltip names the shortcut key of the system (D161).
        let header = sharex_ui::keys::shortcut_text(&header).into_owned();
        if self.kind == ItemKind::Builtin(ToolbarItem::ImageEffects) {
            tr(s::ToolbarCustomizationItemViewModel_FavoriteImageEffectsRightClick).replace("{0}", &header)
        } else {
            header
        }
    }

    /// Whether the group separator before this item is drawn.
    pub fn shows_group_separator(&self) -> bool {
        self.visible && self.begin_group
    }

    /// `SpacerMargin`: the extra spacer width split to both sides of the separator line (left, right).
    pub fn spacer_margin(&self) -> (i32, i32) {
        (self.spacer_width / 2, self.spacer_width - self.spacer_width / 2)
    }

    /// `ToOptions`.
    pub fn to_options(&self) -> ToolbarItemOptions {
        ToolbarItemOptions {
            id: self.id.clone(),
            begin_group: Some(self.begin_group),
            spacer_width: if self.begin_group { self.spacer_width } else { 0 },
            hide_spacer_line: self.begin_group && !self.show_spacer_line,
            is_visible: !self.visibility_editable || self.visible,
            hotkey: if self.hotkey_editable { self.hotkey.trim().to_string() } else { String::new() },
            secondary_hotkey: Some(if self.hotkey_editable { self.secondary_hotkey.trim().to_string() } else { String::new() }),
        }
    }
}

/// An item definition: the defaults an item gets when the saved layout does not mention it.
#[derive(Clone, Copy, Debug)]
struct Definition {
    kind: ItemKind,
    name: Key,
    icon: &'static str,
    hotkey: &'static str,
    secondary_hotkey: &'static str,
    visible_by_default: bool,
    begin_group_by_default: bool,
    hotkey_editable: bool,
    visibility_editable: bool,
}

impl Definition {
    fn id(&self) -> String {
        match self.kind {
            ItemKind::Builtin(item) => builtin_id(item),
            ItemKind::Host(id) => id.to_string(),
        }
    }

    fn builtin(d: &ItemDefinition) -> Self {
        let file = d.item == ToolbarItem::File;
        Definition {
            kind: ItemKind::Builtin(d.item),
            name: d.name,
            icon: d.icon,
            hotkey: d.hotkey,
            secondary_hotkey: d.secondary_hotkey,
            visible_by_default: true,
            begin_group_by_default: d.begin_group,
            hotkey_editable: !file,
            visibility_editable: !file,
        }
    }

    fn host(h: &HostItem) -> Self {
        Definition {
            kind: ItemKind::Host(h.id),
            name: h.name,
            icon: h.icon,
            hotkey: h.hotkey,
            secondary_hotkey: h.secondary_hotkey,
            visible_by_default: h.visible_by_default,
            begin_group_by_default: h.begin_group_by_default,
            hotkey_editable: true,
            visibility_editable: true,
        }
    }

    /// `CreateItem`.
    fn create(&self, option: Option<&ToolbarItemOptions>) -> LayoutItem {
        let hotkey = if self.hotkey_editable { option.map_or(self.hotkey.to_string(), |o| o.hotkey.clone()) } else { String::new() };
        let secondary_hotkey = if self.hotkey_editable {
            option.and_then(|o| o.secondary_hotkey.clone()).unwrap_or_else(|| self.secondary_hotkey.to_string())
        } else {
            String::new()
        };
        LayoutItem {
            kind: self.kind,
            id: self.id(),
            name: self.name,
            icon: self.icon,
            hotkey,
            secondary_hotkey,
            visible: if self.visibility_editable { option.map_or(self.visible_by_default, |o| o.is_visible) } else { true },
            begin_group: option.and_then(|o| o.begin_group).unwrap_or(self.begin_group_by_default),
            spacer_width: option.map_or(0, |o| o.spacer_width.clamp(0, MAX_SPACER_WIDTH)),
            show_spacer_line: option.is_none_or(|o| !o.hide_spacer_line),
            hotkey_editable: self.hotkey_editable,
            visibility_editable: self.visibility_editable,
        }
    }
}

/// The toolbar's items in order, hidden ones included (they keep their hotkeys).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolbarLayout {
    pub items: Vec<LayoutItem>,
}

impl ToolbarLayout {
    /// The Image Editor's layout (`CreateFromOptions(options)`).
    pub fn editor(options: &[ToolbarItemOptions]) -> Self {
        Self::from_options(options, &[])
    }

    /// `CreateFromOptions(options, hostItems)`: `hosts` come before the editor's own items. Items the saved layout
    /// does not mention, such as ones added after it was saved, are inserted after their predecessor with their
    /// defaults. Unknown ids are dropped.
    pub fn from_options(options: &[ToolbarItemOptions], hosts: &[HostItem]) -> Self {
        let definitions: Vec<Definition> = hosts.iter().map(Definition::host).chain(DEFAULT_ITEMS.iter().map(Definition::builtin)).collect();
        if options.is_empty() {
            return Self { items: definitions.iter().map(|d| d.create(None)).collect() };
        }

        let mut items: Vec<LayoutItem> = Vec::new();
        for option in options {
            if let Some(d) = definitions.iter().find(|d| d.id().eq_ignore_ascii_case(&option.id)) {
                if !items.iter().any(|i| i.id.eq_ignore_ascii_case(&option.id)) {
                    items.push(d.create(Some(option)));
                }
            }
        }
        for (i, d) in definitions.iter().enumerate() {
            let id = d.id();
            if items.iter().any(|item| item.id.eq_ignore_ascii_case(&id)) {
                continue;
            }
            let at = if i > 0 {
                let previous = definitions[i - 1].id();
                items.iter().position(|item| item.id.eq_ignore_ascii_case(&previous)).map_or(0, |p| p + 1)
            } else {
                0
            };
            items.insert(at, d.create(None));
        }
        if items.is_empty() {
            return Self { items: definitions.iter().map(|d| d.create(None)).collect() };
        }
        Self { items }
    }

    /// One editor in ten shows sunglasses for the emoji tool (`_emojiToolIcon`).
    pub fn with_emoji_easter_egg(mut self) -> Self {
        // `Random.Shared.Next(10) == 0`. The clock is no source here: on Windows it ticks in 100 ns steps, so its
        // nanoseconds are always a multiple of ten. The standard hasher's keys are random per process.
        use std::hash::{BuildHasher, Hasher};
        let roll = std::collections::hash_map::RandomState::new().build_hasher().finish();
        if sunglasses(roll) {
            for item in &mut self.items {
                if item.kind == ItemKind::Builtin(ToolbarItem::Tool(EditorTool::Emoji)) {
                    item.icon = sharex_icons::image_editor::EMOJI_SUNGLASSES;
                }
            }
        }
        self
    }

    /// Keeps only the items `keep` accepts, such as Region Capture's tools without Crop and Cut out.
    pub fn retain(mut self, keep: impl Fn(&LayoutItem) -> bool) -> Self {
        self.items.retain(|i| keep(i));
        self
    }

    pub fn visible(&self) -> impl Iterator<Item = &LayoutItem> {
        self.items.iter().filter(|i| i.visible)
    }

    pub fn item(&self, kind: ItemKind) -> Option<&LayoutItem> {
        self.items.iter().find(|i| i.kind == kind)
    }

    /// `TrySelectToolForToolbarHotkey`: the item with this hotkey. Hidden items keep their hotkeys.
    pub fn item_for_key(&self, key: &str, modifiers: HotkeyModifiers) -> Option<&LayoutItem> {
        self.items.iter().find(|i| i.hotkeys().into_iter().any(|h| hotkey_matches(h, key, modifiers)))
    }

    /// [`Self::item_for_key`] for a GPUI keystroke. Where Cmd does what Ctrl does (macOS, D161) a hotkey saved as
    /// `Ctrl+R` runs with Cmd+R too; a hotkey set to Cmd itself (`Meta+R`) still matches as pressed and wins.
    pub fn item_for_keystroke_on(&self, key: &str, modifiers: &gpui::Modifiers, macos: bool) -> Option<&LayoutItem> {
        let as_pressed = HotkeyModifiers::from(modifiers);
        let as_ctrl = HotkeyModifiers::cmd_as_ctrl_on(modifiers, macos);
        self.item_for_key(key, as_pressed).or_else(|| if as_ctrl == as_pressed { None } else { self.item_for_key(key, as_ctrl) })
    }

    pub fn to_options(&self) -> Vec<ToolbarItemOptions> {
        self.items.iter().map(LayoutItem::to_options).collect()
    }
}

/// The modifier keys of a hotkey.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HotkeyModifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl HotkeyModifiers {
    /// The modifiers of a keystroke with Cmd read as Ctrl where it is the shortcut key (`macos`, D161): Cmd gives
    /// `control` and no `meta`. Elsewhere they are the keystroke's own.
    pub fn cmd_as_ctrl_on(m: &gpui::Modifiers, macos: bool) -> Self {
        let cmd = macos && m.platform;
        HotkeyModifiers { control: m.control || cmd, shift: m.shift, alt: m.alt, meta: m.platform && !cmd }
    }
}

impl From<&gpui::Modifiers> for HotkeyModifiers {
    fn from(m: &gpui::Modifiers) -> Self {
        HotkeyModifiers { control: m.control, shift: m.shift, alt: m.alt, meta: m.platform }
    }
}

/// A parsed hotkey: `Ctrl+Shift+R` is the key `R` with Control and Shift (`ToolbarHotkeyHelper.TryParse`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// The key's name as ShareX saves it (Avalonia's `Key` names: `R`, `D1`, `NumPad1`, `Tab`, `OemTilde`).
    pub key: String,
    pub modifiers: HotkeyModifiers,
}

impl Hotkey {
    pub fn parse(text: &str) -> Option<Hotkey> {
        let parts: Vec<&str> = text.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
        let (key, mods) = parts.split_last()?;
        let mut modifiers = HotkeyModifiers::default();
        for m in mods {
            match m.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" => modifiers.control = true,
                "SHIFT" => modifiers.shift = true,
                "ALT" => modifiers.alt = true,
                "WIN" | "META" => modifiers.meta = true,
                _ => return None,
            }
        }
        let key = canonical_key(key)?;
        Some(Hotkey { key, modifiers })
    }

    /// `ToolbarHotkeyHelper.Format`.
    pub fn format(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.modifiers.control {
            parts.push("Ctrl");
        }
        if self.modifiers.shift {
            parts.push("Shift");
        }
        if self.modifiers.alt {
            parts.push("Alt");
        }
        if self.modifiers.meta {
            parts.push("Meta");
        }
        parts.push(&self.key);
        parts.join("+")
    }

    /// The hotkey a GPUI keystroke is, if it names a key ShareX can save. Modifier-only keys give `None`. A digit is the
    /// number pad's (`NumPad1`) when that key is down, else the number row's (`D1`).
    pub fn from_keystroke(key: &str, modifiers: HotkeyModifiers) -> Option<Hotkey> {
        let (name, shifted) = key_name(key)?;
        let name = match row_digit(name).and_then(sharex_capture::input::number_pad_digit_down) {
            Some(true) => format!("NumPad{}", &name[1..]),
            _ => name.to_string(),
        };
        let mut modifiers = modifiers;
        if shifted {
            modifiers.shift = true;
        }
        Some(Hotkey { key: name, modifiers })
    }
}

/// `ToolbarHotkeyHelper.Normalize`.
pub fn normalize_hotkey(text: &str) -> String {
    Hotkey::parse(text).map_or_else(|| text.trim().to_string(), |h| h.format())
}

/// The digit of a number-row key name (`D1` gives 1).
fn row_digit(name: &str) -> Option<u8> {
    name.strip_prefix('D').filter(|d| d.len() == 1).and_then(|d| d.parse().ok())
}

/// `ToolbarHotkeyHelper.Matches` against a GPUI keystroke (its `key` and modifiers).
pub fn hotkey_matches(hotkey: &str, key: &str, modifiers: HotkeyModifiers) -> bool {
    let pad = key_name(key).and_then(|(name, _)| row_digit(name)).and_then(sharex_capture::input::number_pad_digit_down);
    hotkey_matches_with(hotkey, key, modifiers, pad)
}

/// [`hotkey_matches`] with whether a digit came from the number pad: `Some(true)` matches only `NumPad1`,
/// `Some(false)` only `D1`, and `None` (the platform can't tell) both.
fn hotkey_matches_with(hotkey: &str, key: &str, modifiers: HotkeyModifiers, pad: Option<bool>) -> bool {
    let Some(h) = Hotkey::parse(hotkey) else { return false };
    let Some((name, shifted)) = key_name(key) else { return false };
    let mut modifiers = modifiers;
    if shifted {
        modifiers.shift = true;
    }
    if h.modifiers != modifiers {
        return false;
    }
    // GPUI reports the number row and the number pad as the same digit; `pad` says which it was where it is known.
    let Some(digit) = row_digit(name) else { return h.key.eq_ignore_ascii_case(name) };
    let row = h.key.eq_ignore_ascii_case(name);
    let numpad = h.key.eq_ignore_ascii_case(&format!("NumPad{digit}"));
    match pad {
        Some(true) => numpad,
        Some(false) => row,
        None => row || numpad,
    }
}

/// Avalonia `Key` names have aliases (`Return` is `Enter`); this gives the one ShareX writes, or `None` for a name that
/// is not a key.
fn canonical_key(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "return" | "enter" => "Enter",
        "prior" | "pageup" => "PageUp",
        "next" | "pagedown" => "PageDown",
        "back" | "backspace" => "Back",
        "escape" | "esc" => "Escape",
        "capital" | "capslock" => "CapsLock",
        "oem3" | "oemtilde" => "OemTilde",
        "oemminus" => "OemMinus",
        "oemplus" => "OemPlus",
        "oem4" | "oemopenbrackets" => "OemOpenBrackets",
        "oem6" | "oemclosebrackets" => "OemCloseBrackets",
        "oem5" | "oempipe" => "OemPipe",
        "oem1" | "oemsemicolon" => "OemSemicolon",
        "oem7" | "oemquotes" => "OemQuotes",
        "oemcomma" => "OemComma",
        "oemperiod" => "OemPeriod",
        "oem2" | "oemquestion" => "OemQuestion",
        "none" | "" => return None,
        _ => {
            if lower.len() == 1 && lower.as_bytes()[0].is_ascii_alphabetic() {
                return Some(lower.to_ascii_uppercase());
            }
            if let Some(n) = lower.strip_prefix("numpad") {
                return Some(format!("NumPad{n}"));
            }
            if lower.len() == 2 && lower.starts_with('d') && lower.as_bytes()[1].is_ascii_digit() {
                return Some(lower.to_ascii_uppercase());
            }
            if lower.len() == 1 && lower.as_bytes()[0].is_ascii_digit() {
                return Some(format!("D{lower}"));
            }
            if lower.starts_with('f') && lower[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) {
                return Some(lower.to_ascii_uppercase());
            }
            // Other names (`Tab`, `Space`, `Home`, `Delete`, `Up`, ...): capitalized as Avalonia writes them.
            let mut c = lower.chars();
            let first = c.next()?.to_ascii_uppercase();
            return Some(std::iter::once(first).chain(c).collect());
        }
    };
    Some(canonical.into())
}

/// The Avalonia `Key` name of a GPUI key, and whether the key implies Shift (GPUI reports Shift+` as `~` with Shift
/// cleared).
fn key_name(key: &str) -> Option<(&'static str, bool)> {
    const LETTERS: [&str; 26] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"];
    const DIGITS: [&str; 10] = ["D0", "D1", "D2", "D3", "D4", "D5", "D6", "D7", "D8", "D9"];
    const NUMPAD: [&str; 10] = ["NumPad0", "NumPad1", "NumPad2", "NumPad3", "NumPad4", "NumPad5", "NumPad6", "NumPad7", "NumPad8", "NumPad9"];
    const F: [&str; 24] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24"];
    let lower = key.to_ascii_lowercase();
    let b = lower.as_bytes();
    if b.len() == 1 && b[0].is_ascii_lowercase() {
        return Some((LETTERS[(b[0] - b'a') as usize], false));
    }
    if b.len() == 1 && b[0].is_ascii_digit() {
        return Some((DIGITS[(b[0] - b'0') as usize], false));
    }
    if let Some(n) = lower.strip_prefix("numpad").and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < 10) {
        return Some((NUMPAD[n], false));
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some((F[n - 1], false));
    }
    Some(match lower.as_str() {
        "tab" => ("Tab", false),
        "space" => ("Space", false),
        "enter" => ("Enter", false),
        "backspace" => ("Back", false),
        "delete" => ("Delete", false),
        "insert" => ("Insert", false),
        "home" => ("Home", false),
        "end" => ("End", false),
        "pageup" => ("PageUp", false),
        "pagedown" => ("PageDown", false),
        "escape" => ("Escape", false),
        "up" => ("Up", false),
        "down" => ("Down", false),
        "left" => ("Left", false),
        "right" => ("Right", false),
        "`" => ("OemTilde", false),
        "~" => ("OemTilde", true),
        "-" => ("OemMinus", false),
        "_" => ("OemMinus", true),
        "=" => ("OemPlus", false),
        "+" => ("OemPlus", true),
        "[" => ("OemOpenBrackets", false),
        "{" => ("OemOpenBrackets", true),
        "]" => ("OemCloseBrackets", false),
        "}" => ("OemCloseBrackets", true),
        "\\" => ("OemPipe", false),
        "|" => ("OemPipe", true),
        ";" => ("OemSemicolon", false),
        ":" => ("OemSemicolon", true),
        "'" => ("OemQuotes", false),
        "\"" => ("OemQuotes", true),
        "," => ("OemComma", false),
        "<" => ("OemComma", true),
        "." => ("OemPeriod", false),
        ">" => ("OemPeriod", true),
        "/" => ("OemQuestion", false),
        "?" => ("OemQuestion", true),
        "!" => ("D1", true),
        "@" => ("D2", true),
        "#" => ("D3", true),
        "$" => ("D4", true),
        "%" => ("D5", true),
        "^" => ("D6", true),
        "&" => ("D7", true),
        "*" => ("D8", true),
        "(" => ("D9", true),
        ")" => ("D0", true),
        _ => return None,
    })
}

/// Whether a random `roll` picks the sunglasses emoji icon: one in ten.
fn sunglasses(roll: u64) -> bool {
    roll.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(id: &str) -> ToolbarItemOptions {
        ToolbarItemOptions { id: id.into(), ..Default::default() }
    }

    const NONE: HotkeyModifiers = HotkeyModifiers { control: false, shift: false, alt: false, meta: false };

    #[test]
    fn default_layout_has_every_item_in_order() {
        let layout = ToolbarLayout::editor(&[]);
        let ids: Vec<&str> = layout.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids.first(), Some(&"File"));
        assert_eq!(ids[1..4], ["Select", "Rectangle", "Ellipse"]);
        assert_eq!(ids.last(), Some(&"ImageEffects"));
        assert_eq!(ids.len(), DEFAULT_ITEMS.len());
        let select = layout.item(ItemKind::Builtin(ToolbarItem::Tool(EditorTool::Select))).unwrap();
        assert!(select.begin_group);
        let file = &layout.items[0];
        assert!(!file.hotkey_editable && !file.visibility_editable && file.hotkeys().is_empty());
    }

    #[test]
    fn saved_layout_keeps_its_order_and_inserts_missing_items_after_their_predecessor() {
        let mut ellipse = opt("Ellipse");
        ellipse.is_visible = false;
        let layout = ToolbarLayout::editor(&[opt("Rectangle"), ellipse, opt("File"), opt("Nope")]);
        let ids: Vec<&str> = layout.items.iter().map(|i| i.id.as_str()).collect();
        // Select follows File (its predecessor in the defaults); Line follows Ellipse.
        assert_eq!(ids[..6], ["Rectangle", "Ellipse", "Line", "Arrow", "Freehand", "Text"][..6]);
        assert!(ids.contains(&"Select"));
        let file_at = ids.iter().position(|i| *i == "File").unwrap();
        assert_eq!(ids[file_at + 1], "Select");
        assert!(!layout.items[1].visible);
        assert!(!ids.contains(&"Nope"));
        assert_eq!(ids.len(), DEFAULT_ITEMS.len());
    }

    #[test]
    fn secondary_hotkey_none_takes_the_default_numpad_key() {
        let mut r = opt("Rectangle");
        r.hotkey = "Q".into();
        let layout = ToolbarLayout::editor(&[r]);
        let rect = layout.items.iter().find(|i| i.id == "Rectangle").unwrap();
        assert_eq!(rect.hotkey, "Q");
        assert_eq!(rect.secondary_hotkey, "NumPad1");
        assert_eq!(rect.tooltip(), format!("{} (Q, NumPad1)", tr(s::ToolbarCustomizationItemViewModel_Rectangle)));
    }

    #[test]
    fn options_round_trip() {
        let mut layout = ToolbarLayout::editor(&[]);
        layout.items[3].begin_group = true;
        layout.items[3].spacer_width = 200;
        layout.items[3].show_spacer_line = false;
        let options = layout.to_options();
        assert_eq!(options[3].spacer_width, 200);
        let again = ToolbarLayout::editor(&options);
        assert_eq!(again.items[3].spacer_width, MAX_SPACER_WIDTH);
        assert!(!again.items[3].show_spacer_line);
        assert_eq!(again.items[3].spacer_margin(), (48, 48));
        // A spacer width without a group is not saved.
        assert_eq!(again.items[4].to_options().spacer_width, 0);
    }

    #[test]
    fn host_items_come_first_and_can_be_hidden_by_default() {
        let hosts = [
            HostItem { id: "RegionRectangle", name: s::ToolbarCustomizationItemViewModel_Rectangle, icon: "", hotkey: "Tab", secondary_hotkey: "NumPad0", visible_by_default: true, begin_group_by_default: false },
            HostItem { id: "RegionEllipse", name: s::ToolbarCustomizationItemViewModel_Ellipse, icon: "", hotkey: "", secondary_hotkey: "", visible_by_default: false, begin_group_by_default: false },
        ];
        let layout = ToolbarLayout::from_options(&[], &hosts);
        assert_eq!(layout.items[0].kind, ItemKind::Host("RegionRectangle"));
        assert!(!layout.items[1].visible);
        assert_eq!(layout.item_for_key("tab", NONE).map(|i| i.kind), Some(ItemKind::Host("RegionRectangle")));
        // A saved layout from before the host items existed gets them at the front.
        let layout = ToolbarLayout::from_options(&[opt("Select")], &hosts);
        assert_eq!(layout.items[0].id, "RegionRectangle");
        assert_eq!(layout.items[1].id, "RegionEllipse");
    }

    #[test]
    fn hotkeys_parse_format_and_match() {
        let h = Hotkey::parse(" ctrl + shift + r ").unwrap();
        assert_eq!(h.format(), "Ctrl+Shift+R");
        assert_eq!(normalize_hotkey("control+return"), "Ctrl+Enter");
        assert_eq!(normalize_hotkey("Foo+R"), "Foo+R");
        assert!(Hotkey::parse("").is_none());
        assert!(hotkey_matches("R", "r", NONE));
        assert!(!hotkey_matches("R", "r", HotkeyModifiers { control: true, ..NONE }));
        assert!(hotkey_matches("Ctrl+R", "r", HotkeyModifiers { control: true, ..NONE }));
        // Where the platform can't tell, a digit matches both; where it can, only the key that was pressed.
        assert!(hotkey_matches_with("NumPad1", "1", NONE, None));
        assert!(hotkey_matches_with("D1", "1", NONE, None));
        assert!(hotkey_matches_with("NumPad1", "1", NONE, Some(true)));
        assert!(!hotkey_matches_with("D1", "1", NONE, Some(true)));
        assert!(!hotkey_matches_with("NumPad1", "1", NONE, Some(false)));
        assert!(hotkey_matches_with("D1", "1", NONE, Some(false)));
        assert!(hotkey_matches("NumPad1", "numpad1", NONE));
        assert!(hotkey_matches("Tab", "tab", NONE));
        assert!(hotkey_matches("Shift+OemTilde", "~", NONE));
        assert!(hotkey_matches("OemTilde", "`", NONE));
        assert!(!hotkey_matches("OemTilde", "~", NONE));
        assert_eq!(Hotkey::from_keystroke("~", NONE).unwrap().format(), "Shift+OemTilde");
        assert!(Hotkey::from_keystroke("shift", NONE).is_none());
    }

    /// #1586: on macOS a tool hotkey saved as `Ctrl+R` runs with Cmd+R as well as with Control+R; a hotkey set to
    /// Cmd itself still matches as pressed and wins; elsewhere Cmd (the Windows key) is not Ctrl.
    #[test]
    fn a_ctrl_hotkey_runs_with_cmd_on_macos_only() {
        let with = |hotkeys: &[&str]| {
            let mut options: Vec<ToolbarItemOptions> = Vec::new();
            for (name, hotkey) in ["Rectangle", "Ellipse"].into_iter().zip(hotkeys) {
                let mut o = opt(name);
                o.hotkey = (*hotkey).to_string();
                options.push(o);
            }
            ToolbarLayout::editor(&options)
        };
        let key = |m: &gpui::Modifiers, layout: &ToolbarLayout, macos: bool| layout.item_for_keystroke_on("r", m, macos).map(|i| i.id.clone());
        let cmd = gpui::Modifiers { platform: true, ..Default::default() };
        let control = gpui::Modifiers { control: true, ..Default::default() };
        let ctrl_r = with(&["Ctrl+R", ""]);
        assert_eq!(key(&control, &ctrl_r, true).as_deref(), Some("Rectangle"));
        assert_eq!(key(&cmd, &ctrl_r, true).as_deref(), Some("Rectangle"), "Cmd+R runs a Ctrl+R hotkey on macOS");
        assert_eq!(key(&cmd, &ctrl_r, false), None, "the Windows key is not Ctrl elsewhere");
        // Cmd with Shift is not Ctrl alone.
        let cmd_shift = gpui::Modifiers { platform: true, shift: true, ..Default::default() };
        assert_eq!(key(&cmd_shift, &ctrl_r, true), None);
        // A hotkey set to Cmd itself matches as pressed, and wins over a Ctrl hotkey the same press reads as.
        let both = with(&["Ctrl+R", "Meta+R"]);
        assert_eq!(key(&cmd, &both, true).as_deref(), Some("Ellipse"));
        assert_eq!(key(&control, &both, true).as_deref(), Some("Rectangle"));
        assert_eq!(key(&cmd, &with(&["", "Meta+R"]), true).as_deref(), Some("Ellipse"));
        assert_eq!(HotkeyModifiers::cmd_as_ctrl_on(&cmd, true), HotkeyModifiers { control: true, ..NONE });
        assert_eq!(HotkeyModifiers::cmd_as_ctrl_on(&cmd, false), HotkeyModifiers { meta: true, ..NONE });
    }

    #[test]
    fn hidden_items_keep_their_hotkeys() {
        let mut blur = opt("Blur");
        blur.is_visible = false;
        blur.hotkey = "B".into();
        let layout = ToolbarLayout::editor(&[blur]);
        assert_eq!(layout.item_for_key("b", NONE).and_then(|i| i.kind.tool()), Some(EditorTool::Blur));
        // Its secondary hotkey, NumPad8 (the number-row 8 is another key where the platform can tell them apart).
        assert_eq!(layout.item_for_key("numpad8", NONE).and_then(|i| i.kind.tool()), Some(EditorTool::Blur));
    }
}

#[cfg(test)]
mod emoji_icon_tests {
    use super::*;

    #[test]
    fn sunglasses_are_one_in_ten() {
        assert_eq!((0..1000u64).filter(|&r| sunglasses(r)).count(), 100);
        // Over many editors, about one in ten.
        let shown = (0..2000).filter(|_| ToolbarLayout::editor(&[]).with_emoji_easter_egg().items.iter().any(|i| i.icon == sharex_icons::image_editor::EMOJI_SUNGLASSES)).count();
        assert!((100..=300).contains(&shown), "{shown} of 2000");
    }
}
