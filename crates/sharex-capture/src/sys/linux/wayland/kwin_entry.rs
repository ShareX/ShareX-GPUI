//! The hidden `.desktop` entry that lets KWin give ScreenShot2 to a ShareX that was not installed as a package: an
//! AppImage, or a `.tar.gz` whose own entry starts a launcher script rather than this program.
//!
//! KWin takes the caller's `/proc/<pid>/exe` and looks for an application entry whose first `Exec` word, split as
//! `QProcess::splitCommand` does, is that very file, then reads `X-KDE-DBUS-Restricted-Interfaces` from it
//! (`fetchRestrictedDBusInterfacesFromPid` in KWin's `src/utils/serviceutils.h`).
//!
//! Each process writes its own `sharex-kwin-<pid>.desktop`, so one copy that exits cannot take another's away. It is
//! removed on exit; one left by a crash is removed by the next start.

use crate::health::KdeEntryProbe;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const INTERFACE: &str = "org.kde.KWin.ScreenShot2";
const INTERFACES_KEY: &str = "X-KDE-DBUS-Restricted-Interfaces";
/// The line that says an entry was written here, and may be replaced or removed.
const MARKER: &str = "X-ShareX-Temporary=kwin-screenshot";
const PREFIX: &str = "sharex-kwin-";
const SUFFIX: &str = ".desktop";
/// How long KDE has to notice a new entry.
const NOTICE_TIMEOUT: Duration = Duration::from_secs(10);
const NOTICE_INTERVAL: Duration = Duration::from_millis(250);
/// Larger than any real desktop entry.
const ENTRY_LIMIT: u64 = 256 * 1024;

/// Set while KDE may not have seen the entry yet.
static PENDING: AtomicBool = AtomicBool::new(false);
/// The entry this process wrote, and whether it is on its way out, so nothing is written after that.
static ENTRY: Mutex<(Option<PathBuf>, bool)> = Mutex::new((None, false));

/// Whether KWin is not worth asking yet: captures use the portal meanwhile rather than wait.
pub(crate) fn pending() -> bool {
    PENDING.load(Ordering::Acquire)
}

/// Writes the entry, on a thread of its own, where this program needs one. The caller has checked that this is an
/// unsandboxed KDE Wayland session.
pub(crate) fn prepare() {
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("kwin-entry".into()).spawn(|| {
        match install() {
            Ok(true) => wait_until_allowed(),
            Ok(false) => {}
            Err(e) => log::warn!("cannot write the desktop entry KDE needs for direct screenshots: {e}"),
        }
        PENDING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        PENDING.store(false, Ordering::Release);
    }
}

/// Removes this process's entry.
pub(crate) fn remove() {
    let Ok(mut entry) = ENTRY.lock() else { return };
    entry.1 = true;
    if let Some(path) = entry.0.take()
        && is_ours(&path)
        && let Err(e) = fs::remove_file(&path)
    {
        log::warn!("cannot remove {}: {e}", path.display());
    }
}

/// Removes stale entries, then writes one unless an installed entry already names this program: one that allows it is
/// enough, and one that does not is the user's or an administrator's choice. Whether it wrote.
fn install() -> std::io::Result<bool> {
    let Some(data_home) = data_home(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME")) else { return Ok(false) };
    let applications = data_home.join("applications");
    remove_stale(&applications, Path::new("/proc"), std::process::id());
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    if is_packaged(&exe) || installed_entry(&application_dirs(&data_home, std::env::var_os("XDG_DATA_DIRS")), &exe).is_some() {
        return Ok(false);
    }
    let Ok(mut entry) = ENTRY.lock() else { return Ok(false) };
    if entry.1 {
        return Ok(false);
    }
    let path = write(&applications, &exe, std::process::id())?;
    log::info!("wrote {} so that KDE allows direct screenshots", path.display());
    entry.0 = Some(path);
    Ok(true)
}

/// What `sharex --diagnose` says about the entry, by the same rules as [`install`]. Writes and removes nothing.
pub(crate) fn probe() -> std::io::Result<KdeEntryProbe> {
    let Some(data_home) = data_home(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME")) else {
        return Err(std::io::Error::other("neither XDG_DATA_HOME nor HOME is set"));
    };
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    Ok(probe_in(&application_dirs(&data_home, std::env::var_os("XDG_DATA_DIRS")), &exe))
}

fn probe_in(dirs: &[PathBuf], exe: &Path) -> KdeEntryProbe {
    match installed_entry(dirs, exe) {
        Some(true) => KdeEntryProbe::Installed,
        _ if is_packaged(exe) => KdeEntryProbe::PackageEntryMissing,
        Some(false) => KdeEntryProbe::NotAllowed,
        None => KdeEntryProbe::Temporary,
    }
}

/// A `.deb`, `.rpm` or distribution package: its own entry is what allows it, and nothing is written for it.
fn is_packaged(exe: &Path) -> bool {
    exe.starts_with("/usr") && !exe.starts_with("/usr/local")
}

fn data_home(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |p: Option<OsString>| p.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(xdg).or_else(|| Some(absolute(home)?.join(".local/share")))
}

/// Where KDE reads application entries from, the user's first.
fn application_dirs(data_home: &Path, data_dirs: Option<OsString>) -> Vec<PathBuf> {
    let data_dirs = data_dirs.filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(data_home.to_owned())
        .chain(std::env::split_paths(&data_dirs).filter(|p| p.is_absolute()))
        .map(|p| p.join("applications"))
        .collect()
}

/// Whether the installed entries that name `exe` allow it; `None` when none names it. ShareX's temporary ones do not
/// count. An entry hides another of the same name further down the list, as in KDE: what a hidden one allows does not
/// count, but it still names the program, so hiding it is a choice to respect.
fn installed_entry(dirs: &[PathBuf], exe: &Path) -> Option<bool> {
    let mut seen = HashSet::new();
    dirs.iter().filter_map(|dir| installed_entry_in(dir, dir, exe, &mut seen, 4)).reduce(|a, b| a || b)
}

fn installed_entry_in(root: &Path, dir: &Path, exe: &Path, seen: &mut HashSet<PathBuf>, depth: u8) -> Option<bool> {
    let entries = fs::read_dir(dir).ok()?;
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.is_dir() {
                return depth.checked_sub(1).and_then(|depth| installed_entry_in(root, &path, exe, seen, depth));
            }
            if path.extension().is_none_or(|x| x != "desktop") {
                return None;
            }
            let first = seen.insert(path.strip_prefix(root).unwrap_or(&path).to_owned());
            let text = read(&path).filter(|t| !t.lines().any(|l| l == MARKER))?;
            (exec_target(&text).as_deref() == Some(exe)).then(|| first && allows(&text))
        })
        .reduce(|a, b| a || b)
}

fn read(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(ENTRY_LIMIT).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The value of `key` in the `[Desktop Entry]` group, with the file format's escapes undone.
fn value(text: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if inside
            && let Some((k, v)) = line.split_once('=')
            && k.trim_end() == key
        {
            return Some(unescape(v.trim_start()));
        }
    }
    None
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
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
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// The program of a command line, as Qt's `QProcess::splitCommand` reads it: double quotes group, three in a row are
/// one quote, and a backslash is an ordinary character.
fn program(command: &str) -> Option<String> {
    let (mut word, mut quotes, mut quoted) = (String::new(), 0, false);
    for c in command.chars() {
        if c == '"' {
            quotes += 1;
            if quotes == 3 {
                quotes = 0;
                word.push('"');
            }
            continue;
        }
        if quotes > 0 {
            if quotes == 1 {
                quoted = !quoted;
            }
            quotes = 0;
        }
        if !quoted && c.is_whitespace() {
            if !word.is_empty() {
                break;
            }
        } else {
            word.push(c);
        }
    }
    (!word.is_empty()).then_some(word)
}

/// The file an entry's `Exec` starts, when it names it by its path.
fn exec_target(text: &str) -> Option<PathBuf> {
    let program = PathBuf::from(program(&value(text, "Exec")?)?);
    program.is_absolute().then(|| fs::canonicalize(program).ok()).flatten()
}

fn allows(text: &str) -> bool {
    value(text, "Hidden").as_deref() != Some("true")
        && value(text, INTERFACES_KEY).is_some_and(|l| l.split([',', ';']).any(|i| i.trim() == INTERFACE))
}

/// The entry for `exe`; `None` for a path a desktop entry cannot hold.
fn contents(exe: &Path) -> Option<String> {
    let path = exe.to_str().filter(|p| !p.chars().any(char::is_control))?;
    // For `QProcess::splitCommand`, then for the file: KWin reads it that way round. The entry is never launched, so
    // the launcher's own quoting rules (and `%%`) do not apply.
    let exec = path.replace('"', "\"\"\"").replace('\\', "\\\\");
    Some(format!("[Desktop Entry]\nType=Application\nName=ShareX\nExec=\"{exec}\"\nNoDisplay=true\n{INTERFACES_KEY}={INTERFACE}\n{MARKER}\n"))
}

/// A plain file, not a link, with the marker line.
fn is_ours(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) && read(path).is_some_and(|t| t.lines().any(|l| l == MARKER))
}

/// Writes `pid`'s entry whole or not at all, and never over a file or link that is not ours.
fn write(applications: &Path, exe: &Path, pid: u32) -> std::io::Result<PathBuf> {
    let text = contents(exe).ok_or_else(|| std::io::Error::other("this program's path cannot be written in a desktop entry"))?;
    fs::create_dir_all(applications)?;
    let path = applications.join(format!("{PREFIX}{pid}{SUFFIX}"));
    if fs::symlink_metadata(&path).is_ok() && !is_ours(&path) {
        return Err(std::io::Error::new(ErrorKind::AlreadyExists, format!("{} is not ShareX's", path.display())));
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let temporary = applications.join(format!(".{PREFIX}{pid}-{nanos}.tmp"));
    // `create_new` fails on anything already there, a link too.
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&temporary)?;
    let written = file.write_all(text.as_bytes()).and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map(|()| path)
}

/// Removes temporary entries whose process is gone, or is now another program, and any left under this process's id.
fn remove_stale(applications: &Path, proc: &Path, own: u32) {
    let Ok(entries) = fs::read_dir(applications) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(pid) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?.parse::<u32>().ok()) else {
            continue;
        };
        if !is_ours(&path) {
            continue;
        }
        // A program that this user may not look at is another user's, so not the copy that wrote the entry.
        let running = fs::read_link(proc.join(pid.to_string()).join("exe"))
            .is_ok_and(|exe| read(&path).and_then(|t| exec_target(&t)) == Some(exe));
        if (pid == own || !running)
            && let Err(e) = fs::remove_file(&path)
        {
            log::warn!("cannot remove the stale {}: {e}", path.display());
        }
    }
}

/// Asks KWin until it stops saying this program is not authorized, for up to [`NOTICE_TIMEOUT`].
fn wait_until_allowed() {
    let start = Instant::now();
    while start.elapsed() < NOTICE_TIMEOUT && ENTRY.lock().is_ok_and(|e| !e.1) {
        match futures_lite::future::block_on(super::kwin::authorized()) {
            Ok(true) => return log::debug!("KWin allows direct screenshots after {:?}", start.elapsed()),
            Ok(false) => std::thread::sleep(NOTICE_INTERVAL),
            Err(e) => return log::debug!("cannot ask KWin whether direct screenshots are allowed: {e:#}"),
        }
    }
    log::debug!("KWin has not allowed direct screenshots within {NOTICE_TIMEOUT:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary folder, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("sharex-kwin-entry-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entry(exec: &str, extra: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nExec={exec}\n{extra}")
    }

    const ALLOW: &str = "X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n";

    #[test]
    fn the_exec_path_reads_back_as_kwin_reads_it() {
        for path in ["/tmp/.mount_ShareXab/usr/bin/sharex", "/home/a b/100%/$HOME `x`/sharex", r#"/home/a/"q"/back\slash\s/sharex"#] {
            let text = contents(Path::new(path)).unwrap();
            assert_eq!(program(&value(&text, "Exec").unwrap()).as_deref(), Some(path), "{text}");
            assert_eq!(value(&text, INTERFACES_KEY).as_deref(), Some(INTERFACE));
        }
        assert_eq!(contents(Path::new("/tmp/a\nExec=evil")), None);
        assert_eq!(program("sharex %F").as_deref(), Some("sharex"));
        assert_eq!(program("\"/a b/sharex\" -x").as_deref(), Some("/a b/sharex"));
        assert_eq!(program("   "), None);
    }

    #[test]
    fn an_installed_entry_for_this_program_decides() {
        let folder = Folder::new("installed");
        let exe = folder.0.join("sharex");
        fs::write(&exe, "").unwrap();
        std::os::unix::fs::symlink(&exe, folder.0.join("link")).unwrap();
        fs::write(folder.0.join("launcher"), "").unwrap();
        let (user, system) = (folder.0.join("user"), folder.0.join("system"));
        fs::create_dir_all(user.join("vendor")).unwrap();
        fs::create_dir_all(system.join("vendor")).unwrap();
        let dirs = [user.clone(), system.clone()];
        let at = |name: &str| folder.0.join(name).display().to_string();

        // None of these names this program.
        fs::write(system.join("launcher.desktop"), entry(&at("launcher"), ALLOW)).unwrap();
        fs::write(system.join("ours.desktop"), entry(&at("sharex"), &format!("{ALLOW}{MARKER}\n"))).unwrap();
        fs::write(system.join("action.desktop"), entry("true", &format!("[Desktop Action a]\nExec={}\n{ALLOW}", at("sharex")))).unwrap();
        assert_eq!(installed_entry(&dirs, &exe), None);
        assert_eq!(probe_in(&dirs, &exe), KdeEntryProbe::Temporary);
        assert_eq!(probe_in(&dirs, Path::new("/usr/lib/sharex/sharex")), KdeEntryProbe::PackageEntryMissing);

        // Without the interface, or hidden: a choice, so no temporary entry goes around it.
        for extra in [String::new(), format!("Hidden=true\n{ALLOW}")] {
            fs::write(system.join("plain.desktop"), entry(&at("sharex"), &extra)).unwrap();
            assert_eq!(installed_entry(&dirs, &exe), Some(false), "{extra}");
            assert_eq!(probe_in(&dirs, &exe), KdeEntryProbe::NotAllowed);
        }

        // One that allows it is enough.
        fs::write(system.join("vendor/real.desktop"), entry(&format!("{} %F", at("link")), ALLOW)).unwrap();
        assert_eq!(probe_in(&dirs, &exe), KdeEntryProbe::Installed);

        // The user's entry of the same name hides it, whatever it holds.
        fs::remove_file(system.join("plain.desktop")).unwrap();
        for text in [entry(&at("launcher"), ALLOW), "[Desktop Entry]\nHidden=true\n".to_owned()] {
            fs::write(user.join("vendor/real.desktop"), text).unwrap();
            assert_eq!(probe_in(&dirs, &exe), KdeEntryProbe::NotAllowed);
        }
    }

    #[test]
    fn never_writes_over_what_is_not_ours() {
        let folder = Folder::new("foreign");
        let target = folder.0.join("target");
        fs::write(&target, format!("{MARKER}\n")).unwrap();
        let link = folder.0.join(format!("{PREFIX}7{SUFFIX}"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(write(&folder.0, Path::new("/opt/sharex"), 7).is_err());
        let foreign = folder.0.join(format!("{PREFIX}8{SUFFIX}"));
        fs::write(&foreign, "mine").unwrap();
        assert!(write(&folder.0, Path::new("/opt/sharex"), 8).is_err());
        remove_stale(&folder.0, &folder.0.join("no-proc"), 9);
        assert!(fs::symlink_metadata(&link).is_ok());
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&target).unwrap(), format!("{MARKER}\n"));
    }

    #[test]
    fn stale_entries_go_and_a_running_copys_stays() {
        let folder = Folder::new("stale");
        let exe = folder.0.join("sharex");
        fs::write(&exe, "").unwrap();
        let apps = folder.0.join("applications");
        let proc = folder.0.join("proc");
        let running = |pid: u32, program: &Path| {
            fs::create_dir_all(proc.join(pid.to_string())).unwrap();
            std::os::unix::fs::symlink(program, proc.join(pid.to_string()).join("exe")).unwrap();
        };
        let [own, other, dead, reused] = [1, 2, 3, 4].map(|pid| write(&apps, &exe, pid).unwrap());
        // Writing again replaces our own entry.
        write(&apps, &exe, 1).unwrap();
        running(2, &exe);
        running(4, Path::new("/usr/bin/true"));
        remove_stale(&apps, &proc, 9);
        assert_eq!([&own, &other, &dead, &reused].map(|p| p.exists()), [false, true, false, false]);
        assert_eq!(fs::read_dir(&apps).unwrap().count(), 1);

        // Its program is gone (an unmounted AppImage), whatever has the id now.
        fs::remove_file(&exe).unwrap();
        remove_stale(&apps, &proc, 9);
        assert!(!other.exists());
    }

    #[test]
    fn an_entry_whose_id_went_to_another_users_program_goes() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = Folder::new("denied");
        let exe = folder.0.join("sharex");
        fs::write(&exe, "").unwrap();
        let entry = write(&folder.0.join("applications"), &exe, 2).unwrap();
        let proc = folder.0.join("proc");
        fs::create_dir_all(proc.join("2")).unwrap();
        fs::set_permissions(proc.join("2"), fs::Permissions::from_mode(0o000)).unwrap();
        remove_stale(&folder.0.join("applications"), &proc, 9);
        fs::set_permissions(proc.join("2"), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!entry.exists());
    }

    #[test]
    fn packaged_programs_and_data_folders() {
        assert!(is_packaged(Path::new("/usr/lib/sharex/sharex")));
        assert!(!is_packaged(Path::new("/usr/local/lib/sharex/sharex")));
        assert!(!is_packaged(Path::new("/tmp/.mount_x/usr/bin/sharex")));
        assert_eq!(data_home(None, Some("/home/a".into())), Some("/home/a/.local/share".into()));
        assert_eq!(data_home(Some("relative".into()), Some("/home/a".into())), Some("/home/a/.local/share".into()));
        assert_eq!(data_home(Some("/d".into()), None), Some("/d".into()));
        assert_eq!(application_dirs(Path::new("/h"), None), ["/h/applications", "/usr/local/share/applications", "/usr/share/applications"].map(PathBuf::from));
    }
}
