//! Linux (X11 and Wayland) and the BSDs: an XDG autostart entry, `ShareX.desktop` in `$XDG_CONFIG_HOME/autostart`
//! (the Desktop Application Autostart Specification), in place of the C# app's `ShareX.lnk` in the Startup folder.
//! Like the shortcut, it starts the ShareX executable with `-silent`, and it counts as ShareX's only while it starts
//! this executable (`ShortcutHelpers.CheckShortcut` compares the shortcut's target). The desktop's own startup settings
//! turn an entry off by adding `Hidden=true` (Plasma) or `X-GNOME-Autostart-enabled=false` (GNOME Tweaks, Xfce,
//! Cinnamon, MATE), the way Task Manager turns the shortcut off in `StartupApproved`: ShareX then shows the entry as
//! disabled by the user, as the C# app does for Task Manager.
//!
//! Compiled on every system so the entry is tested everywhere; only Linux and the BSDs use it.

use super::{StartupState, StartupTarget, SILENT_ARGUMENT};
use std::path::{Path, PathBuf};

/// The entry's file name, after the shortcut's `ShareX.lnk`.
pub const FILE_NAME: &str = "ShareX.desktop";

/// The autostart folder: `$XDG_CONFIG_HOME/autostart`, `~/.config/autostart` when it is unset.
pub fn folder() -> Option<PathBuf> {
    dirs::config_dir().map(|config| config.join("autostart"))
}

/// The entry `set` writes: an application that starts the executable silently, without a terminal.
pub fn entry(target: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=ShareX\nExec={} {SILENT_ARGUMENT}\nTerminal=false\n",
        quote_exec_argument(&target.to_string_lossy())
    )
}

/// Quotes one `Exec` argument: inside double quotes, `"`, `` ` ``, `$` and `\` are escaped with a backslash and a
/// literal `%` is `%%`. The string escapes of a desktop entry value apply on top, so each backslash is written twice.
fn quote_exec_argument(argument: &str) -> String {
    quote_exec_argument_with(argument, true)
}

/// [`quote_exec_argument`], optionally leaving `%` alone: Nemo does not unescape `%%` in `Exec`.
pub(crate) fn quote_exec_argument_with(argument: &str, double_percent: bool) -> String {
    let mut quoted = String::from("\"");
    for c in argument.chars() {
        match c {
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' if double_percent => quoted.push_str("%%"),
            // A line break would end the `Exec=` line, so the value escapes it.
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Undoes a desktop entry value's string escapes (`\s`, `\n`, `\t`, `\r`, `\\`).
fn unescape_value(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// The program an `Exec` value starts: its first argument, unquoted, with `%%` read as `%`.
fn exec_program(exec: &str) -> Option<String> {
    let exec = unescape_value(exec);
    let exec = exec.trim_start();
    let mut program = String::new();
    let mut chars = exec.chars();
    if exec.starts_with('"') {
        chars.next();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => program.push(chars.next()?),
                c => program.push(c),
            }
        }
    } else {
        program.extend(chars.take_while(|c| !c.is_whitespace()));
    }
    let program = program.replace("%%", "%");
    (!program.is_empty()).then_some(program)
}

/// What an entry's `[Desktop Entry]` group says: the program it starts, and whether the desktop turned it off.
#[derive(Debug, Default, PartialEq, Eq)]
struct Entry {
    program: Option<String>,
    hidden: bool,
    gnome_disabled: bool,
}

fn parse(text: &str) -> Entry {
    let mut entry = Entry::default();
    let mut in_group = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_group || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Exec" => entry.program = exec_program(value),
            "Hidden" => entry.hidden = value == "true",
            "X-GNOME-Autostart-enabled" => entry.gnome_disabled = value == "false",
            _ => {}
        }
    }
    entry
}

/// `StartupManager.State` read from `folder`: disabled without an entry that starts `target`, disabled by the user
/// when the desktop turned that entry off, enabled otherwise. An entry that cannot be read counts as missing, as a
/// shortcut `CheckShortcut` cannot read does.
pub fn state_in(folder: &Path, target: &StartupTarget) -> StartupState {
    let Ok(text) = std::fs::read_to_string(folder.join(FILE_NAME)) else {
        return StartupState::Disabled;
    };
    let entry = parse(&text);
    if entry.program.as_deref().is_none_or(|program| !target.matches(Path::new(program))) {
        return StartupState::Disabled;
    }
    if entry.hidden || entry.gnome_disabled {
        StartupState::DisabledByUser
    } else {
        StartupState::Enabled
    }
}

/// `StartupManager.State = Enabled or Disabled` in `folder`: enabling replaces any entry with one that starts
/// `target` (`CreateShortcut` deletes the old shortcut first), disabling deletes the entry whatever it starts
/// (`DeleteShortcut`).
pub fn set_in(folder: &Path, target: &StartupTarget, enable: bool) -> std::io::Result<()> {
    let file = folder.join(FILE_NAME);
    if enable {
        std::fs::create_dir_all(folder)?;
        std::fs::write(&file, entry(&target.path))
    } else {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(path: &str) -> StartupTarget {
        StartupTarget { path: PathBuf::from(path), case_insensitive: false }
    }

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sharex-startup-xdg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn the_autostart_entry_starts_sharex_silently() {
        assert_eq!(
            entry(Path::new("/opt/ShareX/sharex")),
            "[Desktop Entry]\nType=Application\nName=ShareX\nExec=\"/opt/ShareX/sharex\" -silent\nTerminal=false\n"
        );
    }

    #[test]
    fn exec_quotes_and_escapes_the_path() {
        let path = r#"/home/a b/50% "x" $y `z` \w/sharex"#;
        let exec = quote_exec_argument(path);
        assert_eq!(exec, r#""/home/a b/50%% \\"x\\" \\$y \\`z\\` \\\\w/sharex""#);
        assert_eq!(exec_program(&format!("{exec} -silent")).as_deref(), Some(path), "reads back what it writes");
    }

    #[test]
    fn exec_program_reads_unquoted_and_quoted_forms() {
        assert_eq!(exec_program("/usr/bin/sharex -silent").as_deref(), Some("/usr/bin/sharex"));
        assert_eq!(exec_program("  sharex").as_deref(), Some("sharex"));
        assert_eq!(exec_program("\"/a b/sharex\"").as_deref(), Some("/a b/sharex"));
        assert_eq!(exec_program("\"/unterminated"), None);
        assert_eq!(exec_program(""), None);
    }

    #[test]
    fn the_entry_round_trips_through_the_folder() {
        let folder = temp_folder("round-trip");
        let sharex = target("/opt/ShareX/sharex");
        assert_eq!(state_in(&folder, &sharex), StartupState::Disabled, "no folder yet");
        set_in(&folder, &sharex, true).unwrap();
        assert_eq!(state_in(&folder, &sharex), StartupState::Enabled);
        assert_eq!(std::fs::read_to_string(folder.join(FILE_NAME)).unwrap(), entry(&sharex.path));
        set_in(&folder, &sharex, false).unwrap();
        assert!(!folder.join(FILE_NAME).exists());
        assert_eq!(state_in(&folder, &sharex), StartupState::Disabled);
        set_in(&folder, &sharex, false).unwrap();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_entry_for_another_executable_is_not_sharexs() {
        let folder = temp_folder("other");
        set_in(&folder, &target("/old/sharex"), true).unwrap();
        let current = target("/new/sharex");
        assert_eq!(state_in(&folder, &current), StartupState::Disabled);
        set_in(&folder, &current, true).unwrap();
        assert_eq!(state_in(&folder, &current), StartupState::Enabled, "enabling replaces it");
        set_in(&folder, &target("/old/sharex"), false).unwrap();
        assert!(!folder.join(FILE_NAME).exists(), "disabling deletes it whatever it starts");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_entry_the_desktop_turned_off_is_disabled_by_the_user() {
        let folder = temp_folder("user");
        std::fs::create_dir_all(&folder).unwrap();
        let sharex = target("/opt/ShareX/sharex");
        for (extra, state) in [
            ("Hidden=true\n", StartupState::DisabledByUser),
            ("X-GNOME-Autostart-enabled=false\n", StartupState::DisabledByUser),
            ("X-GNOME-Autostart-enabled=true\nHidden=false\n", StartupState::Enabled),
            ("[Desktop Action x]\nHidden=true\n", StartupState::Enabled),
        ] {
            std::fs::write(folder.join(FILE_NAME), format!("{}{extra}", entry(&sharex.path))).unwrap();
            assert_eq!(state_in(&folder, &sharex), state, "{extra:?}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}
