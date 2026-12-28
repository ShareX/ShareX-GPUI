//! `CommandRegistry` and `EditorCommands.BuildMenu` without a window: every menu and keyboard command with its text
//! and default key gestures, the gestures parsed, shown and matched as Avalonia's `KeyGesture` does, and the main
//! menu's tree. What each command does lives with the window (`window.rs`) and its parts.

mod table;

use sharex_l10n::{photo_editor as s, tr, Key};
use sharex_photo_editor::text::TextAntiAlias;
use sharex_photo_editor::AdjustmentKind;
use std::sync::OnceLock;

/// A command's menu text: a string of the catalog, or a literal (`"100%"`).
#[derive(Clone, Copy, Debug)]
pub enum Label {
    Key(Key),
    Text(&'static str),
}

/// A command as `R(id, text, gesture, ...)` registers it.
#[derive(Clone, Copy, Debug)]
pub struct CommandDef {
    pub id: &'static str,
    pub label: Label,
    /// The default key gestures, comma separated (`"Ctrl+Shift+Z, Ctrl+Y"`).
    pub gesture: Option<&'static str>,
}

/// A registered command (`EditorCommand`): its id, its text with any access key marker removed, its gestures.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: String,
    pub text: String,
    pub gesture: Option<String>,
}

/// `AdjustmentMenu`: the Image > Adjustments kinds with their gestures.
pub const ADJUSTMENT_MENU: &[(AdjustmentKind, Option<&str>)] = &[
    (AdjustmentKind::BrightnessContrast, None),
    (AdjustmentKind::Levels, Some("Ctrl+L")),
    (AdjustmentKind::Curves, Some("Ctrl+M")),
    (AdjustmentKind::Exposure, None),
    (AdjustmentKind::Vibrance, None),
    (AdjustmentKind::HueSaturation, Some("Ctrl+U")),
    (AdjustmentKind::ColorBalance, Some("Ctrl+B")),
    (AdjustmentKind::BlackAndWhite, Some("Ctrl+Shift+Alt+B")),
    (AdjustmentKind::PhotoFilter, None),
    (AdjustmentKind::ChannelMixer, None),
    (AdjustmentKind::ColorLookup, None),
    (AdjustmentKind::Invert, Some("Ctrl+I")),
    (AdjustmentKind::Posterize, None),
    (AdjustmentKind::Threshold, None),
    (AdjustmentKind::GradientMap, None),
    (AdjustmentKind::SelectiveColor, None),
    (AdjustmentKind::HdrToning, None),
    (AdjustmentKind::Desaturate, Some("Ctrl+Shift+U")),
    (AdjustmentKind::MatchColor, None),
    (AdjustmentKind::ReplaceColor, None),
];

/// `AdjustmentLayerGroups`: the New Adjustment Layer menu's kinds, in its groups.
pub const ADJUSTMENT_LAYER_GROUPS: &[&[AdjustmentKind]] = &[
    &[AdjustmentKind::BrightnessContrast, AdjustmentKind::Levels, AdjustmentKind::Curves, AdjustmentKind::Exposure],
    &[
        AdjustmentKind::Vibrance,
        AdjustmentKind::HueSaturation,
        AdjustmentKind::ColorBalance,
        AdjustmentKind::BlackAndWhite,
        AdjustmentKind::PhotoFilter,
        AdjustmentKind::ChannelMixer,
        AdjustmentKind::ColorLookup,
    ],
    &[AdjustmentKind::Invert, AdjustmentKind::Posterize, AdjustmentKind::Threshold, AdjustmentKind::GradientMap, AdjustmentKind::SelectiveColor, AdjustmentKind::Desaturate],
];

/// `PanelIds`: the panels the Window menu toggles, with their titles.
pub const PANEL_IDS: &[(&str, Key)] = &[
    ("adjustments", s::EditorCommands_Adjustments),
    ("brushes", s::EditorCommands_Brushes),
    ("channels", s::EditorCommands_Channels),
    ("color", s::EditorCommands_Color),
    ("history", s::EditorCommands_History),
    ("info", s::EditorCommands_Info),
    ("layers", s::EditorCommands_Layers),
    ("navigator", s::EditorCommands_Navigator),
    ("paths", s::EditorCommands_Paths),
    ("properties", s::EditorCommands_Properties),
    ("swatches", s::EditorCommands_Swatches),
];

const ANTI_ALIAS: &[(TextAntiAlias, &str, Key)] = &[
    (TextAntiAlias::None, "None", s::Enum_TextAntiAlias_None),
    (TextAntiAlias::Sharp, "Sharp", s::Enum_TextAntiAlias_Sharp),
    (TextAntiAlias::Crisp, "Crisp", s::Enum_TextAntiAlias_Crisp),
    (TextAntiAlias::Strong, "Strong", s::Enum_TextAntiAlias_Strong),
    (TextAntiAlias::Smooth, "Smooth", s::Enum_TextAntiAlias_Smooth),
];

/// The `AdjustmentKind` member's name, as C# builds the ids from it (`$"image.adjust.{kind}"`).
pub fn kind_id(kind: AdjustmentKind) -> String {
    format!("{kind:?}")
}

/// The text anti-alias mode of a `type.aa.{mode}` command.
pub fn anti_alias_of(id: &str) -> Option<TextAntiAlias> {
    let name = id.strip_prefix("type.aa.")?;
    ANTI_ALIAS.iter().find(|(_, n, _)| *n == name).map(|(m, _, _)| *m)
}

/// Every command in the order `RegisterAll` registers them, which is the order shortcuts are matched in.
pub fn all() -> &'static [Command] {
    static ALL: OnceLock<Vec<Command>> = OnceLock::new();
    ALL.get_or_init(build)
}

/// `CommandRegistry.Get`.
pub fn get(id: &str) -> Option<&'static Command> {
    all().iter().find(|c| c.id == id)
}

fn build() -> Vec<Command> {
    let from = |d: &CommandDef| Command {
        id: d.id.to_string(),
        text: crate::window::access_text(match d.label {
            Label::Key(k) => tr(k),
            Label::Text(t) => t,
        })
        .0,
        gesture: d.gesture.map(str::to_string),
    };
    let mut out: Vec<Command> = Vec::new();
    // `RegisterEdit` ends with these, though their ids belong to other menus.
    const EDIT_EXTRAS: [&str; 4] = ["color.swap", "color.reset", "select.quickMask", "view.screenMode"];
    let own = |d: &&CommandDef| !EDIT_EXTRAS.contains(&d.id);
    let push_file = |prefix: &str, out: &mut Vec<Command>| {
        for d in table::TABLE.iter().filter(own).filter(|d| prefix_of(d.id) == prefix) {
            out.push(from(d));
        }
    };
    // `RegisterFile`, `RegisterEdit`, `RegisterImage` (with the adjustments after the grayscale mode, before Equalize),
    // `RegisterLayer` (the adjustment layers after the fill layers), `RegisterType`, `RegisterSelect`, `RegisterFilter`
    // (the filters after Convert for Smart Filters), `RegisterView`, `RegisterWindow` (the panels first).
    push_file("file", &mut out);
    push_file("edit", &mut out);
    for id in EDIT_EXTRAS {
        out.extend(table::TABLE.iter().filter(|d| d.id == id).map(from));
    }
    for d in table::TABLE.iter().filter(|d| prefix_of(d.id) == "image") {
        out.push(from(d));
        if d.id == "image.mode.grayscale" {
            for (kind, gesture) in ADJUSTMENT_MENU {
                let immediate = matches!(kind, AdjustmentKind::Invert | AdjustmentKind::Desaturate);
                out.push(Command {
                    id: format!("image.adjust.{}", kind_id(*kind)),
                    text: format!("{}{}", kind.name(), if immediate { "" } else { "..." }),
                    gesture: gesture.map(str::to_string),
                });
            }
        }
    }
    for d in table::TABLE.iter().filter(|d| prefix_of(d.id) == "layer") {
        out.push(from(d));
        if d.id == "layer.fill.pattern" {
            for kind in ADJUSTMENT_LAYER_GROUPS.iter().flat_map(|g| g.iter()) {
                out.push(Command { id: format!("layer.adjust.{}", kind_id(*kind)), text: format!("{}...", kind.name()), gesture: None });
            }
        }
    }
    for d in table::TABLE.iter().filter(|d| prefix_of(d.id) == "type") {
        out.push(from(d));
        if d.id == "type.vertical" {
            for (_, name, key) in ANTI_ALIAS {
                out.push(Command { id: format!("type.aa.{name}"), text: tr(*key).to_string(), gesture: None });
            }
        }
    }
    for d in table::TABLE.iter().filter(own).filter(|d| matches!(prefix_of(d.id), "select" | "paths")) {
        out.push(from(d));
    }
    for d in table::TABLE.iter().filter(|d| prefix_of(d.id) == "filter") {
        out.push(from(d));
        if d.id == "filter.convertSmart" {
            for f in sharex_photo_editor::imaging::filters::all() {
                out.push(Command {
                    id: format!("filter.{}.{}", f.category, f.name),
                    text: format!("{}{}", f.display_name(), if f.parameters.is_empty() { "" } else { "..." }),
                    gesture: None,
                });
            }
        }
    }
    for d in table::TABLE.iter().filter(own).filter(|d| prefix_of(d.id) == "view") {
        out.push(from(d));
    }
    for (id, key) in PANEL_IDS {
        let gesture = match *id {
            "brushes" => Some("F5"),
            "color" => Some("F6"),
            "layers" => Some("F7"),
            "info" => Some("F8"),
            _ => None,
        };
        out.push(Command { id: format!("window.panel.{id}"), text: tr(*key).to_string(), gesture: gesture.map(str::to_string) });
    }
    for d in table::TABLE.iter().filter(|d| prefix_of(d.id) == "window") {
        out.push(from(d));
    }
    out
}

fn prefix_of(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// A key gesture (`KeyGesture`): its modifiers and its key, by Avalonia's `Key` name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gesture {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    pub key: String,
}

/// `KeyGesture.Parse` of one gesture (`"Ctrl+Shift+OemPlus"`); `None` for text it can't read.
pub fn parse(text: &str) -> Option<Gesture> {
    let parts: Vec<&str> = text.trim().split('+').map(str::trim).collect();
    let (key, modifiers) = parts.split_last()?;
    if key.is_empty() {
        return None;
    }
    let mut g = Gesture { ctrl: false, shift: false, alt: false, meta: false, key: key.to_string() };
    for m in modifiers {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => g.ctrl = true,
            "shift" => g.shift = true,
            "alt" => g.alt = true,
            "meta" | "cmd" | "win" => g.meta = true,
            _ => return None,
        }
    }
    Some(g)
}

/// `CommandRegistry.ParseGesture`: the first gesture of a comma separated list, as the menu shows it.
pub fn first(text: &str) -> Option<Gesture> {
    parse(text.split(',').next()?)
}

/// `KeyGesture.ToString("p")` with Avalonia's common key overrides (Windows and Linux): Ctrl, Shift, Alt, Meta, then
/// the key.
pub fn display(g: &Gesture) -> String {
    with_modifiers(g, &format_key(&g.key))
}

/// `KeyGesture.ToString()` (the invariant format): the modifiers, then the key by its `Key` name, as a gesture is
/// stored in the settings and read back by [`parse`].
pub fn invariant(g: &Gesture) -> String {
    with_modifiers(g, &g.key)
}

/// `key` after the gesture's modifiers, in Avalonia's order.
fn with_modifiers(g: &Gesture, key: &str) -> String {
    let modifiers = [(g.ctrl, "Ctrl"), (g.shift, "Shift"), (g.alt, "Alt"), (g.meta, "Cmd")];
    let mut parts: Vec<&str> = modifiers.into_iter().filter(|(held, _)| *held).map(|(_, name)| name).collect();
    parts.push(key);
    parts.join("+")
}

/// `KeyGestureFormatInfo.FormatKey` with `s_commonKeyOverrides`.
fn format_key(key: &str) -> String {
    let common = match key {
        "Add" | "OemPlus" => "+",
        "Decimal" | "OemPeriod" => ".",
        "Divide" | "OemQuestion" | "Separator" => "/",
        "Multiply" => "*",
        "OemBackslash" => "\\",
        "OemCloseBrackets" => "]",
        "OemComma" => ",",
        "OemMinus" | "Subtract" => "-",
        "OemOpenBrackets" => "[",
        "OemPipe" => "|",
        "OemQuotes" => "\"",
        "OemSemicolon" => ";",
        "OemTilde" => "`",
        "Back" => "Backspace",
        "Down" => "Down Arrow",
        "Left" => "Left Arrow",
        "Right" => "Right Arrow",
        "Up" => "Up Arrow",
        _ => "",
    };
    if !common.is_empty() {
        return common.to_string();
    }
    match key.strip_prefix('D') {
        Some(digit) if digit.len() == 1 && digit.chars().all(|c| c.is_ascii_digit()) => digit.to_string(),
        _ => key.to_string(),
    }
}

/// The GPUI key name of an Avalonia `Key` (by any of its names), for matching a keystroke. GPUI names the number pad's
/// digits as the number row's.
pub fn gpui_key(key: &str) -> String {
    let mapped = match key {
        "OemPlus" => "=",
        "OemMinus" => "-",
        "OemComma" => ",",
        "OemPeriod" | "Decimal" => ".",
        "OemQuestion" | "Oem2" => "/",
        "OemSemicolon" | "Oem1" => ";",
        "OemQuotes" | "Oem7" => "'",
        "OemOpenBrackets" | "Oem4" => "[",
        "OemCloseBrackets" | "Oem6" => "]",
        // C# records a US keyboard's backslash key as `OemPipe`; the default gestures say `OemBackslash`.
        "OemBackslash" | "Oem102" | "OemPipe" | "Oem5" => "\\",
        "OemTilde" | "Oem3" => "`",
        "Prior" => "pageup",
        "Next" => "pagedown",
        "Add" => "+",
        "Subtract" => "-",
        "Multiply" => "*",
        "Divide" => "/",
        "Back" => "backspace",
        "Delete" => "delete",
        "Tab" => "tab",
        "Space" => "space",
        "Enter" | "Return" => "enter",
        "Escape" => "escape",
        _ => "",
    };
    if !mapped.is_empty() {
        return mapped.to_string();
    }
    match key.strip_prefix("NumPad").or_else(|| key.strip_prefix('D')) {
        Some(digit) if digit.len() == 1 && digit.chars().all(|c| c.is_ascii_digit()) => digit.to_string(),
        _ => key.to_ascii_lowercase(),
    }
}

/// Whether a keystroke is the gesture: the same key and exactly the same modifiers (`gesture.KeyModifiers ==
/// modifiers`).
pub fn matches(g: &Gesture, key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool) -> bool {
    g.ctrl == ctrl && g.shift == shift && g.alt == alt && g.meta == meta && (gpui_key(&g.key) == key || keypad_key(&g.key) == Some(key))
}

/// The name X11 and Wayland give a keypad key of Avalonia's (GPUI uses the keysym's: `KP_Add` is `add`).
fn keypad_key(key: &str) -> Option<&'static str> {
    match key {
        "Add" => Some("add"),
        "Subtract" => Some("subtract"),
        "Multiply" => Some("multiply"),
        "Divide" => Some("divide"),
        "Decimal" => Some("decimal"),
        _ => None,
    }
}

/// `CommandRegistry.GetGesture`: the user's gesture for a command (an empty one removes it), else its default.
pub fn gesture_of<'a>(command: &'a Command, shortcuts: &'a std::collections::BTreeMap<String, String>) -> Option<&'a str> {
    match shortcuts.get(&command.id) {
        Some(custom) => (!custom.trim().is_empty()).then_some(custom.as_str()),
        None => command.gesture.as_deref(),
    }
}

/// [`find_by`] with the keystroke to match.
#[cfg(test)]
pub fn find(key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool, shortcuts: &std::collections::BTreeMap<String, String>) -> Option<&'static Command> {
    find_by(shortcuts, |g| matches(g, key, ctrl, shift, alt, meta))
}

/// `CommandRegistry.Match`: the first command, in registration order, one of whose gestures passes `test`.
pub fn find_by(shortcuts: &std::collections::BTreeMap<String, String>, test: impl Fn(&Gesture) -> bool) -> Option<&'static Command> {
    all().iter().find(|c| gesture_of(c, shortcuts).is_some_and(|text| text.split(',').filter_map(parse).any(|g| test(&g))))
}

/// A node of the main menu (`MenuNode`).
#[derive(Clone, Debug, PartialEq)]
pub enum MenuNode {
    Command(String),
    Separator,
    Submenu { header: String, children: Vec<MenuNode>, dynamic: Option<Dynamic> },
}

/// A submenu's items that are made when it opens (`MenuNode.Dynamic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dynamic {
    /// File > Open Recent.
    RecentFiles,
    /// Filter > Effects Library.
    EffectsLibrary,
    /// The Window menu's open documents.
    Documents,
}

fn c(id: &str) -> MenuNode {
    MenuNode::Command(id.to_string())
}

fn sub(header: Key, children: Vec<MenuNode>) -> MenuNode {
    MenuNode::Submenu { header: crate::window::access_text(tr(header)).0, children, dynamic: None }
}

/// The main menu's headers, as the menu bar shows them (`EditorCommands_Menu*`).
pub const MENU_HEADERS: [Key; 9] = [
    s::EditorCommands_MenuFile,
    s::EditorCommands_MenuEdit,
    s::EditorCommands_MenuImage,
    s::EditorCommands_MenuLayer,
    s::EditorCommands_MenuType,
    s::EditorCommands_MenuSelect,
    s::EditorCommands_MenuFilter,
    s::EditorCommands_MenuView,
    s::EditorCommands_MenuWindow,
];

/// `BuildMenu`: the main menu's nine menus.
pub fn main_menu() -> Vec<MenuNode> {
    use MenuNode::Separator as S;
    let adjust = |k: AdjustmentKind| c(&format!("image.adjust.{}", kind_id(k)));
    let ids = |list: &[&str]| list.iter().map(|id| c(id)).collect::<Vec<_>>();
    let mut menus = Vec::new();
    let mut file = ids(&["file.new", "file.open"]);
    file.push(MenuNode::Submenu { header: crate::window::access_text(tr(s::EditorCommands_OpenRecent)).0, children: Vec::new(), dynamic: Some(Dynamic::RecentFiles) });
    file.push(S);
    file.extend(ids(&["file.newFromClipboard", "file.newFromRegion", "file.newFromScreen"]));
    file.push(S);
    file.extend(ids(&["file.close", "file.closeAll", "file.save", "file.saveAs", "file.saveCopy", "file.revert"]));
    file.push(S);
    file.push(sub(s::EditorCommands_Export, vec![c("file.quickExport"), c("file.exportAs"), S, c("file.exportSlices"), c("file.exportLayers")]));
    file.extend([c("file.place"), S]);
    file.push(sub(s::EditorCommands_ShareWithShareX, ids(&["file.runTasks", "file.upload", "file.pin"])));
    file.extend([c("file.print"), S, c("file.exit")]);
    menus.push(sub(s::EditorCommands_MenuFile, file));

    let mut edit = ids(&["edit.undo", "edit.redo", "edit.stepBackward", "edit.stepForward"]);
    edit.extend([S, c("edit.fade"), S]);
    edit.extend(ids(&["edit.cut", "edit.copy", "edit.copyMerged", "edit.paste"]));
    edit.push(sub(s::EditorCommands_PasteSpecial, ids(&["edit.pasteInPlace", "edit.pasteInto", "edit.pasteNew"])));
    edit.extend([c("edit.clear"), S, c("edit.fill"), c("edit.stroke"), c("edit.contentAwareFill"), S, c("edit.freeTransform")]);
    edit.push(sub(
        s::EditorCommands_Transform,
        vec![
            c("edit.transform.again"),
            S,
            c("edit.transform.scale"),
            c("edit.transform.rotate"),
            c("edit.transform.skew"),
            c("edit.transform.distort"),
            c("edit.transform.perspective"),
            S,
            c("edit.transform.rotate180"),
            c("edit.transform.rotate90cw"),
            c("edit.transform.rotate90ccw"),
            S,
            c("edit.transform.flipH"),
            c("edit.transform.flipV"),
        ],
    ));
    edit.extend([S, c("edit.defineBrush"), c("edit.definePattern"), c("edit.defineShape"), S]);
    edit.push(sub(s::EditorCommands_Purge, ids(&["edit.purge.history", "edit.purge.clipboard"])));
    edit.extend([S, c("edit.toolbar"), c("edit.shortcuts"), c("edit.preferences")]);
    menus.push(sub(s::EditorCommands_MenuEdit, edit));

    use AdjustmentKind as K;
    let adjustments = vec![
        adjust(K::BrightnessContrast),
        adjust(K::Levels),
        adjust(K::Curves),
        adjust(K::Exposure),
        S,
        adjust(K::Vibrance),
        adjust(K::HueSaturation),
        adjust(K::ColorBalance),
        adjust(K::BlackAndWhite),
        adjust(K::PhotoFilter),
        adjust(K::ChannelMixer),
        adjust(K::ColorLookup),
        S,
        adjust(K::Invert),
        adjust(K::Posterize),
        adjust(K::Threshold),
        adjust(K::GradientMap),
        adjust(K::SelectiveColor),
        S,
        c("image.adjust.shadowsHighlights"),
        adjust(K::HdrToning),
        S,
        adjust(K::Desaturate),
        adjust(K::MatchColor),
        adjust(K::ReplaceColor),
        c("image.adjust.equalize"),
    ];
    let mut image = vec![sub(s::EditorCommands_Mode, vec![c("image.mode.grayscale")]), S, sub(s::EditorCommands_Adjustments, adjustments), S];
    image.extend(ids(&["image.autoTone", "image.autoContrast", "image.autoColor"]));
    image.extend([S, c("image.imageSize"), c("image.canvasSize")]);
    image.push(sub(
        s::EditorCommands_ImageRotation,
        vec![c("image.rotate180"), c("image.rotate90cw"), c("image.rotate90ccw"), c("image.rotateArbitrary"), S, c("image.flipH"), c("image.flipV")],
    ));
    image.extend([c("image.crop"), c("image.trim"), c("image.revealAll"), S, c("image.duplicate")]);
    menus.push(sub(s::EditorCommands_MenuImage, image));

    let mut adjustment_layers = Vec::new();
    for (i, group) in ADJUSTMENT_LAYER_GROUPS.iter().enumerate() {
        if i > 0 {
            adjustment_layers.push(S);
        }
        adjustment_layers.extend(group.iter().map(|k| c(&format!("layer.adjust.{}", kind_id(*k)))));
    }
    let layer = vec![
        sub(s::EditorCommands_New, vec![c("layer.new"), c("layer.newGroup"), S, c("layer.fromBackground"), c("layer.toBackground"), S, c("layer.newViaCopy"), c("layer.newViaCut")]),
        c("layer.duplicate"),
        c("layer.delete"),
        c("layer.rename"),
        S,
        sub(s::EditorCommands_LayerStyle, vec![c("layer.style"), S, c("layer.style.copy"), c("layer.style.paste"), c("layer.style.clear"), c("layer.rasterizeStyle")]),
        sub(s::EditorCommands_NewFillLayer, ids(&["layer.fill.solid", "layer.fill.gradient", "layer.fill.pattern"])),
        sub(s::EditorCommands_NewAdjustmentLayer, adjustment_layers),
        S,
        sub(
            s::EditorCommands_LayerMask,
            vec![
                c("layer.mask.revealAll"),
                c("layer.mask.hideAll"),
                c("layer.mask.revealSelection"),
                c("layer.mask.hideSelection"),
                c("layer.mask.fromTransparency"),
                S,
                c("layer.mask.delete"),
                c("layer.mask.apply"),
                S,
                c("layer.mask.toggle"),
                c("layer.mask.edit"),
            ],
        ),
        c("layer.clip"),
        S,
        sub(s::EditorCommands_SmartObjects, ids(&["layer.smart.convert", "layer.rasterize"])),
        c("layer.rasterize"),
        S,
        c("layer.group"),
        c("layer.ungroup"),
        c("layer.hide"),
        S,
        sub(s::EditorCommands_Arrange, ids(&["layer.arrange.front", "layer.arrange.forward", "layer.arrange.backward", "layer.arrange.back"])),
        sub(
            s::EditorCommands_Align,
            vec![c("layer.align.left"), c("layer.align.hcenter"), c("layer.align.right"), S, c("layer.align.top"), c("layer.align.vcenter"), c("layer.align.bottom")],
        ),
        c("layer.lock"),
        c("layer.link"),
        S,
        c("layer.mergeDown"),
        c("layer.mergeVisible"),
        c("layer.stampVisible"),
        c("layer.flatten"),
    ];
    menus.push(sub(s::EditorCommands_MenuLayer, layer));

    let anti_alias = ANTI_ALIAS.iter().map(|(_, name, _)| c(&format!("type.aa.{name}"))).collect();
    let type_menu = vec![
        sub(s::EditorCommands_Orientation, ids(&["type.horizontal", "type.vertical"])),
        sub(s::EditorCommands_AntiAlias, anti_alias),
        c("type.sizeUp"),
        c("type.sizeDown"),
        S,
        c("type.createWorkPath"),
        c("type.convertToShape"),
        c("type.rasterize"),
    ];
    menus.push(sub(s::EditorCommands_MenuType, type_menu));

    let mut select = ids(&["select.all", "select.deselect", "select.reselect", "select.inverse"]);
    select.extend([S, c("select.allLayers"), S, c("select.colorRange"), c("select.subject"), S, c("select.selectAndMask")]);
    select.push(sub(s::EditorCommands_Modify, ids(&["select.modify.border", "select.modify.smooth", "select.modify.expand", "select.modify.contract", "select.modify.feather"])));
    select.extend([S, c("select.grow"), c("select.similar"), S, c("select.transform"), S, c("select.quickMask"), S, c("select.load"), c("select.save"), c("paths.fromSelection")]);
    menus.push(sub(s::EditorCommands_MenuSelect, select));

    // `FilterCategoryNodes`: the filters grouped by category, in the order the categories first appear.
    let mut filter = vec![c("filter.last"), S, c("filter.convertSmart"), S];
    let mut categories: Vec<&str> = Vec::new();
    for f in sharex_photo_editor::imaging::filters::all() {
        if !categories.contains(&f.category) {
            categories.push(f.category);
        }
    }
    for category in categories {
        let children = sharex_photo_editor::imaging::filters::all().iter().filter(|f| f.category == category).map(|f| c(&format!("filter.{}.{}", f.category, f.name))).collect();
        filter.push(MenuNode::Submenu { header: sharex_photo_editor::imaging::filters::category_name(category).to_string(), children, dynamic: None });
    }
    filter.push(S);
    menus.push(MenuNode::Submenu { header: crate::window::access_text(tr(s::EditorCommands_MenuFilter)).0, children: filter, dynamic: Some(Dynamic::EffectsLibrary) });

    let mut view = ids(&["view.zoomIn", "view.zoomOut", "view.fit", "view.fill", "view.100", "view.200", "view.resetRotation"]);
    view.push(S);
    view.push(sub(s::EditorCommands_Channel, ids(&["view.channel.rgb", "view.channel.red", "view.channel.green", "view.channel.blue"])));
    view.extend([c("view.screenMode"), S, c("view.extras")]);
    view.push(sub(
        s::EditorCommands_Show,
        ids(&["view.show.selection", "view.show.grid", "view.show.guides", "view.show.slices", "view.show.notes", "view.show.count", "view.show.pixelGrid"]),
    ));
    view.extend([S, c("view.rulers"), S, c("view.snap")]);
    view.push(sub(s::EditorCommands_SnapTo, ids(&["view.snap.guides", "view.snap.grid", "view.snap.document"])));
    view.extend([S, c("view.lockGuides"), c("view.clearGuides"), c("view.newGuide"), c("view.newGuideLayout"), c("view.guidesFromShape")]);
    menus.push(sub(s::EditorCommands_MenuView, view));

    let mut window = vec![sub(s::EditorCommands_Workspace, ids(&["window.workspace.reset", "window.workspace.save"])), S];
    window.extend(PANEL_IDS.iter().map(|(id, _)| c(&format!("window.panel.{id}"))));
    window.extend([S, c("window.options"), c("window.tools"), c("window.toolsTwoColumns"), c("window.dock"), S, c("window.nextDocument"), c("window.previousDocument"), S]);
    menus.push(MenuNode::Submenu { header: crate::window::access_text(tr(s::EditorCommands_MenuWindow)).0, children: window, dynamic: Some(Dynamic::Documents) });
    menus
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn a_gesture_recorded_by_the_c_sharp_editor_matches_its_key() {
        let fires = |text: &str, key: &str| matches(&parse(text).unwrap(), key, true, false, false, false);
        for (name, key) in [("OemPipe", "\\"), ("OemBackslash", "\\"), ("NumPad5", "5"), ("D5", "5"), ("Decimal", "."), ("Decimal", "decimal"), ("Next", "pagedown"), ("Oem3", "`")] {
            assert!(fires(&format!("Ctrl+{name}"), key), "{name}");
        }
    }

    #[test]
    fn every_menu_command_is_registered() {
        fn walk(nodes: &[MenuNode], missing: &mut Vec<String>) {
            for n in nodes {
                match n {
                    MenuNode::Command(id) if get(id).is_none() => missing.push(id.clone()),
                    MenuNode::Submenu { children, .. } => walk(children, missing),
                    _ => {}
                }
            }
        }
        let mut missing = Vec::new();
        walk(&main_menu(), &mut missing);
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(main_menu().len(), 9);
    }

    #[test]
    fn ids_are_unique_and_loops_are_in() {
        let mut ids: Vec<&str> = all().iter().map(|c| c.id.as_str()).collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), total);
        assert_eq!(get("image.adjust.Levels").and_then(|c| c.gesture.as_deref()), Some("Ctrl+L"));
        assert!(get("image.adjust.Invert").is_some_and(|c| !c.text.ends_with("...")));
        assert!(get("layer.adjust.Curves").is_some_and(|c| c.text.ends_with("...")));
        assert_eq!(get("window.panel.layers").and_then(|c| c.gesture.as_deref()), Some("F7"));
        assert!(get("type.aa.Smooth").is_some());
        assert_eq!(anti_alias_of("type.aa.Crisp"), Some(TextAntiAlias::Crisp));
        // RegisterEdit's extras stay with Edit's commands.
        let pos = |id: &str| all().iter().position(|c| c.id == id).unwrap();
        assert!(pos("color.swap") > pos("edit.toolbar") && pos("color.swap") < pos("image.mode.grayscale"));
    }

    #[test]
    fn gestures_show_as_avalonia_formats_them() {
        let show = |t: &str| display(&first(t).unwrap());
        assert_eq!(show("Ctrl+OemPlus, Ctrl+Add"), "Ctrl++");
        assert_eq!(show("Ctrl+OemMinus"), "Ctrl+-");
        assert_eq!(show("Ctrl+D0"), "Ctrl+0");
        assert_eq!(show("Ctrl+Shift+OemSemicolon"), "Ctrl+Shift+;");
        assert_eq!(show("Ctrl+Alt+OemSemicolon"), "Ctrl+Alt+;");
        assert_eq!(show("Ctrl+Shift+Alt+Z"), "Ctrl+Shift+Alt+Z");
        assert_eq!(show("Alt+Back"), "Alt+Backspace");
        assert_eq!(show("Ctrl+OemQuotes"), "Ctrl+\"");
        assert_eq!(show("F12"), "F12");
        assert_eq!(show("Delete, Back"), "Delete");
        assert!(parse("Ctrl+").is_none() && parse("Hyper+A").is_none());
    }

    #[test]
    fn keystrokes_match_the_first_registered_command() {
        let none = BTreeMap::new();
        assert_eq!(find("z", true, false, false, false, &none).map(|c| c.id.as_str()), Some("edit.undo"));
        assert_eq!(find("z", true, true, false, false, &none).map(|c| c.id.as_str()), Some("edit.redo"));
        assert_eq!(find("y", true, false, false, false, &none).map(|c| c.id.as_str()), Some("edit.redo"));
        assert_eq!(find("=", true, false, false, false, &none).map(|c| c.id.as_str()), Some("view.zoomIn"));
        assert_eq!(find("0", true, false, false, false, &none).map(|c| c.id.as_str()), Some("view.fit"));
        assert_eq!(find("f7", false, false, false, false, &none).map(|c| c.id.as_str()), Some("window.panel.layers"));
        // Exactly the gesture's modifiers.
        assert_eq!(find("z", true, false, true, false, &none).map(|c| c.id.as_str()), Some("edit.stepBackward"));
        // A user's gesture replaces the default, an empty one removes it.
        let mut custom = BTreeMap::new();
        custom.insert("edit.undo".to_string(), "Ctrl+Alt+U".to_string());
        assert_eq!(find("u", true, false, true, false, &custom).map(|c| c.id.as_str()), Some("edit.undo"));
        assert!(find("z", true, false, false, false, &custom).is_none_or(|c| c.id != "edit.undo"));
        custom.insert("edit.undo".to_string(), " ".to_string());
        assert_eq!(gesture_of(get("edit.undo").unwrap(), &custom), None);
    }
}
