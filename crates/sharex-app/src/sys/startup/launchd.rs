//! macOS: a per-user launch agent, `com.getsharex.ShareX.plist` in `~/Library/LaunchAgents`, in place of the C# app's
//! `ShareX.lnk` in the Startup folder. launchd runs it when the user logs in (`RunAtLoad`), starting the ShareX
//! executable with `-silent`, and it counts as ShareX's only while it starts this executable, as
//! `ShortcutHelpers.CheckShortcut` compares the shortcut's target. A launch agent works for a plain executable as well as
//! an app bundle, where a login item (`SMAppService`) needs a signed bundle.
//!
//! Compiled on every system so the agent is tested everywhere; only macOS uses it.

use super::{StartupState, StartupTarget, SILENT_ARGUMENT};
use std::path::{Path, PathBuf};

/// The agent's label, and its file name with `.plist`.
pub const LABEL: &str = "com.getsharex.ShareX";

/// `~/Library/LaunchAgents`.
pub fn folder() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join("Library").join("LaunchAgents"))
}

fn file_name() -> String {
    format!("{LABEL}.plist")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// What launchd does to a job unless told otherwise (`launchd.plist(5)`): it holds back the processor time and disk access
/// of what it starts, which a screen recording needs, and when the job ends it ends the programs that the job started,
/// the ShareX that a restart or an update has started too.
const NO_LIMITS: &str = "\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\t<key>AbandonProcessGroup</key>\n\t<true/>\n";

/// The property list `set` writes.
pub fn agent(target: &Path) -> String {
    agent_with(target, NO_LIMITS)
}

fn agent_with(target: &Path, limits: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\
\t<string>{LABEL}</string>\n\
\t<key>ProgramArguments</key>\n\
\t<array>\n\
\t\t<string>{}</string>\n\
\t\t<string>{SILENT_ARGUMENT}</string>\n\
\t</array>\n\
\t<key>RunAtLoad</key>\n\
\t<true/>\n\
{}\
</dict>\n\
</plist>\n",
        escape(&target.to_string_lossy()),
        limits
    )
}

/// The program an agent starts: the first string of its `ProgramArguments`, which is where `agent` writes it.
fn program(plist: &str) -> Option<String> {
    let key = "<key>ProgramArguments</key>";
    let rest = &plist[plist.find(key)? + key.len()..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")? + start;
    Some(unescape(rest[start..end].trim())).filter(|p| !p.is_empty())
}

/// `StartupManager.State` read from `folder`: enabled while the agent starts `target`, disabled otherwise. An agent
/// that cannot be read counts as missing, as a shortcut `CheckShortcut` cannot read does.
pub fn state_in(folder: &Path, target: &StartupTarget) -> StartupState {
    match std::fs::read_to_string(folder.join(file_name())).ok().as_deref().and_then(program) {
        Some(program) if target.matches(Path::new(&program)) => StartupState::Enabled,
        _ => StartupState::Disabled,
    }
}

/// Writes the agent again where an earlier version wrote it without [`NO_LIMITS`]. Returns whether it did.
pub fn refresh_in(folder: &Path, target: &StartupTarget) -> std::io::Result<bool> {
    let file = folder.join(file_name());
    if !std::fs::read_to_string(&file).is_ok_and(|text| text == agent_with(&target.path, "")) {
        return Ok(false);
    }
    std::fs::write(&file, agent(&target.path)).map(|()| true)
}

/// `StartupManager.State = Enabled or Disabled` in `folder`: enabling replaces any agent with one that starts
/// `target`, disabling deletes the agent whatever it starts.
pub fn set_in(folder: &Path, target: &StartupTarget, enable: bool) -> std::io::Result<()> {
    let file = folder.join(file_name());
    if enable {
        std::fs::create_dir_all(folder)?;
        std::fs::write(&file, agent(&target.path))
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
        sharex_test_support::temp_path(format!("startup-launchd-{name}"))
    }

    #[test]
    fn the_launch_agent_starts_sharex_silently_at_login() {
        let plist = agent(Path::new("/Applications/ShareX.app/Contents/MacOS/sharex"));
        assert!(plist.contains("<key>Label</key>\n\t<string>com.getsharex.ShareX</string>"), "{plist}");
        assert!(
            plist.contains("<array>\n\t\t<string>/Applications/ShareX.app/Contents/MacOS/sharex</string>\n\t\t<string>-silent</string>\n\t</array>"),
            "{plist}"
        );
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"), "{plist}");
        assert!(plist.contains("<key>ProcessType</key>\n\t<string>Interactive</string>\n"), "{plist}");
        assert!(plist.ends_with("\t<key>AbandonProcessGroup</key>\n\t<true/>\n</dict>\n</plist>\n"), "{plist}");
    }

    #[test]
    fn an_agent_of_an_earlier_version_is_written_again() {
        let folder = temp_folder("refresh");
        let sharex = target("/Applications/ShareX.app/Contents/MacOS/sharex");
        assert!(!refresh_in(&folder, &sharex).unwrap(), "none is written where there was none");
        set_in(&folder, &sharex, true).unwrap();
        assert!(!refresh_in(&folder, &sharex).unwrap());
        let file = folder.join(file_name());
        std::fs::write(&file, agent_with(&sharex.path, "")).unwrap();
        assert!(!refresh_in(&folder, &target("/elsewhere/sharex")).unwrap(), "another executable's agent");
        assert!(refresh_in(&folder, &sharex).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), agent(&sharex.path));
        set_in(&folder, &sharex, false).unwrap();
    }

    #[test]
    fn the_program_path_is_escaped_and_read_back() {
        let path = "/Users/a & b/<x>/sharex";
        let plist = agent(Path::new(path));
        assert!(plist.contains("/Users/a &amp; b/&lt;x&gt;/sharex"), "{plist}");
        assert_eq!(program(&plist).as_deref(), Some(path));
        assert_eq!(program("<dict></dict>"), None);
    }

    #[test]
    fn the_agent_round_trips_through_the_folder() {
        let folder = temp_folder("round-trip");
        let sharex = target("/Applications/ShareX.app/Contents/MacOS/sharex");
        assert_eq!(state_in(&folder, &sharex), StartupState::Disabled);
        set_in(&folder, &sharex, true).unwrap();
        assert_eq!(state_in(&folder, &sharex), StartupState::Enabled);
        assert_eq!(state_in(&folder, &target("/elsewhere/sharex")), StartupState::Disabled, "another executable's agent");
        set_in(&folder, &target("/elsewhere/sharex"), false).unwrap();
        assert!(!folder.join(file_name()).exists());
        set_in(&folder, &sharex, false).unwrap();
    }
}
