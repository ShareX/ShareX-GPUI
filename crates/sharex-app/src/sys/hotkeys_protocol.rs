//! Pure protocol helpers for Wayland `org.freedesktop.portal.GlobalShortcuts` and Hyprland's
//! compositor binding sync: XDG Shortcuts trigger formatting, Hyprland key/modifier mapping, JSON
//! response parsing and collision detection. Kept I/O-free so tests run on every platform.

use sharex_core::HotkeyInfo;

/// One configured hotkey sent to the Wayland portal worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalShortcut {
    /// Stable portal shortcut ID (e.g. `sharex-RectangleRegion`).
    pub id: String,
    /// Index in `AppState::hotkeys.hotkeys`.
    pub index: usize,
    /// Original ShareX hotkey definition (used for Hyprland binding).
    pub info: HotkeyInfo,
    /// Human-readable description shown by the desktop or compositor.
    pub description: String,
    /// XDG Shortcuts spec `preferred_trigger` string (e.g. `CTRL+SHIFT+F1`).
    pub preferred_trigger: String,
}

/// Events sent from the background portal worker back to the GPUI UI loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortalEvent {
    /// A bound portal shortcut was triggered by the user.
    Activated { id: String },
    /// Registration status changed; contains the IDs of the shortcuts currently active.
    StatusUpdated { registered: Vec<String> },
    /// The portal is unavailable on this desktop (fall back to trigger-client / CLI).
    Unavailable(String),
}

/// Maps a Windows Forms key code (the key part of `HotkeyInfo::hotkey`) to an XKB keysym name
/// without the `XKB_KEY_` prefix, as required by the XDG Shortcuts specification and Hyprland.
pub fn xkb_keysym(key: i32) -> Option<&'static str> {
    Some(match key {
        8 => "BackSpace",
        9 => "Tab",
        13 => "Return",
        19 => "Pause",
        20 => "Caps_Lock",
        27 => "Escape",
        32 => "space",
        33 => "Page_Up",
        34 => "Page_Down",
        35 => "End",
        36 => "Home",
        37 => "Left",
        38 => "Up",
        39 => "Right",
        40 => "Down",
        44 => "Print",
        45 => "Insert",
        46 => "Delete",
        48 => "0",
        49 => "1",
        50 => "2",
        51 => "3",
        52 => "4",
        53 => "5",
        54 => "6",
        55 => "7",
        56 => "8",
        57 => "9",
        65 => "a",
        66 => "b",
        67 => "c",
        68 => "d",
        69 => "e",
        70 => "f",
        71 => "g",
        72 => "h",
        73 => "i",
        74 => "j",
        75 => "k",
        76 => "l",
        77 => "m",
        78 => "n",
        79 => "o",
        80 => "p",
        81 => "q",
        82 => "r",
        83 => "s",
        84 => "t",
        85 => "u",
        86 => "v",
        87 => "w",
        88 => "x",
        89 => "y",
        90 => "z",
        96 => "KP_0",
        97 => "KP_1",
        98 => "KP_2",
        99 => "KP_3",
        100 => "KP_4",
        101 => "KP_5",
        102 => "KP_6",
        103 => "KP_7",
        104 => "KP_8",
        105 => "KP_9",
        106 => "KP_Multiply",
        107 => "KP_Add",
        109 => "KP_Subtract",
        110 => "KP_Decimal",
        111 => "KP_Divide",
        112 => "F1",
        113 => "F2",
        114 => "F3",
        115 => "F4",
        116 => "F5",
        117 => "F6",
        118 => "F7",
        119 => "F8",
        120 => "F9",
        121 => "F10",
        122 => "F11",
        123 => "F12",
        124 => "F13",
        125 => "F14",
        126 => "F15",
        127 => "F16",
        128 => "F17",
        129 => "F18",
        130 => "F19",
        131 => "F20",
        132 => "F21",
        133 => "F22",
        134 => "F23",
        135 => "F24",
        144 => "Num_Lock",
        145 => "Scroll_Lock",
        173 => "XF86AudioMute",
        174 => "XF86AudioLowerVolume",
        175 => "XF86AudioRaiseVolume",
        176 => "XF86AudioNext",
        177 => "XF86AudioPrev",
        178 => "XF86AudioStop",
        179 => "XF86AudioPlay",
        186 => "semicolon",
        187 => "equal",
        188 => "comma",
        189 => "minus",
        190 => "period",
        191 => "slash",
        192 => "grave",
        219 => "bracketleft",
        220 => "backslash",
        221 => "bracketright",
        222 => "apostrophe",
        226 => "less",
        _ => return None,
    })
}

/// Formats a [`HotkeyInfo`] as an XDG Shortcuts specification `preferred_trigger` string
/// (e.g. `CTRL+SHIFT+F1`, `LOGO+Print`, `a`). Returns `None` for invalid or unmapped keys.
///
/// With `shifted_symbols`, Shift and a digit or punctuation key are the symbol they type (`CTRL+exclam` for
/// Ctrl+Shift+1). KDE's portal needs that: KGlobalAccel compares the symbol, so Ctrl+Shift+1 never matched there.
pub fn xdg_trigger(info: &HotkeyInfo, shifted_symbols: bool) -> Option<String> {
    if !info.is_valid() {
        return None;
    }
    let symbol = (shifted_symbols && info.hotkey.shift()).then(|| shifted_keysym(info.hotkey.key_code())).flatten();
    let key = symbol.or_else(|| xkb_keysym(info.hotkey.key_code()))?;
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if info.hotkey.control() {
        parts.push("CTRL");
    }
    if info.hotkey.alt() {
        parts.push("ALT");
    }
    if info.hotkey.shift() && symbol.is_none() {
        parts.push("SHIFT");
    }
    if info.win {
        parts.push("LOGO");
    }
    parts.push(key);
    Some(parts.join("+"))
}

/// The XKB keysym a digit or punctuation key gives with Shift on the US layout, the layout [`xkb_keysym`] names keys by.
fn shifted_keysym(key_code: i32) -> Option<&'static str> {
    Some(match key_code {
        48 => "parenright",
        49 => "exclam",
        50 => "at",
        51 => "numbersign",
        52 => "dollar",
        53 => "percent",
        54 => "asciicircum",
        55 => "ampersand",
        56 => "asterisk",
        57 => "parenleft",
        186 => "colon",
        187 => "plus",
        188 => "less",
        189 => "underscore",
        190 => "greater",
        191 => "question",
        192 => "asciitilde",
        219 => "braceleft",
        220 => "bar",
        221 => "braceright",
        222 => "quotedbl",
        _ => return None,
    })
}

/// Hyprland modifier bitmask matching `hyprctl binds -j`'s `modmask` field.
pub const HYPR_MOD_SHIFT: u32 = 1;
pub const HYPR_MOD_CTRL: u32 = 4;
pub const HYPR_MOD_ALT: u32 = 8;
pub const HYPR_MOD_SUPER: u32 = 64;

/// Computes the Hyprland modifier bitmask for a [`HotkeyInfo`].
pub fn hypr_modmask(info: &HotkeyInfo) -> u32 {
    let mut mask = 0;
    if info.hotkey.shift() {
        mask |= HYPR_MOD_SHIFT;
    }
    if info.hotkey.control() {
        mask |= HYPR_MOD_CTRL;
    }
    if info.hotkey.alt() {
        mask |= HYPR_MOD_ALT;
    }
    if info.win {
        mask |= HYPR_MOD_SUPER;
    }
    mask
}

/// Formats modifiers for Hyprland `keyword bindd` / `keyword unbind` (e.g. `"CTRL SHIFT"`).
pub fn hypr_mods_string(info: &HotkeyInfo) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if info.hotkey.control() {
        parts.push("CTRL");
    }
    if info.hotkey.shift() {
        parts.push("SHIFT");
    }
    if info.hotkey.alt() {
        parts.push("ALT");
    }
    if info.win {
        parts.push("SUPER");
    }
    parts.join(" ")
}

/// Formats a [`HotkeyInfo`] as a Hyprland Lua chord string for `hl.bind` / `hl.unbind`
/// (e.g. `"CTRL + SHIFT + F1"`, `"Print"`).
pub fn hypr_lua_chord(info: &HotkeyInfo) -> Option<String> {
    if !info.is_valid() {
        return None;
    }
    let key = xkb_keysym(info.hotkey.key_code())?;
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if info.hotkey.control() {
        parts.push("CTRL");
    }
    if info.hotkey.shift() {
        parts.push("SHIFT");
    }
    if info.hotkey.alt() {
        parts.push("ALT");
    }
    if info.win {
        parts.push("SUPER");
    }
    parts.push(key);
    Some(parts.join(" + "))
}

/// Escapes a string for safe inclusion inside a double-quoted Lua string literal.
pub fn lua_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => out.push(' '),
            c if c.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

/// Builds a classic Hyprland IPC `/keyword bindd` request.
pub fn hypr_keyword_bind_request(mods: &str, key: &str, description: &str, target: &str) -> String {
    format!("/keyword bindd {mods}, {key}, {description}, global, {target}")
}

/// Builds a classic Hyprland IPC `/keyword unbind` request.
pub fn hypr_keyword_unbind_request(mods: &str, key: &str) -> String {
    format!("/keyword unbind {mods}, {key}")
}

/// Builds a Hyprland Lua IPC `/eval hl.bind(...)` request.
pub fn hypr_lua_bind_request(chord: &str, description: &str, target: &str) -> String {
    format!(
        "/eval hl.bind(\"{}\", hl.dsp.global(\"{}\"), {{ description = \"{}\" }})",
        lua_escape(chord),
        lua_escape(target),
        lua_escape(description),
    )
}

/// Builds a Hyprland Lua IPC `/eval hl.unbind(...)` request.
pub fn hypr_lua_unbind_request(chord: &str) -> String {
    format!("/eval hl.unbind(\"{}\")", lua_escape(chord))
}

/// Sanitizes a shortcut description for Hyprland's comma-separated `keyword bindd` syntax.
pub fn sanitize_hypr_description(desc: &str) -> String {
    let clean: String = desc
        .chars()
        .map(|c| match c {
            ',' => ';',
            '\r' | '\n' => ' ',
            other => other,
        })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() { "ShareX".to_string() } else { format!("{trimmed} (ShareX)") }
}

/// One entry from `hyprctl -j binds`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyprBind {
    pub modmask: u32,
    pub key: String,
    pub dispatcher: String,
    pub arg: String,
    pub description: String,
}

/// One entry from `hyprctl -j globalshortcuts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyprGlobalShortcut {
    pub name: String,
    pub description: String,
}

/// Parses `j/binds` JSON from Hyprland's IPC socket.
pub fn parse_hypr_binds(json: &str) -> Vec<HyprBind> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| {
            let obj = v.as_object()?;
            Some(HyprBind {
                modmask: obj.get("modmask")?.as_u64()? as u32,
                key: obj.get("key")?.as_str()?.to_string(),
                dispatcher: obj.get("dispatcher").and_then(|d| d.as_str()).unwrap_or_default().to_string(),
                arg: obj.get("arg").and_then(|a| a.as_str()).unwrap_or_default().to_string(),
                description: obj.get("description").and_then(|d| d.as_str()).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// Parses `j/globalshortcuts` JSON from Hyprland's IPC socket.
pub fn parse_hypr_globalshortcuts(json: &str) -> Vec<HyprGlobalShortcut> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter_map(|v| {
            let obj = v.as_object()?;
            Some(HyprGlobalShortcut {
                name: obj.get("name")?.as_str()?.to_string(),
                description: obj.get("description").and_then(|d| d.as_str()).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// Finds the Hyprland `global` dispatcher target (`<app_id>:<shortcut_id>`) registered for `shortcut_id`.
pub fn find_portal_target_name(global_shortcuts: &[HyprGlobalShortcut], shortcut_id: &str, app_id: Option<&str>) -> Option<String> {
    if let Some(app) = app_id {
        let exact = format!("{app}:{shortcut_id}");
        if let Some(found) = global_shortcuts.iter().find(|s| s.name == exact) {
            return Some(found.name.clone());
        }
    }
    let suffix = format!(":{shortcut_id}");
    global_shortcuts.iter().find(|s| s.name.ends_with(&suffix)).map(|s| s.name.clone())
}

/// Classification of a key chord in Hyprland before ShareX binds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HyprKeyState {
    /// Already bound in Hyprland to this exact portal shortcut (`global, <target>`).
    AlreadyBoundToUs,
    /// Bound in Hyprland to another action (compositor/user/another app); must not be overwritten.
    TakenByOther,
    /// Held only by a binding an earlier ShareX left behind (it was killed before it could remove it).
    LeftBehind,
    /// Free to bind via `keyword bindd`.
    Free,
}

/// Checks whether `(modmask, key)` can be bound to `target_name` without clobbering existing Hyprland bindings.
/// `description` is what ShareX gives its binding ([`sanitize_hypr_description`]); the C# app's read "ShareX: …".
pub fn classify_hypr_key(existing_binds: &[HyprBind], modmask: u32, key: &str, target_name: &str, description: &str) -> HyprKeyState {
    let on_chord: Vec<&HyprBind> = existing_binds.iter().filter(|b| b.modmask == modmask && b.key.eq_ignore_ascii_case(key)).collect();
    // A Lua configuration reports `HL.Dispatcher(global)` and a number for `arg`, so only the description tells.
    let ours = |b: &&HyprBind| b.dispatcher.contains("global") && description.ends_with(" (ShareX)") && b.description == description;
    if !on_chord.is_empty() && on_chord.iter().all(ours) {
        return HyprKeyState::LeftBehind;
    }
    if existing_binds.iter().any(|b| b.dispatcher == "global" && b.arg == target_name) {
        return HyprKeyState::AlreadyBoundToUs;
    }
    if !on_chord.is_empty() {
        return HyprKeyState::TakenByOther;
    }
    HyprKeyState::Free
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::input_key::InputKey;

    #[test]
    fn xdg_trigger_formats_modifiers_and_xkb_keysyms() {
        let ctrl_shift_f1 = HotkeyInfo { hotkey: InputKey::new(112, true, true, false), win: false };
        assert_eq!(xdg_trigger(&ctrl_shift_f1, false).as_deref(), Some("CTRL+SHIFT+F1"));

        let ctrl_print = HotkeyInfo { hotkey: InputKey::new(44, true, false, false), win: false };
        assert_eq!(xdg_trigger(&ctrl_print, false).as_deref(), Some("CTRL+Print"));

        let super_a = HotkeyInfo { hotkey: InputKey::new(65, false, false, false), win: true };
        assert_eq!(xdg_trigger(&super_a, false).as_deref(), Some("LOGO+a"));

        let all_mods_return = HotkeyInfo { hotkey: InputKey::new(13, true, true, true), win: true };
        assert_eq!(xdg_trigger(&all_mods_return, false).as_deref(), Some("CTRL+ALT+SHIFT+LOGO+Return"));

        assert_eq!(xdg_trigger(&HotkeyInfo::default(), false), None);
    }

    #[test]
    fn kde_gets_the_symbol_shift_types() {
        let trigger = |key, control, shift, kde| xdg_trigger(&HotkeyInfo { hotkey: InputKey::new(key, control, shift, false), win: false }, kde);
        assert_eq!(trigger(49, true, true, true).as_deref(), Some("CTRL+exclam"));
        assert_eq!(trigger(187, false, true, true).as_deref(), Some("plus"));
        // Without Shift, for the other keys and on the other desktops nothing changes.
        assert_eq!(trigger(49, true, false, true).as_deref(), Some("CTRL+1"));
        assert_eq!(trigger(112, true, true, true).as_deref(), Some("CTRL+SHIFT+F1"));
        assert_eq!(trigger(49, true, true, false).as_deref(), Some("CTRL+SHIFT+1"));
    }

    #[test]
    fn hypr_modifiers_and_description_sanitization() {
        let hk = HotkeyInfo { hotkey: InputKey::new(112, true, true, false), win: false };
        assert_eq!(hypr_modmask(&hk), HYPR_MOD_CTRL | HYPR_MOD_SHIFT);
        assert_eq!(hypr_mods_string(&hk), "CTRL SHIFT");

        let bare = HotkeyInfo { hotkey: InputKey::new(44, false, false, false), win: false };
        assert_eq!(hypr_modmask(&bare), 0);
        assert_eq!(hypr_mods_string(&bare), "");

        assert_eq!(sanitize_hypr_description("Capture, region\nnow"), "Capture; region now (ShareX)");
        assert_eq!(sanitize_hypr_description("   "), "ShareX");

        assert_eq!(hypr_lua_chord(&hk).as_deref(), Some("CTRL + SHIFT + F1"));
        assert_eq!(hypr_lua_chord(&bare).as_deref(), Some("Print"));
        assert_eq!(
            hypr_lua_bind_request("CTRL + SHIFT + F1", "Capture \"region\" (ShareX)", "com.getsharex.ShareX:sharex-RectangleRegion"),
            "/eval hl.bind(\"CTRL + SHIFT + F1\", hl.dsp.global(\"com.getsharex.ShareX:sharex-RectangleRegion\"), { description = \"Capture \\\"region\\\" (ShareX)\" })"
        );
        assert_eq!(hypr_lua_unbind_request("CTRL + SHIFT + F1"), "/eval hl.unbind(\"CTRL + SHIFT + F1\")");
        assert_eq!(
            hypr_keyword_bind_request("CTRL SHIFT", "F1", "Capture region (ShareX)", "com.getsharex.ShareX:sharex-RectangleRegion"),
            "/keyword bindd CTRL SHIFT, F1, Capture region (ShareX), global, com.getsharex.ShareX:sharex-RectangleRegion"
        );
        assert_eq!(hypr_keyword_unbind_request("CTRL SHIFT", "F1"), "/keyword unbind CTRL SHIFT, F1");
    }

    #[test]
    fn hypr_json_parsers_and_collision_detection() {
        let binds_json = r#"[
            {"modmask": 1, "key": "F1", "dispatcher": "HL.Dispatcher(exec_cmd)", "arg": "393"},
            {"modmask": 5, "key": "F2", "dispatcher": "global", "arg": "com.getsharex.ShareX:sharex-RectangleRegion"}
        ]"#;
        let binds = parse_hypr_binds(binds_json);
        assert_eq!(binds.len(), 2);

        // Shift+F1 is owned by Omarchy screenshot -> TakenByOther (must not be stolen).
        assert_eq!(classify_hypr_key(&binds, HYPR_MOD_SHIFT, "F1", "com.getsharex.ShareX:sharex-PrintScreen", "Capture (ShareX)"), HyprKeyState::TakenByOther);
        // Case-insensitive key match.
        assert_eq!(classify_hypr_key(&binds, HYPR_MOD_SHIFT, "f1", "com.getsharex.ShareX:sharex-PrintScreen", "Capture (ShareX)"), HyprKeyState::TakenByOther);
        // Ctrl+Shift+F1 is free.
        assert_eq!(classify_hypr_key(&binds, HYPR_MOD_CTRL | HYPR_MOD_SHIFT, "F1", "com.getsharex.ShareX:sharex-PrintScreen", "Capture (ShareX)"), HyprKeyState::Free);
        // Already bound to our exact portal shortcut.
        assert_eq!(classify_hypr_key(&binds, HYPR_MOD_CTRL | HYPR_MOD_SHIFT, "F2", "com.getsharex.ShareX:sharex-RectangleRegion", "Capture (ShareX)"), HyprKeyState::AlreadyBoundToUs);

        let gs_json = r#"[
            {"name": "sharex:sharex-1", "description": "Capture region"},
            {"name": "com.getsharex.ShareX:sharex-RectangleRegion", "description": "Capture region"}
        ]"#;
        let gs = parse_hypr_globalshortcuts(gs_json);
        assert_eq!(
            find_portal_target_name(&gs, "sharex-RectangleRegion", Some("com.getsharex.ShareX")).as_deref(),
            Some("com.getsharex.ShareX:sharex-RectangleRegion")
        );
        assert_eq!(
            find_portal_target_name(&gs, "sharex-RectangleRegion", None).as_deref(),
            Some("com.getsharex.ShareX:sharex-RectangleRegion")
        );
    }

    #[test]
    fn takes_back_only_bindings_an_earlier_sharex_left_behind() {
        let bind = |dispatcher: &str, description: &str| HyprBind {
            modmask: HYPR_MOD_CTRL,
            key: "F1".into(),
            dispatcher: dispatcher.into(),
            arg: "37".into(),
            description: description.into(),
        };
        let state = |binds: &[HyprBind]| classify_hypr_key(binds, HYPR_MOD_CTRL, "f1", "sharex-rust:sharex-RectangleRegion", "Region capture (ShareX)");
        let left = bind("HL.Dispatcher(global)", "Region capture (ShareX)");
        assert_eq!(state(std::slice::from_ref(&left)), HyprKeyState::LeftBehind);
        // The C# app's binding, another program's, and a chord shared with someone else's binding stay.
        assert_eq!(state(&[bind("HL.Dispatcher(global)", "ShareX: Region capture")]), HyprKeyState::TakenByOther);
        assert_eq!(state(&[bind("HL.Dispatcher(exec_cmd)", "Region capture (ShareX)")]), HyprKeyState::TakenByOther);
        assert_eq!(state(&[left, bind("HL.Dispatcher(exec_cmd)", "Screenshot")]), HyprKeyState::TakenByOther);
    }
}
