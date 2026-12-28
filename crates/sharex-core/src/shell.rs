//! Opening URLs, files and folders with the system (`URLHelpers.OpenURL`, `FileHelpers.OpenFile`,
//! `FileHelpers.OpenFolderWithFile`).

use std::path::Path;
use std::process::Command;
use std::sync::RwLock;

/// `HelpersOptions.BrowserPath`: the program links open in, empty for the system's default browser.
static BROWSER_PATH: RwLock<String> = RwLock::new(String::new());

/// Sets the program [`open_url`] opens links in (`ApplicationConfig.BrowserPath`); empty for the default browser.
pub fn set_browser_path(path: &str) {
    if let Ok(mut current) = BROWSER_PATH.write()
        && *current != path
    {
        *current = path.to_string();
    }
}

/// The program links open in, when one is set.
fn browser_path() -> Option<String> {
    BROWSER_PATH.read().ok().map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
}

/// How [`open_url`] opens `url`: with the chosen browser, the URL its one argument, or with the system.
fn url_opener(url: &str, browser: Option<String>) -> Option<Command> {
    let browser = browser?;
    if crate::sys::is_app_bundle(Path::new(&browser)) {
        let mut command = Command::new("/usr/bin/open");
        command.args(["-a", &browser, url]);
        return Some(command);
    }
    let mut command = Command::new(browser);
    command.arg(url);
    Some(command)
}

/// Validates that `raw` is a trimmed `http://` or `https://` URL with a non-empty host and no whitespace or control
/// characters (`URLHelpers.OpenURL`).
pub fn validate_open_url(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = if trimmed.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) {
        &trimmed[7..]
    } else if trimmed.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
        &trimmed[8..]
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('\\') {
        return None;
    }
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let host = if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        let after = &host_port[end + 1..];
        if !after.is_empty() {
            let port = after.strip_prefix(':')?;
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
        }
        &host_port[..=end]
    } else {
        match host_port.rsplit_once(':') {
            Some((h, port)) => {
                if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                h
            }
            None => host_port,
        }
    };
    if host.is_empty() || host == "[]" {
        return None;
    }
    Some(trimmed)
}

/// Strips userinfo, path, query, and fragment from `raw` before logging, returning `<redacted>` if unparseable.
pub fn redact_url_for_log(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return "<redacted>".into();
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return "<redacted>".into();
    };
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        return "<redacted>".into();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() || host_port.contains('\\') {
        return "<redacted>".into();
    }
    format!("{scheme}://{host_port}")
}

/// The Windows folder the system programs below are started from, by their full path: `Command` looks for a bare name
/// in ShareX's own folder before System32, and another program of the same name could be there. `%SystemRoot%` is not
/// read, since whoever starts ShareX sets its environment; `C:\Windows` only when the system does not say.
#[cfg(windows)]
fn windows_folder() -> std::path::PathBuf {
    crate::sys::windows_folder().unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
}

/// `<Windows>\System32\rundll32.exe`, which opens a URL with the system's default browser.
#[cfg(windows)]
fn rundll32_path(windows: &Path) -> std::path::PathBuf {
    windows.join("System32").join("rundll32.exe")
}

/// `<Windows>\explorer.exe`, which opens a file or a folder and shows a file in its folder.
#[cfg(windows)]
fn explorer_path(windows: &Path) -> std::path::PathBuf {
    windows.join("explorer.exe")
}

/// Starts `command` and leaves it running. On Unix a thread waits for it, so it does not stay behind as a zombie
/// process until ShareX exits; on Windows the child's handles are simply closed.
fn spawn(command: &mut Command) -> std::io::Result<()> {
    let child = command.spawn()?;
    #[cfg(unix)]
    {
        let mut child = child;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    #[cfg(not(unix))]
    drop(child);
    Ok(())
}

pub fn open_url(url: &str) {
    let Some(valid) = validate_open_url(url) else {
        log::warn!("refused to open invalid URL: {}", redact_url_for_log(url));
        return;
    };
    // `URLHelpers.OpenURL`: the chosen browser with the URL, and nothing else when it fails to start.
    if let Some(mut command) = url_opener(valid, browser_path()) {
        if let Err(e) = spawn(&mut command) {
            log::error!("cannot open {} in the chosen browser: {e}", redact_url_for_log(valid));
        }
        return;
    }
    #[cfg(target_os = "windows")]
    let r = spawn(Command::new(rundll32_path(&windows_folder())).args(["url.dll,FileProtocolHandler", valid]));
    #[cfg(target_os = "macos")]
    let r = spawn(Command::new("open").arg(valid));
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = spawn(Command::new("xdg-open").arg(valid));
    if let Err(e) = r {
        log::error!("cannot open {}: {e}", redact_url_for_log(valid));
    }
}

/// Whether `path` names a file or folder on this computer, which [`open_path`] and [`show_in_explorer`] may hand to
/// the file manager. Paths come from history entries and other files that may not be the user's own, and opening a
/// path on another computer connects to it, with the user's Windows sign-in, before anything is shown.
///
/// On Windows that is a path on a drive letter (`C:\...`, or the same as a long path, `\\?\C:\...`) or a relative
/// path; a network path (`\\server\share`, `\\?\UNC\...`), a device path (`\\.\...`, `\\?\Volume{...}`, `\??\...`) or a
/// path that is a URL (`file:`, `shell:`) is not. A mapped network drive is a drive letter, so it opens: the user (or
/// their administrator) chose to connect to that share, and a path can only reach the shares already mapped. Folders
/// on a network share that is not mapped don't open from ShareX; Explorer still opens them.
///
/// On Linux and macOS `xdg-open` and `open` take a URL as readily as a path, so a path that starts with a URL scheme
/// (`smb://server/share`) is not opened either. A path that starts with `/` always is.
pub fn is_local_path(path: &str, windows: bool) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    if !windows {
        return path.starts_with('/') || !starts_with_url_scheme(path);
    }
    let is_separator = |c: char| c == '\\' || c == '/';
    let path = path.trim();
    // `\\?\` only turns off the path's normalization; what follows it is checked as any other path.
    let rest = match path.as_bytes() {
        [a, b, b'?', c, ..] if [a, b, c].iter().all(|&&x| is_separator(x as char)) => &path[4..],
        _ => path,
    };
    let drive = rest.len() >= 2 && rest.as_bytes()[0].is_ascii_alphabetic() && rest.as_bytes()[1] == b':';
    let after_drive = if drive { &rest[2..] } else { rest };
    if !drive && (rest.len() < path.len() || rest.starts_with(is_separator)) {
        // `\\?\` followed by anything but a drive, a network path, a device path, or the root of the current drive.
        return false;
    }
    // A colon past the drive's is a URL or another program's syntax, and two separators in a row are not part of any
    // local path: the file manager could read either as the start of another path.
    !after_drive.contains(':') && !after_drive.chars().zip(after_drive.chars().skip(1)).any(|(a, b)| is_separator(a) && is_separator(b))
}

/// Whether `path` starts as a URL does (`smb:`, `file:`, `https:`): a letter, then letters, digits, `+`, `-` or `.`,
/// then a colon.
fn starts_with_url_scheme(path: &str) -> bool {
    let Some((scheme, _)) = path.split_once(':') else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// [`is_local_path`] for this system, logging a refusal.
fn local_or_refused(path: &Path) -> bool {
    let local = is_local_path(&path.to_string_lossy(), cfg!(windows));
    if !local {
        log::warn!("refused to open a path that is not on this computer: {}", path.display());
    }
    local
}

/// Opens a file or folder with its default application.
pub fn open_path(path: &Path) {
    if !local_or_refused(path) {
        return;
    }
    #[cfg(target_os = "windows")]
    let result = {
        use std::os::windows::process::CommandExt;
        spawn(Command::new(explorer_path(&windows_folder())).raw_arg(open_argument(path)))
    };
    #[cfg(target_os = "macos")]
    let result = spawn(Command::new("open").arg(path));
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = spawn(Command::new("xdg-open").arg(path));
    if let Err(e) = result {
        log::error!("cannot open {}: {e}", path.display());
    }
}

/// Opens the folder of `path` with the file selected.
pub fn show_in_explorer(path: &Path) {
    if !local_or_refused(path) {
        return;
    }
    #[cfg(target_os = "windows")]
    let result = {
        use std::os::windows::process::CommandExt;
        spawn(Command::new(explorer_path(&windows_folder())).raw_arg(select_argument(path)))
    };
    #[cfg(target_os = "macos")]
    let result = spawn(Command::new("open").arg("-R").arg(path));
    #[cfg(all(unix, not(target_os = "macos")))]
    let result = {
        // A thread of its own, as the file manager may have to start first. Without one that selects, the folder opens.
        let path = path.to_path_buf();
        std::thread::Builder::new().name("show-in-folder".into()).spawn(move || {
            if let Err(e) = crate::sys::show_file(&path) {
                log::debug!("the file manager can't show {}: {e:#}", path.display());
                if let Err(e) = spawn(Command::new("xdg-open").arg(path.parent().unwrap_or(&path))) {
                    log::error!("cannot show {}: {e}", path.display());
                }
            }
        })
    };
    if let Err(e) = result {
        log::error!("cannot show {}: {e}", path.display());
    }
}

/// The path Explorer opens, in quotes: like the one in [`select_argument`], it is one value only in them (`shot,1.png`).
#[cfg(windows)]
fn open_argument(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// Explorer's `/select,"<path>"` (`FileHelpers.OpenFolderWithFile`), passed as it is: Explorer splits its switches at
/// commas, so a path is only one value in quotes, and the quoting `Command` does (only for a path with a space) left a
/// name with a comma (`shot,1.png`) unselected. A Windows path cannot hold a `"`.
#[cfg(windows)]
fn select_argument(path: &Path) -> String {
    format!("/select,\"{}\"", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn the_file_to_select_is_one_quoted_value() {
        assert_eq!(select_argument(Path::new(r"C:\Shots\shot,1.png")), r#"/select,"C:\Shots\shot,1.png""#);
        assert_eq!(select_argument(Path::new(r"C:\My shots\a.png")), r#"/select,"C:\My shots\a.png""#);
        assert_eq!(open_argument(Path::new(r"C:\Shots\shot,1.png")), r#""C:\Shots\shot,1.png""#);
    }

    #[cfg(windows)]
    #[test]
    fn windows_programs_start_from_the_windows_folder() {
        let windows = Path::new(r"D:\Windows");
        assert_eq!(rundll32_path(windows), Path::new(r"D:\Windows\System32\rundll32.exe"));
        assert_eq!(explorer_path(windows), Path::new(r"D:\Windows\explorer.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_folder_is_the_systems() {
        let windows = windows_folder();
        assert!(windows.is_absolute(), "{}", windows.display());
        assert!(explorer_path(&windows).is_file(), "{}", explorer_path(&windows).display());
        assert!(rundll32_path(&windows).is_file(), "{}", rundll32_path(&windows).display());
    }

    #[test]
    fn links_open_in_the_chosen_browser_when_there_is_one() {
        assert!(url_opener("https://example.com/", None).is_none(), "the system opens it");
        let command = url_opener("https://example.com/a b", Some("C:/Browsers/firefox.exe".into())).expect("the browser");
        assert_eq!(command.get_program(), "C:/Browsers/firefox.exe");
        // The URL is one argument, spaces and all.
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["https://example.com/a b"]);
    }

    #[test]
    fn a_browser_that_is_a_mac_application_is_opened_with_open() {
        let folder = sharex_test_support::temp_dir("shell-browser");
        let app = folder.join("My Browser.app");
        std::fs::create_dir(&app).unwrap();
        let app = app.to_str().unwrap();
        let command = url_opener("https://example.com/", Some(app.into())).expect("the browser");
        if cfg!(target_os = "macos") {
            assert_eq!(command.get_program(), "/usr/bin/open");
            assert_eq!(command.get_args().collect::<Vec<_>>(), ["-a", app, "https://example.com/"]);
        } else {
            assert_eq!(command.get_program(), app);
        }
    }

    #[test]
    fn validate_open_url_accepts_http_and_https_and_trims() {
        assert_eq!(validate_open_url("https://getsharex.com"), Some("https://getsharex.com"));
        assert_eq!(validate_open_url("  HTTP://Example.COM:8080/a/b?c=1#d  "), Some("HTTP://Example.COM:8080/a/b?c=1#d"));
        assert_eq!(validate_open_url("Https://[::1]:3000/callback"), Some("Https://[::1]:3000/callback"));
    }

    #[test]
    fn validate_open_url_rejects_unsafe_schemes_flags_and_controls() {
        for bad in [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://example.com/file",
            "javascript:alert(1)",
            "ms-msdt:id",
            r"\\attacker\share\payload.hta",
            r"C:\Windows\System32\calc.exe",
            "payload.lnk",
            "-aCalculator",
            "--args https://example.com",
            "https://example.com/with space",
            "https://example.com/with\nnewline",
            "https://example.com/with\x00nul",
            "https://example.com/with\x1bctrl",
            "https://",
            "https:///path",
            "https://user@",
            "https://:8080/path",
            "https://example.com:abc/path",
            "https://attacker\\share/path",
            "abcdefé",
            "abcdefgé",
            "éhttp://example.com",
        ] {
            assert_eq!(validate_open_url(bad), None, "expected rejection for {bad:?}");
        }
    }

    #[test]
    fn only_paths_on_this_computer_are_opened() {
        for local in [
            r"C:\Users\me\Documents\ShareX\Screenshots\a.png",
            r"c:/Users/me/a b.png",
            // A mapped network drive.
            r"Z:\ShareX\a.png",
            r"C:",
            r"\\?\C:\Users\me\a.png",
            "//?/D:/a.png",
            r"Screenshots\a.png",
            "  C:\\a.png  ",
        ] {
            assert!(is_local_path(local, true), "{local:?} is local");
        }
        for remote in [
            r"\\server\share\a.png",
            "//server/share/a.png",
            r"\/server\share",
            r"  \\server\share",
            r"\\?\UNC\server\share\a.png",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\a.png",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1\a.png",
            r"\\.\C:\a.png",
            r"\\.\pipe\name",
            r"\??\UNC\server\share",
            r"\Windows\a.png",
            r"C:\a,\\server\share",
            "C:\\dir/\\server/share",
            "\\\\\u{e9}",
            "file://server/share/a.png",
            "shell:startup",
            r"C:\a.png:stream",
            "",
        ] {
            assert!(!is_local_path(remote, true), "{remote:?} is not local");
        }
        assert!(is_local_path("/home/me/Pictures/a.png", false));
        assert!(is_local_path("/Volumes/share/a.png", false));
        assert!(is_local_path("/tmp/smb://a.png", false));
        assert!(is_local_path("Pictures/a.png", false));
        assert!(!is_local_path("smb://server/share/a.png", false));
        assert!(!is_local_path("file:///etc/hosts", false));
        assert!(!is_local_path("https://example.com/a.png", false));
    }

    #[test]
    fn redact_url_for_log_strips_userinfo_path_query_and_fragment() {
        assert_eq!(
            redact_url_for_log("https://user:secret@api.example.com:8443/oauth/callback?code=abc&state=xyz#frag"),
            "https://api.example.com:8443"
        );
        assert_eq!(redact_url_for_log("http://example.com?token=secret"), "http://example.com");
        assert_eq!(redact_url_for_log("https://example.com/a/b"), "https://example.com");
        assert_eq!(
            redact_url_for_log("https://imgur.com/delete/SECRET_DELETE_HASH"),
            "https://imgur.com"
        );
        assert_eq!(redact_url_for_log("file:///etc/passwd"), "<redacted>");
        assert_eq!(redact_url_for_log("-aCalculator"), "<redacted>");
        assert_eq!(redact_url_for_log("not a url"), "<redacted>");
        assert_eq!(redact_url_for_log("https://user@"), "<redacted>");
        assert_eq!(redact_url_for_log("https://attacker\\share/path"), "<redacted>");
    }
}
