//! Modifier keys the way ShareX's Ctrl uses read on each platform.

use gpui::Modifiers;

/// Whether a key press, click or wheel turn counts as one with Ctrl held, as ShareX's `KeyModifiers.Control` checks
/// do: Ctrl itself, or Cmd on macOS, where Cmd is the shortcut key and Control with a click is the right click.
pub fn ctrl_held(m: &Modifiers) -> bool {
    ctrl_held_on(m, crate::sys::CMD_IS_CTRL)
}

fn ctrl_held_on(m: &Modifiers, macos: bool) -> bool {
    m.control || (macos && m.platform)
}

/// Whether Shift is down for files being dropped on `window`: GPUI's file drops carry no modifiers, and a window without
/// the keyboard isn't told of them, so the system is asked. On Wayland, which only tells the window with the keyboard,
/// it is what the window heard last.
pub fn shift_held_for_drop(window: &gpui::Window) -> bool {
    crate::sys::shift_down().unwrap_or_else(|| window.modifiers().shift)
}

/// A shortcut's text, or a tooltip that names one, as the shortcut key is called on this system: where Cmd does what
/// Ctrl does (macOS, D161, D162) `Ctrl+S` reads `Cmd+S` and `Zoom (Ctrl + Wheel)` reads `Zoom (Cmd + Wheel)`; elsewhere
/// the text is as it is. The key names in ShareX's own languages are `Ctrl` too, so no language is left out.
pub fn shortcut_text(text: &str) -> std::borrow::Cow<'_, str> {
    shortcut_text_on(text, crate::sys::CMD_IS_CTRL)
}

fn shortcut_text_on(text: &str, macos: bool) -> std::borrow::Cow<'_, str> {
    if macos && text.contains("Ctrl") {
        std::borrow::Cow::Owned(text.replace("Ctrl+", "Cmd+").replace("Ctrl + ", "Cmd + "))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Whether a key press opens the context menu of a list: the context menu key (Shift too) or Shift+F10, the system's keys
/// for one.
pub fn opens_menu(k: &gpui::Keystroke) -> bool {
    let m = &k.modifiers;
    !(m.control || m.alt || m.platform) && (k.key == "menu" || (k.key == "f10" && m.shift))
}

/// Whether `key` (a GPUI key name) is the Delete key a list's `Keys.Delete` checks: Delete itself, or on macOS the key
/// marked delete, which sends Backspace, as a Mac keyboard has Forward Delete only with fn. Backspace counts only on its
/// own or with Shift (`m`): Cmd+Backspace is the Mac's Move to Trash, and Alt+Backspace deletes a word.
pub fn delete_key(key: &str, m: &Modifiers) -> bool {
    delete_key_on(key, m, crate::sys::BACKSPACE_IS_DELETE)
}

/// The name of the key pressed, with the key [`delete_key`] takes for Delete named `delete`: for the handlers that match
/// on key names.
pub fn key_name(k: &gpui::Keystroke) -> &str {
    if delete_key(&k.key, &k.modifiers) { "delete" } else { &k.key }
}

fn delete_key_on(key: &str, m: &Modifiers, macos: bool) -> bool {
    key == "delete" || (macos && key == "backspace" && !m.platform && !m.alt && !m.control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_counts_as_ctrl_on_macos_only() {
        let ctrl = Modifiers { control: true, ..Default::default() };
        let cmd = Modifiers { platform: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..Default::default() };
        assert!(ctrl_held_on(&ctrl, false) && ctrl_held_on(&ctrl, true));
        assert!(ctrl_held_on(&cmd, true));
        assert!(!ctrl_held_on(&cmd, false));
        assert!(!ctrl_held_on(&shift, true));
    }

    #[test]
    fn shortcut_text_names_cmd_on_macos_only() {
        for (ctrl, cmd) in [
            ("Ctrl+S", "Cmd+S"),
            ("Ctrl+Shift+S", "Cmd+Shift+S"),
            ("Save image (Ctrl+S)", "Save image (Cmd+S)"),
            ("Zoom (Ctrl + Wheel)", "Zoom (Cmd + Wheel)"),
            ("Zoom (Ctrl + Mausrad)", "Zoom (Cmd + Mausrad)"),
            ("Rectangle (Ctrl+R, Q)", "Rectangle (Cmd+R, Q)"),
        ] {
            assert_eq!(shortcut_text_on(ctrl, true), cmd);
            assert_eq!(shortcut_text_on(ctrl, false), ctrl);
        }
        // Other keys and words are left alone, and Escape stays.
        for text in ["Escape", "Home", "PageUp", "Shift+Delete", "Alt+F4", "Control panel", "Ctrl"] {
            assert_eq!(shortcut_text_on(text, true), text);
        }
    }

    #[test]
    fn the_mac_delete_key_counts_as_delete_on_macos_only() {
        let none = Modifiers::default();
        assert!(delete_key_on("delete", &none, false) && delete_key_on("delete", &none, true));
        assert!(delete_key_on("backspace", &none, true));
        assert!(!delete_key_on("backspace", &none, false));
        assert!(!delete_key_on("d", &none, true));
    }

    #[test]
    fn key_names_are_kept_but_for_the_mac_delete_key() {
        let name = |source: &'static str| key_name(&gpui::Keystroke::parse(source).unwrap()).to_string();
        assert_eq!(name("delete"), "delete");
        assert_eq!(name("ctrl-c"), "c");
        assert_eq!(name("alt-backspace"), "backspace");
        assert_eq!(name("backspace"), if cfg!(target_os = "macos") { "delete" } else { "backspace" });
    }

    #[test]
    fn the_context_menu_key_and_shift_f10_open_the_menu() {
        let opens = |source: &'static str| opens_menu(&gpui::Keystroke::parse(source).unwrap());
        assert!(opens("menu") && opens("shift-menu") && opens("shift-f10"));
        assert!(!opens("f10") && !opens("shift-f9") && !opens("m") && !opens("ctrl-menu") && !opens("alt-shift-f10"));
    }

    /// Shift+Backspace deletes the files too, as Shift+Delete does; Cmd+Backspace (Move to Trash) and Alt+Backspace
    /// are left alone.
    #[test]
    fn backspace_deletes_only_on_its_own_or_with_shift() {
        let shift = Modifiers { shift: true, ..Default::default() };
        let cmd = Modifiers { platform: true, ..Default::default() };
        let alt = Modifiers { alt: true, ..Default::default() };
        let ctrl = Modifiers { control: true, ..Default::default() };
        assert!(delete_key_on("backspace", &shift, true));
        assert!(!delete_key_on("backspace", &cmd, true));
        assert!(!delete_key_on("backspace", &alt, true));
        assert!(!delete_key_on("backspace", &ctrl, true));
    }
}
