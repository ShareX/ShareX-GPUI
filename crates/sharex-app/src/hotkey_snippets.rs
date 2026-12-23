//! Read-only Wayland compositor hotkey snippet helpers (issue #15).
//!
//! Generates copyable `sharex-trigger` configuration snippets from configured hotkeys at runtime using
//! `sharex_session::{Compositor, SessionType}` with zero OS compile-time gates and zero config file writes.

use crate::sys::hotkeys::protocol::{hypr_mods_string, xkb_keysym};
use sharex_core::settings::HotkeySettings;
use sharex_core::{text, HotkeyInfo, HotkeyType};
use sharex_session::{Compositor, SessionType};

/// Wayland compositor context exposed to the Hotkey settings UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaylandSnippetContext {
    pub compositor: Compositor,
    pub trigger_only: bool,
}

/// Returns Wayland snippet context only on Wayland sessions; Windows, macOS, X11, and unknown sessions get `None`.
pub fn snippet_context_for(session_type: SessionType, compositor: Compositor, backend_trigger_only: bool) -> Option<WaylandSnippetContext> {
    if session_type == SessionType::Wayland {
        Some(WaylandSnippetContext { compositor, trigger_only: backend_trigger_only })
    } else {
        None
    }
}

fn has_control_chars(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Returns `true` when `desc` is non-blank and free of control characters or compositor config/shell metacharacters
/// (`;`, `,`, `#`, `$`, backtick, `"`, `\`) that could split Sway/Hyprland directives or expand variables.
pub fn is_compositor_safe_workflow_name(desc: &str) -> bool {
    !desc.trim().is_empty()
        && !desc.chars().any(|c| c.is_control() || matches!(c, ';' | ',' | '#' | '$' | '`' | '"' | '\\'))
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/')) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Builds the read-only `sharex-trigger` command for a hotkey row, falling back to `-<Job>` if the workflow
/// description is blank or contains control characters or compositor metacharacters.
pub fn trigger_command(hk: &HotkeySettings) -> String {
    let desc = &hk.task_settings.description;
    if is_compositor_safe_workflow_name(desc) {
        format!("sharex-trigger -workflow {}", shell_quote(desc))
    } else {
        format!("sharex-trigger -{}", hk.task_settings.job.name())
    }
}

fn display_label(hk: &HotkeySettings) -> String {
    let desc = &hk.task_settings.description;
    if !desc.trim().is_empty() && !has_control_chars(desc) {
        desc.clone()
    } else {
        text::hotkey_type_description(hk.task_settings.job).to_string()
    }
}

/// Formats a [`HotkeyInfo`] as a Sway `bindsym` chord (e.g. `Ctrl+Shift+Print`, `Mod4+Mod1+F1`).
fn sway_combo(info: &HotkeyInfo) -> Option<String> {
    if !info.is_valid() {
        return None;
    }
    let key = xkb_keysym(info.hotkey.key_code())?;
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if info.hotkey.control() {
        parts.push("Ctrl");
    }
    if info.hotkey.shift() {
        parts.push("Shift");
    }
    if info.hotkey.alt() {
        parts.push("Mod1");
    }
    if info.win {
        parts.push("Mod4");
    }
    parts.push(key);
    Some(parts.join("+"))
}

/// Formats a Hyprland `bind = <mods>, <key>, exec, <cmd>` line.
fn hyprland_line(info: &HotkeyInfo, cmd: &str) -> Option<String> {
    if !info.is_valid() {
        return None;
    }
    let key = xkb_keysym(info.hotkey.key_code())?;
    let mods = hypr_mods_string(info);
    Some(format!("bind = {mods}, {key}, exec, {cmd}"))
}

pub(crate) fn compositor_label(compositor: &Compositor) -> &str {
    match compositor {
        Compositor::Unknown => "Wayland",
        other => other.name(),
    }
}

/// Generates a read-only compositor configuration snippet for all valid hotkeys with non-`None` jobs.
pub fn build_snippet(hotkeys: &[HotkeySettings], compositor: &Compositor) -> String {
    let entries: Vec<&HotkeySettings> = hotkeys
        .iter()
        .filter(|hk| hk.task_settings.job != HotkeyType::None && hk.hotkey_info.is_valid() && xkb_keysym(hk.hotkey_info.hotkey.key_code()).is_some())
        .collect();

    let mut lines: Vec<String> = Vec::new();
    match compositor {
        Compositor::Sway => {
            lines.push("# Add to ~/.config/sway/config and run: swaymsg reload".into());
            if entries.is_empty() {
                lines.push("# No hotkeys configured yet. Example:".into());
                lines.push("# bindsym Ctrl+Shift+Print exec sharex-trigger -RectangleRegion".into());
            } else {
                for hk in entries {
                    if let Some(combo) = sway_combo(&hk.hotkey_info) {
                        lines.push(format!("bindsym {combo} exec {}", trigger_command(hk)));
                    }
                }
            }
        }
        Compositor::Hyprland => {
            lines.push("# Add to ~/.config/hypr/hyprland.conf (fallback when GlobalShortcuts portal is unavailable)".into());
            if entries.is_empty() {
                lines.push("# No hotkeys configured yet. Example:".into());
                lines.push("# bind = CTRL SHIFT, Print, exec, sharex-trigger -RectangleRegion".into());
            } else {
                for hk in entries {
                    if let Some(line) = hyprland_line(&hk.hotkey_info, &trigger_command(hk)) {
                        lines.push(line);
                    }
                }
            }
        }
        Compositor::Gnome | Compositor::Kde => {
            lines.push(if *compositor == Compositor::Gnome {
                "# GNOME Settings -> Keyboard -> Keyboard Shortcuts -> Custom Shortcuts".into()
            } else {
                "# KDE System Settings -> Keyboard -> Shortcuts -> Add New -> Command or Script".into()
            });
            if entries.is_empty() {
                lines.push("# No hotkeys configured yet. Example:".into());
                lines.push("# Name:     Capture region".into());
                lines.push("# Command:  sharex-trigger -RectangleRegion".into());
                lines.push("# Shortcut: Ctrl + Print Screen".into());
            } else {
                for hk in entries {
                    lines.push(String::new());
                    lines.push(format!("Name:     {}", display_label(hk)));
                    lines.push(format!("Command:  {}", trigger_command(hk)));
                    lines.push(format!("Shortcut: {}", hk.hotkey_info.display()));
                }
            }
        }
        other => {
            lines.push(format!("# Compositor keybindings for {}", compositor_label(other)));
            lines.push("# Bind each shortcut in your compositor config to its sharex-trigger command:".into());
            if entries.is_empty() {
                lines.push("# No hotkeys configured yet. Example:".into());
                lines.push("# Ctrl + Print Screen  ->  sharex-trigger -RectangleRegion".into());
            } else {
                for hk in entries {
                    lines.push(format!("{}  ->  {}", hk.hotkey_info.display(), trigger_command(hk)));
                }
            }
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::input_key::InputKey;

    fn hotkey_with_win(job: HotkeyType, key_code: i32, ctrl: bool, shift: bool, alt: bool, win: bool) -> HotkeySettings {
        let mut hk = HotkeySettings::new(job, InputKey::new(key_code, ctrl, shift, alt));
        hk.hotkey_info.win = win;
        hk
    }

    #[test]
    fn wayland_snippet_helper_shows_only_on_wayland() {
        assert_eq!(snippet_context_for(SessionType::Native, Compositor::Unknown, false), None);
        assert_eq!(snippet_context_for(SessionType::X11, Compositor::I3, false), None);
        assert_eq!(snippet_context_for(SessionType::Unknown, Compositor::Unknown, true), None);

        let sway = snippet_context_for(SessionType::Wayland, Compositor::Sway, true);
        assert_eq!(sway, Some(WaylandSnippetContext { compositor: Compositor::Sway, trigger_only: true }));

        let kde = snippet_context_for(SessionType::Wayland, Compositor::Kde, false);
        assert_eq!(kde, Some(WaylandSnippetContext { compositor: Compositor::Kde, trigger_only: false }));
    }

    #[test]
    fn sway_snippet_formats_modifiers_keysym_and_jobs() {
        let mut custom = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, true, false, false);
        custom.task_settings.description = "Snap & S3".into();
        let alt_win = hotkey_with_win(HotkeyType::ActiveWindow, 115, false, false, true, true);
        let unmapped = hotkey_with_win(HotkeyType::PrintScreen, 0, true, false, false, false);
        let none_job = hotkey_with_win(HotkeyType::None, 112, true, false, false, false);

        let out = build_snippet(&[custom, alt_win, unmapped, none_job], &Compositor::Sway);
        assert!(out.contains("bindsym Ctrl+Shift+Print exec sharex-trigger -workflow 'Snap & S3'"), "{out}");
        assert!(out.contains("bindsym Mod1+Mod4+F4 exec sharex-trigger -ActiveWindow"), "{out}");
        assert!(!out.contains("-None"), "{out}");
    }

    #[test]
    fn hyprland_snippet_formats_bind_lines() {
        let ctrl_shift = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, true, false, false);
        let bare = hotkey_with_win(HotkeyType::PrintScreen, 44, false, false, false, false);

        let out = build_snippet(&[ctrl_shift, bare], &Compositor::Hyprland);
        assert!(out.contains("bind = CTRL SHIFT, Print, exec, sharex-trigger -RectangleRegion"), "{out}");
        assert!(out.contains("bind = , Print, exec, sharex-trigger -PrintScreen"), "{out}");
    }

    #[test]
    fn gnome_kde_and_generic_wayland_snippets_include_commands() {
        let hk = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, false, true, false);
        let shortcut = hk.hotkey_info.display();

        let gnome = build_snippet(std::slice::from_ref(&hk), &Compositor::Gnome);
        assert!(gnome.contains("GNOME Settings"), "{gnome}");
        assert!(gnome.contains("Command:  sharex-trigger -RectangleRegion"), "{gnome}");
        assert!(gnome.contains(&format!("Shortcut: {shortcut}")), "{gnome}");

        let kde = build_snippet(std::slice::from_ref(&hk), &Compositor::Kde);
        assert!(kde.contains("KDE System Settings"), "{kde}");
        assert!(kde.contains("Command:  sharex-trigger -RectangleRegion"), "{kde}");

        let niri = build_snippet(std::slice::from_ref(&hk), &Compositor::Niri);
        assert!(niri.contains("niri"), "{niri}");
        assert!(niri.contains(&format!("{shortcut}  ->  sharex-trigger -RectangleRegion")), "{niri}");
    }

    #[test]
    fn empty_or_invalid_hotkeys_show_placeholder_example() {
        let invalid = hotkey_with_win(HotkeyType::RectangleRegion, 0, false, false, false, false);
        let out = build_snippet(&[invalid], &Compositor::Sway);
        assert!(out.contains("No hotkeys configured yet"), "{out}");
        assert!(out.contains("sharex-trigger -RectangleRegion"), "{out}");
    }

    #[test]
    fn workflow_name_with_unsafe_chars_falls_back_to_job_flag() {
        let unsafe_names = [
            "bad\nbindsym Return exec evil",
            "foo; exec evil",
            "foo, bar",
            "foo # comment",
            "foo $HOME",
            "foo `id`",
            "foo \"bar\"",
            "foo\\bar",
            "   ",
        ];

        for name in unsafe_names {
            let mut hk = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, false, false, false);
            hk.task_settings.description = name.into();
            assert!(!is_compositor_safe_workflow_name(name), "expected unsafe: {name:?}");
            assert_eq!(trigger_command(&hk), "sharex-trigger -RectangleRegion", "for {name:?}");

            let sway = build_snippet(std::slice::from_ref(&hk), &Compositor::Sway);
            assert!(sway.contains("bindsym Ctrl+Print exec sharex-trigger -RectangleRegion"), "{sway}");
            assert!(!sway.contains("-workflow"), "{sway}");

            let hypr = build_snippet(std::slice::from_ref(&hk), &Compositor::Hyprland);
            assert!(hypr.contains("bind = CTRL, Print, exec, sharex-trigger -RectangleRegion"), "{hypr}");
            assert!(!hypr.contains("-workflow"), "{hypr}");
        }

        let mut safe_amp = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, false, false, false);
        safe_amp.task_settings.description = "Snap & S3".into();
        assert_eq!(trigger_command(&safe_amp), "sharex-trigger -workflow 'Snap & S3'");

        let mut safe_quote = hotkey_with_win(HotkeyType::RectangleRegion, 44, true, false, false, false);
        safe_quote.task_settings.description = "Bob's capture".into();
        assert_eq!(trigger_command(&safe_quote), "sharex-trigger -workflow 'Bob'\\''s capture'");
    }
}
