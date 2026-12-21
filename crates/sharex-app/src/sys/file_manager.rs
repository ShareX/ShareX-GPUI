//! Linux file manager entries (#399, #1460): "Upload with ShareX" and "Edit with ShareX Image editor" in the context
//! menus of the file managers whose menus are plain files in the user's data or config folder. The C# app has no
//! equivalent (its shell integration is the Windows registry), so the design is ours (D007).
//!
//! | Where | What | Read by |
//! | --- | --- | --- |
//! | `~/.local/share/kio/servicemenus/sharex-<action>.desktop` | service menu | Dolphin |
//! | `~/.local/share/nemo/actions/sharex-<action>.nemo_action` | action | Nemo |
//! | `~/.local/share/nautilus/scripts/<menu text>` | executable script | Nautilus (Scripts submenu) |
//! | `~/.local/share/Thunar/sendto/sharex-<action>.desktop` | application entry | Thunar (Send To submenu) |
//! | `~/.config/caja/scripts/<menu text>` | executable script, as Nautilus's | Caja (Scripts submenu) |
//!
//! There is deliberately no `.desktop` entry of ShareX's own in `applications`: no file manager shows
//! `[Desktop Action]` groups of other applications, and an entry with a `MimeType` would make ShareX an "Open With"
//! application for images. Thunar's custom actions live in one `uca.xml` that Thunar itself rewrites, so ShareX uses
//! its Send To folder instead. macOS Quick Actions need a bundle, so macOS keeps showing nothing.
//!
//! Every builder here is a pure function of the executable, the action and the menu text. [`set`] and [`is_on`] take
//! the user's folders ([`Homes`]) and what is installed ([`Detect`]) as parameters, so the tests write under a temp
//! folder. A file is ShareX's only when it is a regular file (not a symlink) with the [`MARKER`] line: [`set`]
//! never overwrites or deletes any other file, and writes through a temp file and a rename.
//!
//! A manager is written only when its own folder is there (`kio` or `dolphin`, `nemo`, `nautilus` in the data folder,
//! `Thunar`, `caja` in the config folder) and the manager is installed (its program on `PATH` or its application
//! entry in an application folder), so turning an option on does not litter the home folder. When none qualifies
//! nothing is written and [`set`] says so.
//! Commands are never built as shell strings: the files pass the executable in quotes and the selection as `%F` or
//! `%f`; only the Nautilus and Caja script is a shell script, and it quotes the executable with single quotes and turns
//! every argument into an absolute path first, so a file named `-silent.png` is never read as a switch.

// Only Linux shows the options; the builders still compile (and are tested) everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod dolphin;
mod nautilus;
mod nemo;
mod thunar;

use std::path::{Path, PathBuf};

/// The first line of every file ShareX writes, as a comment. Files without it are never overwritten or removed.
pub const MARKER: &str = "# Created by ShareX";
const ACTION_TAG: &str = "# ShareX-Action: ";

/// What an entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// "Upload with ShareX": the selected files and folders, as `sharex PATH...` does.
    Upload,
    /// "Edit with ShareX Image editor": one image, as `sharex -ImageEditor PATH` does.
    EditImage,
}

pub const ACTIONS: [Action; 2] = [Action::Upload, Action::EditImage];

impl Action {
    fn id(self) -> &'static str {
        match self {
            Action::Upload => "upload",
            Action::EditImage => "edit-image",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        ACTIONS.into_iter().find(|a| a.id() == id.trim())
    }

    /// The `[Desktop Action ...]` group name.
    fn group(self) -> &'static str {
        match self {
            Action::Upload => "ShareXUpload",
            Action::EditImage => "ShareXEditImage",
        }
    }

    /// The command line's arguments before the selection.
    fn switches(self) -> &'static [&'static str] {
        match self {
            Action::Upload => &[],
            Action::EditImage => &["-ImageEditor"],
        }
    }

    /// The desktop entry field code for the selection: every file, or one file for the image editor (which opens
    /// one image; the file manager starts it once per file).
    fn field_code(self) -> &'static str {
        match self {
            Action::Upload => "%F",
            Action::EditImage => "%f",
        }
    }

    /// The MIME types the entry applies to, in the desktop entry list syntax.
    fn mime_types(self) -> &'static str {
        match self {
            Action::Upload => "all/allfiles;inode/directory;",
            Action::EditImage => "image/*;",
        }
    }
}

/// The menu text of each action, in the current language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    pub upload: String,
    pub edit_image: String,
}

impl Labels {
    pub fn get(&self, action: Action) -> &str {
        match action {
            Action::Upload => &self.upload,
            Action::EditImage => &self.edit_image,
        }
    }
}

/// An `Exec` value of a desktop entry: the executable in quotes (reserved characters escaped as the Desktop Entry
/// Specification says, and the backslashes doubled again for the string value), the switches, then the field code.
pub(crate) fn exec_line(exe: &Path, action: Action, field_code: &str) -> String {
    exec_line_with(&desktop_quote(&exe.to_string_lossy()), action, field_code)
}

/// The same with the executable already quoted (Nemo quotes it without doubling `%`).
pub(crate) fn exec_line_with(quoted_exe: &str, action: Action, field_code: &str) -> String {
    let mut line = quoted_exe.to_string();
    for switch in action.switches() {
        line.push(' ');
        line.push_str(switch);
    }
    line.push(' ');
    line.push_str(field_code);
    line
}

/// One quoted argument of an `Exec` value. A literal backslash needs four backslashes in the file, a quote two plus
/// the quote, and `%` is doubled so it is not a field code.
pub(crate) fn desktop_quote(arg: &str) -> String {
    desktop_quote_with(arg, true)
}

/// [`desktop_quote`], optionally leaving `%` alone: Nemo does not unescape `%%` in `Exec`.
pub(crate) fn desktop_quote_with(arg: &str, double_percent: bool) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' if double_percent => out.push_str("%%"),
            // A line break would end the `Exec=` line, so the value escapes it (as the autostart entry does).
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A localized menu text as a desktop entry value: one line, with a leading backslash or control character escaped.
pub(crate) fn desktop_value(text: &str) -> String {
    text.replace('\\', "\\\\").replace(['\n', '\r'], " ")
}

/// One word for `/bin/sh`: in single quotes, a quote inside written as `'\''`.
pub(crate) fn sh_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// The marker and the action tags every file starts with.
pub(crate) fn header(actions: &[Action]) -> String {
    let mut out = format!("{MARKER}\n");
    for action in actions {
        out.push_str(ACTION_TAG);
        out.push_str(action.id());
        out.push('\n');
    }
    out
}

/// Whether ShareX wrote these contents.
pub fn is_ours(contents: &str) -> bool {
    contents.lines().any(|l| l.trim_end() == MARKER)
}

/// The actions a ShareX file provides.
fn actions_in(contents: &str) -> Vec<Action> {
    if !is_ours(contents) {
        return Vec::new();
    }
    contents.lines().filter_map(|l| l.strip_prefix(ACTION_TAG)).filter_map(Action::from_id).collect()
}

/// The user's folders the file managers read their menus from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Homes {
    /// `XDG_DATA_HOME` (`~/.local/share`).
    pub data: PathBuf,
    /// `XDG_CONFIG_HOME` (`~/.config`).
    pub config: PathBuf,
}

/// The file managers, one file per action each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Manager {
    Dolphin,
    Nemo,
    Nautilus,
    Thunar,
    Caja,
}

const MANAGERS: [Manager; 5] = [Manager::Dolphin, Manager::Nemo, Manager::Nautilus, Manager::Thunar, Manager::Caja];

impl Manager {
    /// The manager's own folders, which it makes on its first start: when none is there the manager is not used, and
    /// nothing is written. Dolphin makes `dolphin` in the data folder but never `kio`, which only exists once some
    /// service menu was installed, so either counts for it.
    fn marker_dirs(self, homes: &Homes) -> Vec<PathBuf> {
        match self {
            Manager::Dolphin => vec![homes.data.join("kio"), homes.data.join("dolphin")],
            Manager::Nemo => vec![homes.data.join("nemo")],
            Manager::Nautilus => vec![homes.data.join("nautilus")],
            Manager::Thunar => vec![homes.config.join("Thunar")],
            Manager::Caja => vec![homes.config.join("caja")],
        }
    }

    fn in_use(self, homes: &Homes) -> bool {
        self.marker_dirs(homes).iter().any(|d| d.is_dir())
    }

    fn dir(self, homes: &Homes) -> PathBuf {
        match self {
            Manager::Dolphin => homes.data.join("kio/servicemenus"),
            Manager::Nemo => homes.data.join("nemo/actions"),
            Manager::Nautilus => homes.data.join("nautilus/scripts"),
            Manager::Thunar => homes.data.join("Thunar/sendto"),
            Manager::Caja => homes.config.join("caja/scripts"),
        }
    }

    fn file_name(self, action: Action, label: &str) -> String {
        match self {
            Manager::Dolphin => dolphin::file_name(action),
            Manager::Nemo => nemo::file_name(action),
            Manager::Nautilus | Manager::Caja => nautilus::file_name(label),
            Manager::Thunar => thunar::file_name(action),
        }
    }

    fn contents(self, exe: &Path, action: Action, label: &str) -> String {
        match self {
            Manager::Dolphin => dolphin::build(exe, action, label),
            Manager::Nemo => nemo::build(exe, action, label),
            // Caja is a fork of Nautilus and runs its scripts the same way: the selection as arguments relative to the
            // working folder.
            Manager::Nautilus | Manager::Caja => nautilus::build(exe, action),
            Manager::Thunar => thunar::build(exe, action, label),
        }
    }

    /// Dolphin ignores a user's service menu that is not executable; Nautilus and Caja run scripts.
    fn executable(self) -> bool {
        matches!(self, Manager::Dolphin | Manager::Nautilus | Manager::Caja)
    }
}

fn read_small(path: &Path) -> Option<String> {
    // A symlink is never ShareX's own file: it could point anywhere.
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The ShareX files in `dir` that provide `action`.
fn owned_files(dir: &Path, action: Action) -> Vec<(PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let contents = read_small(&path)?;
            actions_in(&contents).contains(&action).then_some((path, contents))
        })
        .collect()
}

/// What is installed, to tell which file managers are in use.
#[derive(Clone, Debug, Default)]
pub struct Detect {
    /// The folders of `PATH`.
    pub path_dirs: Vec<PathBuf>,
    /// The folders with application entries (`/usr/share/applications` and its relatives).
    pub application_dirs: Vec<PathBuf>,
}

impl Detect {
    pub fn system() -> Self {
        let path_dirs = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        let application_dirs = ["/usr/share/applications", "/usr/local/share/applications", "/var/lib/flatpak/exports/share/applications"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        Detect { path_dirs, application_dirs }
    }

    fn installed(&self, manager: Manager) -> bool {
        let (program, entries): (&str, &[&str]) = match manager {
            Manager::Dolphin => ("dolphin", &["org.kde.dolphin.desktop"]),
            Manager::Nemo => ("nemo", &["nemo.desktop"]),
            Manager::Nautilus => ("nautilus", &["org.gnome.Nautilus.desktop", "nautilus.desktop"]),
            Manager::Thunar => ("thunar", &["thunar.desktop", "Thunar.desktop", "org.xfce.Thunar.desktop"]),
            Manager::Caja => ("caja", &["caja.desktop", "caja-browser.desktop"]),
        };
        self.path_dirs.iter().any(|d| d.join(program).is_file()) || self.application_dirs.iter().any(|d| entries.iter().any(|e| d.join(e).is_file()))
    }
}

/// Whether the option is on: some ShareX file provides the action and starts this executable.
pub fn is_on(homes: &Homes, exe: &Path, action: Action) -> bool {
    let desktop = desktop_quote(&exe.to_string_lossy());
    let nemo = desktop_quote_with(&exe.to_string_lossy(), false);
    let sh = sh_quote(&exe.to_string_lossy());
    let points_here = |contents: &str| contents.contains(&desktop) || contents.contains(&nemo) || contents.contains(&sh);
    MANAGERS.iter().any(|m| owned_files(&m.dir(homes), action).iter().any(|(_, c)| points_here(c)))
}

/// Turns the option on (writing the files for the file managers that are there) or off (removing every ShareX file
/// of the action, whichever executable it starts). Files that are not ShareX's are left alone and reported. Turning
/// it on when no supported file manager is found writes nothing and fails.
pub fn set(homes: &Homes, exe: &Path, labels: &Labels, action: Action, on: bool, detect: &Detect) -> Result<(), String> {
    let exe_text = exe.to_string_lossy();
    if on && (exe_text.is_empty() || exe_text.contains(['\n', '\r', '\0'])) {
        return Err(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_ExecutableNotUsableInMenu).into());
    }
    let mut errors = Vec::new();
    let label = labels.get(action);
    let mut written = 0;
    for manager in MANAGERS {
        let dir = manager.dir(homes);
        for (path, _) in owned_files(&dir, action) {
            if let Err(e) = std::fs::remove_file(&path) {
                errors.push(format!("{}: {e}", path.display()));
            }
        }
        if !on || !manager.in_use(homes) || !detect.installed(manager) {
            continue;
        }
        if manager == Manager::Nemo && exe_text.contains('%') {
            errors.push(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_NemoPercentSign).to_string());
            continue;
        }
        let path = dir.join(manager.file_name(action, label));
        match write_ours(&path, &manager.contents(exe, action, label), manager.executable()) {
            Ok(()) => written += 1,
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if on && written == 0 && errors.is_empty() {
        errors.push(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_NoFileManagerFound).into());
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

fn not_ours() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_FileInTheWay))
}

/// Writes a file through a temp file in the same folder and a rename, unless one that is not ShareX's (or a symlink)
/// is in the way.
fn write_ours(path: &Path, contents: &str, executable: bool) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok() && !read_small(path).as_deref().is_some_and(is_ours) {
        return Err(not_ours());
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".sharex-{}.tmp", std::process::id()));
    let result = (|| {
        std::fs::write(&temp, contents)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }))?;
        }
        #[cfg(not(unix))]
        let _ = executable;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sharex-fm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn labels() -> Labels {
        Labels { upload: "Upload with ShareX".into(), edit_image: "Edit with ShareX Image editor".into() }
    }

    fn exe() -> PathBuf {
        PathBuf::from("/opt/Share X/sharex")
    }

    #[test]
    fn desktop_quote_escapes_what_the_specification_reserves() {
        assert_eq!(desktop_quote("/opt/Share X/sharex"), "\"/opt/Share X/sharex\"");
        assert_eq!(desktop_quote(r#"/a/it"s"#), r#""/a/it\\"s""#);
        assert_eq!(desktop_quote("/a/$b`c"), r#""/a/\\$b\\`c""#);
        assert_eq!(desktop_quote(r"/a\b"), r#""/a\\\\b""#);
        assert_eq!(desktop_quote("/100%/x"), "\"/100%%/x\"");
    }

    #[test]
    fn sh_quote_uses_single_quotes() {
        assert_eq!(sh_quote("/opt/Share X/sharex"), "'/opt/Share X/sharex'");
        assert_eq!(sh_quote("/a/it's"), r"'/a/it'\''s'");
    }

    #[test]
    fn exec_lines_pass_the_selection_as_field_codes() {
        assert_eq!(exec_line(&exe(), Action::Upload, "%F"), "\"/opt/Share X/sharex\" %F");
        assert_eq!(exec_line(&exe(), Action::EditImage, "%f"), "\"/opt/Share X/sharex\" -ImageEditor %f");
    }

    #[test]
    fn only_files_with_the_marker_are_ours() {
        assert!(is_ours("# Created by ShareX\nx"));
        assert!(!is_ours("[Desktop Entry]\n# Created by ShareX later\n"));
        assert_eq!(actions_in(&format!("{}[x]", header(&[Action::Upload, Action::EditImage]))), ACTIONS.to_vec());
        assert!(actions_in("# ShareX-Action: upload\n").is_empty());
    }

    /// Every manager is "installed" through a fake program on a fake `PATH`.
    fn detect(root: &Path, managers: &[&str]) -> Detect {
        let bin = root.join("fake-bin");
        std::fs::create_dir_all(&bin).unwrap();
        for m in managers {
            std::fs::write(bin.join(m), "").unwrap();
        }
        Detect { path_dirs: vec![bin], application_dirs: Vec::new() }
    }

    fn all(root: &Path) -> Detect {
        detect(root, &["dolphin", "nemo", "nautilus", "thunar", "caja"])
    }

    /// The temp folder as the data folder, with the config folder inside it.
    fn homes(data: &Path) -> Homes {
        Homes { data: data.to_path_buf(), config: data.join("config") }
    }

    fn folders(data: &Path, names: &[&str]) {
        for d in names {
            std::fs::create_dir_all(data.join(d)).unwrap();
        }
    }

    #[test]
    fn install_writes_the_files_for_the_managers_that_are_there_and_status_reads_them() {
        let data = temp("install");
        folders(&data, &["kio", "nemo", "nautilus", "config/Thunar", "config/caja"]);
        let d = all(&data);
        assert!(!is_on(&homes(&data), &exe(), Action::Upload));
        set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap();
        assert!(is_on(&homes(&data), &exe(), Action::Upload));
        assert!(!is_on(&homes(&data), &exe(), Action::EditImage));
        assert!(!is_on(&homes(&data), Path::new("/other/sharex"), Action::Upload));
        assert!(data.join("kio/servicemenus/sharex-upload.desktop").is_file());
        assert!(data.join("nemo/actions/sharex-upload.nemo_action").is_file());
        assert!(data.join("nautilus/scripts/Upload with ShareX").is_file());
        assert!(data.join("Thunar/sendto/sharex-upload.desktop").is_file());
        assert!(data.join("config/caja/scripts/Upload with ShareX").is_file());
        assert!(!data.join("applications").exists(), "no desktop entry of ShareX's own");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &str| std::fs::metadata(data.join(p)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode("nautilus/scripts/Upload with ShareX"), 0o755);
            assert_eq!(mode("kio/servicemenus/sharex-upload.desktop"), 0o755);
            assert_eq!(mode("nemo/actions/sharex-upload.nemo_action"), 0o644);
            assert_eq!(mode("Thunar/sendto/sharex-upload.desktop"), 0o644);
            assert_eq!(mode("config/caja/scripts/Upload with ShareX"), 0o755);
        }
        set(&homes(&data), &exe(), &labels(), Action::EditImage, true, &d).unwrap();
        set(&homes(&data), &exe(), &labels(), Action::Upload, false, &d).unwrap();
        assert!(!is_on(&homes(&data), &exe(), Action::Upload));
        assert!(is_on(&homes(&data), &exe(), Action::EditImage));
        set(&homes(&data), &exe(), &labels(), Action::EditImage, false, &d).unwrap();
        for dir in ["kio/servicemenus", "nemo/actions", "nautilus/scripts", "Thunar/sendto", "config/caja/scripts"] {
            assert_eq!(std::fs::read_dir(data.join(dir)).unwrap().count(), 0, "{dir}");
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn with_no_manager_folder_nothing_is_written_and_the_option_stays_off() {
        let data = temp("none");
        let err = set(&homes(&data), &exe(), &labels(), Action::Upload, true, &all(&data)).unwrap_err();
        assert!(err.contains("No supported file manager found"), "{err}");
        assert!(!is_on(&homes(&data), &exe(), Action::Upload));
        for d in ["kio", "nemo", "nautilus", "Thunar", "config", "applications"] {
            assert!(!data.join(d).exists(), "{d}");
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn thunar_and_caja_are_found_by_their_config_folders_and_get_both_entries() {
        let data = temp("thunar-caja");
        // Thunar makes `~/.config/Thunar` on its first start, but not `~/.local/share/Thunar`, where Send To reads.
        folders(&data, &["config/Thunar", "config/caja"]);
        let d = detect(&data, &["thunar", "caja"]);
        for action in ACTIONS {
            set(&homes(&data), &exe(), &labels(), action, true, &d).unwrap();
        }
        let mut sendto: Vec<_> = std::fs::read_dir(data.join("Thunar/sendto")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        sendto.sort();
        assert_eq!(sendto, ["sharex-edit-image.desktop", "sharex-upload.desktop"]);
        let edit = std::fs::read_to_string(data.join("Thunar/sendto/sharex-edit-image.desktop")).unwrap();
        assert!(edit.starts_with(MARKER) && edit.contains("-ImageEditor %f"), "{edit}");
        let mut scripts: Vec<_> = std::fs::read_dir(data.join("config/caja/scripts")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        scripts.sort();
        assert_eq!(scripts, ["Edit with ShareX Image editor", "Upload with ShareX"]);
        assert!(std::fs::read_to_string(data.join("config/caja/scripts/Upload with ShareX")).unwrap().starts_with("#!/bin/sh
# Created by ShareX
"));
        // A file of the user's own in the same folders stays.
        std::fs::write(data.join("Thunar/sendto/mine.desktop"), "[Desktop Entry]
").unwrap();
        for action in ACTIONS {
            assert!(is_on(&homes(&data), &exe(), action));
            set(&homes(&data), &exe(), &labels(), action, false, &d).unwrap();
            assert!(!is_on(&homes(&data), &exe(), action));
        }
        let left: Vec<_> = std::fs::read_dir(data.join("Thunar/sendto")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("mine.desktop")]);
        assert_eq!(std::fs::read_dir(data.join("config/caja/scripts")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn thunar_and_caja_without_their_config_folder_are_not_written() {
        let data = temp("thunar-caja-unused");
        // Data folders of the same names are not what Thunar and Caja make: only the config folders count.
        folders(&data, &["Thunar", "caja"]);
        let err = set(&homes(&data), &exe(), &labels(), Action::Upload, true, &detect(&data, &["thunar", "caja"])).unwrap_err();
        assert!(err.contains("Thunar or Caja"), "{err}");
        assert!(!data.join("Thunar/sendto").exists() && !data.join("config").exists());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn dolphins_own_folder_is_enough_without_kio() {
        // A fresh Dolphin user has `~/.local/share/dolphin` but no `kio` until some service menu is installed.
        let data = temp("dolphin-folder");
        folders(&data, &["dolphin"]);
        let d = detect(&data, &["dolphin"]);
        set(&homes(&data), &exe(), &labels(), Action::EditImage, true, &d).unwrap();
        assert!(data.join("kio/servicemenus/sharex-edit-image.desktop").is_file());
        assert!(is_on(&homes(&data), &exe(), Action::EditImage));
        set(&homes(&data), &exe(), &labels(), Action::EditImage, false, &d).unwrap();
        assert!(!is_on(&homes(&data), &exe(), Action::EditImage));
        assert_eq!(std::fs::read_dir(data.join("kio/servicemenus")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_folder_without_the_manager_installed_is_not_written() {
        let data = temp("not-installed");
        folders(&data, &["kio", "dolphin", "nemo", "nautilus"]);
        // Only Nemo is installed, through an application entry instead of a program.
        let apps = data.join("apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("nemo.desktop"), "").unwrap();
        let d = Detect { path_dirs: Vec::new(), application_dirs: vec![apps] };
        set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap();
        assert!(data.join("nemo/actions/sharex-upload.nemo_action").is_file());
        assert!(!data.join("kio/servicemenus").exists() && !data.join("nautilus/scripts").exists());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_foreign_file_with_the_same_name_is_left_alone() {
        let data = temp("foreign");
        folders(&data, &["kio/servicemenus", "nemo/actions"]);
        let foreign = data.join("kio/servicemenus/sharex-upload.desktop");
        std::fs::write(&foreign, "[Desktop Entry]\nName=Mine\n").unwrap();
        let d = detect(&data, &["dolphin", "nemo"]);
        let err = set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap_err();
        assert!(err.contains(sharex_l10n::tr(sharex_l10n::main::IntegrationHelpers_FileInTheWay)), "{err}");
        assert!(data.join("nemo/actions/sharex-upload.nemo_action").is_file(), "the other manager was still written");
        assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "[Desktop Entry]\nName=Mine\n");
        set(&homes(&data), &exe(), &labels(), Action::Upload, false, &d).unwrap();
        assert!(!data.join("nemo/actions/sharex-upload.nemo_action").exists());
        assert!(foreign.is_file());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_foreign_even_when_it_points_at_a_file_of_ours() {
        let data = temp("symlink");
        folders(&data, &["nemo/actions"]);
        let d = detect(&data, &["nemo"]);
        set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap();
        let real = data.join("nemo/actions/sharex-upload.nemo_action");
        let other = data.join("elsewhere.txt");
        std::fs::rename(&real, &other).unwrap();
        std::os::unix::fs::symlink(&other, &real).unwrap();
        let before = std::fs::read_to_string(&other).unwrap();
        assert!(set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).is_err());
        assert!(!is_on(&homes(&data), &exe(), Action::Upload));
        set(&homes(&data), &exe(), &labels(), Action::Upload, false, &d).unwrap();
        assert!(std::fs::symlink_metadata(&real).unwrap().file_type().is_symlink(), "the link is not removed");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), before);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn writing_leaves_no_temp_file_behind() {
        let data = temp("atomic");
        folders(&data, &["nemo/actions"]);
        let d = detect(&data, &["nemo"]);
        set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap();
        set(&homes(&data), &exe(), &labels(), Action::Upload, true, &d).unwrap();
        let names: Vec<_> = std::fs::read_dir(data.join("nemo/actions")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["sharex-upload.nemo_action".to_string()]);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn nemo_refuses_a_percent_sign_in_the_executable_path_and_the_others_still_get_it() {
        let data = temp("percent");
        folders(&data, &["nemo", "kio"]);
        let d = detect(&data, &["nemo", "dolphin"]);
        let err = set(&homes(&data), Path::new("/100%/sharex"), &labels(), Action::Upload, true, &d).unwrap_err();
        assert!(err.contains("Nemo") && err.contains("percent"), "{err}");
        assert!(!data.join("nemo/actions").exists());
        assert!(data.join("kio/servicemenus/sharex-upload.desktop").is_file());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn turning_on_replaces_an_entry_of_another_executable_and_survives_a_language_change() {
        let data = temp("replace");
        folders(&data, &["nautilus"]);
        let d = detect(&data, &["nautilus"]);
        set(&homes(&data), Path::new("/old/sharex"), &labels(), Action::Upload, true, &d).unwrap();
        let german = Labels { upload: "Mit ShareX hochladen".into(), ..labels() };
        set(&homes(&data), &exe(), &german, Action::Upload, true, &d).unwrap();
        assert!(is_on(&homes(&data), &exe(), Action::Upload));
        assert!(!is_on(&homes(&data), Path::new("/old/sharex"), Action::Upload));
        let scripts: Vec<_> = std::fs::read_dir(data.join("nautilus/scripts")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(scripts, vec![std::ffi::OsString::from("Mit ShareX hochladen")]);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_path_with_a_newline_is_refused() {
        let data = temp("newline");
        assert!(set(&homes(&data), Path::new("/a\nb"), &labels(), Action::Upload, true, &Detect::default()).is_err());
        let _ = std::fs::remove_dir_all(&data);
    }
}
