//! Where ShareX keeps its files (`AppPaths`, `PersonalPathManager`).
//!
//! The personal folder is `Documents/ShareX`, or `ShareX` next to the executable in portable mode (`-portable`,
//! `-p`, or a `Portable` file next to the executable), or the `PersonalPath` system policy (Windows registry), or
//! the path in `PersonalPath.cfg` (next to the executable if that file exists, otherwise in `Documents/ShareX`).
//! The Paths page of Application settings edits that file; the new folder is used from the next start, and nothing
//! is moved to it. With `-sandbox` nothing is written.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub personal_folder: PathBuf,
    pub portable: bool,
    pub sandbox: bool,
}

/// Folder variables ShareX expands in paths, like `FileHelpers.ExpandFolderVariables`: the `%Name%` of
/// every `Environment.SpecialFolder` that has an equivalent on this platform, then `%ENV%` environment
/// variables. One left-to-right scan: a name the folder table resolves becomes that folder, a name that is
/// an environment variable becomes that value, anything else stays literal so the user can see what failed
/// to expand, and a value that itself contains `%Name%` text is copied as it is, never scanned again.
/// On Linux and macOS a leading `~` is the home folder, as everywhere there; the C# app has it literally, and makes a
/// folder named `~`.
pub fn expand_folder_variables(path: &str) -> String {
    let expanded = expand_with(path, special_folder_variable, env_variable);
    if cfg!(windows) { expanded } else { expand_home(expanded, dirs::home_dir().as_deref()) }
}

/// `~` and `~/...` with the home folder in place of the `~`. Another user's (`~name`) stays as it is.
fn expand_home(path: String, home: Option<&Path>) -> String {
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", home.to_string_lossy().trim_end_matches('/')),
        _ => path,
    }
}

/// ShareX's own folder variables (`HelpersOptions.ShareXSpecialFolders`): `%ShareXImageEffects%`, set at startup.
static SHAREX_FOLDERS: std::sync::RwLock<Vec<(String, PathBuf)>> = std::sync::RwLock::new(Vec::new());

/// Sets ShareX's folder variables (`ApplicationSettingsRuntime`: `ShareXImageEffects` is the image effects folder).
pub fn set_sharex_special_folders(folders: Vec<(String, PathBuf)>) {
    if let Ok(mut f) = SHAREX_FOLDERS.write() {
        *f = folders;
    }
}

/// `FileHelpers.ExpandFolderVariables(path, supportCustomSpecialFolders: true)`: ShareX's own `%Name%` folders first
/// (ignoring case), then [`expand_folder_variables`].
pub fn expand_folder_variables_with_sharex(path: &str) -> String {
    let mut path = path.to_string();
    if let Ok(folders) = SHAREX_FOLDERS.read() {
        for (name, folder) in folders.iter() {
            path = replace_ignore_case(&path, &format!("%{name}%"), &folder.to_string_lossy());
        }
    }
    expand_folder_variables(&path)
}

/// Replaces every `pattern` in `text`, ignoring ASCII case.
fn replace_ignore_case(text: &str, pattern: &str, with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let needle = pattern.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, _) in lower.match_indices(&needle) {
        out.push_str(&text[last..at]);
        out.push_str(with);
        last = at + needle.len();
    }
    out.push_str(&text[last..]);
    out
}

/// The `%ENV%` side of `expand_folder_variables`, reading the real environment.
fn env_variable(name: &str) -> Option<String> {
    env_variable_with(name, |key| std::env::var(key).ok())
}

/// `getter` is the environment lookup. A name that is a special-folder name never reaches it: when the
/// folder table cannot resolve it here (an empty `ProgramFiles` on Windows, a folder with no equivalent on
/// this OS) the token stays literal instead of being replaced by an environment variable of the same name,
/// which may be empty and would delete the token. .NET would substitute an empty string in that case;
/// keeping the token visible is a recorded decision.
fn env_variable_with(name: &str, getter: impl Fn(&str) -> Option<String>) -> Option<String> {
    if SPECIAL_FOLDER_NAMES
        .iter()
        .any(|listed| listed.eq_ignore_ascii_case(name))
    {
        return None;
    }
    getter(name)
}

/// One left-to-right scan over `path`. At each `%`, the text up to the next `%` is a candidate name, like
/// `Environment.ExpandEnvironmentVariables`: any text, no character set and no length cap. A non-empty
/// name that `folder` resolves, or else `env` resolves, is replaced by the value, which is never scanned
/// again. Anything else (an empty or unresolved name, no closing `%`) emits only that opening `%` as literal
/// and resumes right after it, so the `%` that would have closed the failed token can open the next one.
/// Linear: a failed token costs the gap to the next `%`, which the following step scans once more, so
/// every gap between two consecutive `%` is read at most twice. Text without a `%` needs no resolver at all.
fn expand_with(
    path: &str,
    folder: impl Fn(&str) -> Option<String>,
    env: impl Fn(&str) -> Option<String>,
) -> String {
    // The common case: nothing can expand, and no resolver is called.
    if !path.contains('%') {
        return path.to_string();
    }
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 1..];
        let Some(close) = after_open.find('%') else {
            // No closing `%`: this one and everything after it is literal.
            out.push('%');
            rest = after_open;
            break;
        };
        let name = &after_open[..close];
        if !name.is_empty()
            && let Some(value) = folder(name).or_else(|| env(name))
        {
            out.push_str(&value);
            // Continue after the closing `%`; the appended value is never rescanned.
            rest = &after_open[close + 1..];
            continue;
        }
        // Not a resolvable token: this `%` is literal; the next `%` may open a real one.
        out.push('%');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Every `Environment.SpecialFolder` name, in enum order, the way `Helpers.GetEnums<Environment.SpecialFolder>`
/// iterates them in `FileHelpers.ExpandFolderVariables`.
const SPECIAL_FOLDER_NAMES: &[&str] = &[
    "Desktop",
    "Programs",
    "MyDocuments",
    "Personal",
    "Favorites",
    "Startup",
    "Recent",
    "SendTo",
    "StartMenu",
    "MyMusic",
    "MyVideos",
    "DesktopDirectory",
    "MyComputer",
    "NetworkShortcuts",
    "Fonts",
    "Templates",
    "CommonStartMenu",
    "CommonPrograms",
    "CommonStartup",
    "CommonDesktopDirectory",
    "ApplicationData",
    "PrintHood",
    "LocalApplicationData",
    "InternetCache",
    "Cookies",
    "History",
    "CommonApplicationData",
    "Windows",
    "System",
    "ProgramFiles",
    "MyPictures",
    "UserProfile",
    "SystemX86",
    "ProgramFilesX86",
    "CommonProgramFiles",
    "CommonProgramFilesX86",
    "CommonTemplates",
    "CommonDocuments",
    "CommonAdminTools",
    "AdminTools",
    "CommonMusic",
    "CommonPictures",
    "CommonVideos",
    "Resources",
    "LocalizedResources",
    "CommonOemLinks",
    "CDBurning",
];

/// The folder side of `expand_folder_variables`: `name` matched case-insensitively against
/// [`SPECIAL_FOLDER_NAMES`] (the .NET names are all ASCII), then the canonical name's folder as a string.
/// `None` when the name is not a special folder on this platform, which leaves the token for the `%ENV%`
/// resolver.
fn special_folder_variable(name: &str) -> Option<String> {
    let canonical = SPECIAL_FOLDER_NAMES
        .iter()
        .find(|listed| listed.eq_ignore_ascii_case(name))?;
    special_folder(canonical).map(|path| path.to_string_lossy().into_owned())
}

/// One `Environment.SpecialFolder` name mapped to the folder it stands for on this platform, or `None` when
/// there is no equivalent here. `None` keeps the `%Name%` token literal, so the user can see what failed to
/// expand; .NET substitutes an empty string for a folder `GetFolderPath` cannot resolve, which quietly
/// deletes the token instead. `special_folder_variable` passes the canonical name from the list above; a
/// direct call still matches the name ASCII-case-insensitively itself.
///
/// The Windows column reads the standard environment variables (`dirs` has no functions for those folders)
/// and is `None` when the variable is unset or empty: an empty value is treated as unset, so an empty
/// `SystemRoot` still falls back to `WINDIR` and an empty `ProgramData` leaves the token literal. It follows
/// the known-folder layout of a normal Windows install; it is derived, not verified against a real Windows
/// host (this was written on Linux).
///
/// | Name | Windows | Linux (and any other non-Windows, non-macOS OS) | macOS |
/// |---|---|---|---|
/// | Desktop | `dirs::desktop_dir` | same | same |
/// | Programs | unexpanded | `dirs::data_dir()/applications` | `/Applications` |
/// | MyDocuments | `dirs::document_dir` | `XDG_DOCUMENTS_DIR`, `user-dirs.dirs`, else `~/Documents` (as .NET) | `dirs::document_dir` |
/// | Personal | same as MyDocuments | same as MyDocuments | same as MyDocuments |
/// | Favorites | unexpanded | unexpanded | unexpanded |
/// | Startup | unexpanded | `dirs::config_dir()/autostart` | unexpanded |
/// | Recent | unexpanded | unexpanded | unexpanded |
/// | SendTo | unexpanded | unexpanded | unexpanded |
/// | StartMenu | unexpanded | `dirs::data_dir()/applications` | `/Applications` |
/// | MyMusic | `dirs::audio_dir` | same | same |
/// | MyVideos | `dirs::video_dir` | same | same |
/// | DesktopDirectory | `dirs::desktop_dir` | same | same |
/// | MyComputer | unexpanded | unexpanded | unexpanded |
/// | NetworkShortcuts | unexpanded | unexpanded | unexpanded |
/// | Fonts | unexpanded | `dirs::data_dir()/fonts` | `dirs::home_dir()/Library/Fonts` |
/// | Templates | unexpanded | `dirs::template_dir()` (the XDG `TEMPLATES` user dir), else `dirs::home_dir()/Templates` | unexpanded |
/// | CommonStartMenu | `%ProgramData%\Microsoft\Windows\Start Menu` | `/usr/share/applications` | `/Applications` |
/// | CommonPrograms | `%ProgramData%\Microsoft\Windows\Start Menu\Programs` | `/usr/share/applications` | `/Applications` |
/// | CommonStartup | `%ProgramData%\Microsoft\Windows\Start Menu\Programs\StartUp` | `/etc/xdg/autostart` | unexpanded |
/// | CommonDesktopDirectory | `%PUBLIC%\Desktop` | unexpanded | unexpanded |
/// | ApplicationData | `dirs::config_dir` | same | same |
/// | PrintHood | unexpanded | unexpanded | unexpanded |
/// | LocalApplicationData | `dirs::data_local_dir` | same | same |
/// | InternetCache | unexpanded | `dirs::cache_dir` | same |
/// | Cookies | unexpanded | unexpanded | unexpanded |
/// | History | unexpanded | unexpanded | unexpanded |
/// | CommonApplicationData | `%ProgramData%` | `/usr/share` | `/Library/Application Support` |
/// | Windows | `%SystemRoot%` (fallback `%WINDIR%`) | unexpanded | unexpanded |
/// | System | `%SystemRoot%\System32` | unexpanded | unexpanded |
/// | ProgramFiles | `%ProgramFiles%` | `/opt` | `/opt` |
/// | MyPictures | `dirs::picture_dir` | same | same |
/// | UserProfile | `dirs::home_dir` | same | same |
/// | SystemX86 | `%SystemRoot%\SysWOW64` | unexpanded | unexpanded |
/// | ProgramFilesX86 | `%ProgramFiles(x86)%` | unexpanded | unexpanded |
/// | CommonProgramFiles | `%CommonProgramFiles%` | unexpanded | unexpanded |
/// | CommonProgramFilesX86 | `%CommonProgramFiles(x86)%` | unexpanded | unexpanded |
/// | CommonTemplates | `%ProgramData%\Microsoft\Windows\Templates` | unexpanded | unexpanded |
/// | CommonDocuments | `%PUBLIC%\Documents` | unexpanded | unexpanded |
/// | CommonAdminTools | `%ProgramData%\Microsoft\Windows\Start Menu\Programs\Administrative Tools` | unexpanded | unexpanded |
/// | AdminTools | unexpanded | unexpanded | unexpanded |
/// | CommonMusic | `%PUBLIC%\Music` | unexpanded | unexpanded |
/// | CommonPictures | `%PUBLIC%\Pictures` | unexpanded | unexpanded |
/// | CommonVideos | `%PUBLIC%\Videos` | unexpanded | unexpanded |
/// | Resources | unexpanded | unexpanded | unexpanded |
/// | LocalizedResources | unexpanded | unexpanded | unexpanded |
/// | CommonOemLinks | unexpanded | unexpanded | unexpanded |
/// | CDBurning | unexpanded | unexpanded | unexpanded |
///
/// "Unexpanded" keeps the `%Name%` token literal. The per-user Windows shell folders (Favorites, Recent,
/// SendTo, Startup, Programs, StartMenu, Fonts, Templates, MyComputer, NetworkShortcuts, PrintHood,
/// InternetCache, Cookies, History, AdminTools, Resources, LocalizedResources, CommonOemLinks, CDBurning)
/// have no standard environment variable naming them and no `dirs` function, so rather than invent a path
/// the C# app would not produce, the token is left for the user to read. The same applies the other way
/// round to the Windows system folders (Windows, System, SystemX86, ProgramFilesX86, CommonProgramFiles,
/// CommonProgramFilesX86) on Unix, and to the Common* folders that name a Windows-wide location with no
/// shared per-user Unix equivalent (CommonDocuments, CommonDesktopDirectory, CommonMusic, CommonPictures,
/// CommonVideos, CommonTemplates, CommonAdminTools, AdminTools). On macOS, Startup and CommonStartup have
/// no fixed location either, and Templates is not a macOS concept, so those stay literal there too. On
/// Linux, Templates comes from `dirs::template_dir()`, the `TEMPLATES` user dir of the XDG user-dirs
/// convention, with `~/Templates` as the fallback when that has no entry.
fn special_folder(name: &str) -> Option<PathBuf> {
    // The resolver above matches the name against the list case-insensitively; this lookup lowers it
    // itself too, so a direct call with any casing works the same way.
    let name = name.to_ascii_lowercase();
    let os = std::env::consts::OS;

    // The same `dirs` folder on every platform: the nine names that were already expanded, plus
    // `DesktopDirectory`, which is the same folder as `Desktop`.
    match name.as_str() {
        "mydocuments" | "personal" => return crate::sys::documents_dir(),
        "mypictures" => return dirs::picture_dir(),
        "myvideos" => return dirs::video_dir(),
        "mymusic" => return dirs::audio_dir(),
        "desktop" | "desktopdirectory" => return dirs::desktop_dir(),
        "userprofile" => return dirs::home_dir(),
        "applicationdata" => return dirs::config_dir(),
        "localapplicationdata" => return dirs::data_local_dir(),
        _ => {}
    }

    if os == "windows" {
        return windows_special_folder(&name, |key| std::env::var_os(key));
    }
    if os == "macos" {
        return macos_special_folder(&name, dirs::home_dir(), dirs::cache_dir());
    }
    linux_special_folder(
        &name,
        &LinuxDirs {
            home: dirs::home_dir(),
            data: dirs::data_dir(),
            config: dirs::config_dir(),
            cache: dirs::cache_dir(),
            templates: dirs::template_dir(),
        },
    )
}

/// Windows-only folders `dirs` has no function for: the standard environment variable (`getter` is the
/// environment lookup), or `None` when the variable is unset or empty (an empty value would otherwise name
/// the current directory, which is never what a system folder token means). `name` is lowercase.
fn windows_special_folder(
    name: &str,
    getter: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let var = |key: &str| {
        getter(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let system_root = || var("SystemRoot").or_else(|| var("WINDIR"));
    let start_menu = |tail: &[&str]| {
        var("ProgramData").map(|data| {
            let mut path = data.join("Microsoft").join("Windows");
            for part in tail {
                path = path.join(part);
            }
            path
        })
    };
    match name {
        "windows" => system_root(),
        "system" => system_root().map(|root| root.join("System32")),
        "systemx86" => system_root().map(|root| root.join("SysWOW64")),
        "programfiles" => var("ProgramFiles"),
        "programfilesx86" => var("ProgramFiles(x86)"),
        "commonprogramfiles" => var("CommonProgramFiles"),
        "commonprogramfilesx86" => var("CommonProgramFiles(x86)"),
        "commonapplicationdata" => var("ProgramData"),
        "commonstartmenu" => start_menu(&["Start Menu"]),
        "commonprograms" => start_menu(&["Start Menu", "Programs"]),
        "commonstartup" => start_menu(&["Start Menu", "Programs", "StartUp"]),
        "commontemplates" => start_menu(&["Templates"]),
        "commonadmintools" => start_menu(&["Start Menu", "Programs", "Administrative Tools"]),
        "commondocuments" => var("PUBLIC").map(|public| public.join("Documents")),
        "commondesktopdirectory" => var("PUBLIC").map(|public| public.join("Desktop")),
        "commonmusic" => var("PUBLIC").map(|public| public.join("Music")),
        "commonpictures" => var("PUBLIC").map(|public| public.join("Pictures")),
        "commonvideos" => var("PUBLIC").map(|public| public.join("Videos")),
        // Favorites, Recent, SendTo, StartMenu, Programs, Startup, Fonts, Templates, MyComputer and the
        // rest have no standard variable of their own, so the token stays literal.
        _ => None,
    }
}

/// macOS equivalents (`name` is lowercase), or `None`.
fn macos_special_folder(
    name: &str,
    home: Option<PathBuf>,
    cache: Option<PathBuf>,
) -> Option<PathBuf> {
    match name {
        "internetcache" => cache,
        "fonts" => home.map(|home| home.join("Library").join("Fonts")),
        "programs" | "startmenu" | "commonstartmenu" | "commonprograms" => {
            Some(PathBuf::from("/Applications"))
        }
        "programfiles" => Some(PathBuf::from("/opt")),
        "commonapplicationdata" => Some(PathBuf::from("/Library/Application Support")),
        _ => None,
    }
}

/// The `dirs` values the Linux table reads, so the table can be tested with literal paths.
struct LinuxDirs {
    home: Option<PathBuf>,
    data: Option<PathBuf>,
    config: Option<PathBuf>,
    cache: Option<PathBuf>,
    /// The XDG `TEMPLATES` user dir.
    templates: Option<PathBuf>,
}

/// Linux, and any other non-Windows, non-macOS OS (`name` is lowercase), or `None`.
fn linux_special_folder(name: &str, dirs: &LinuxDirs) -> Option<PathBuf> {
    match name {
        "internetcache" => dirs.cache.clone(),
        "fonts" => dirs.data.as_ref().map(|data| data.join("fonts")),
        "templates" => dirs
            .templates
            .clone()
            .or_else(|| dirs.home.as_ref().map(|home| home.join("Templates"))),
        "programs" | "startmenu" => dirs.data.as_ref().map(|data| data.join("applications")),
        "startup" => dirs.config.as_ref().map(|config| config.join("autostart")),
        "commonstartmenu" | "commonprograms" => Some(PathBuf::from("/usr/share/applications")),
        "commonstartup" => Some(PathBuf::from("/etc/xdg/autostart")),
        "commonapplicationdata" => Some(PathBuf::from("/usr/share")),
        "programfiles" => Some(PathBuf::from("/opt")),
        _ => None,
    }
}

/// The name of the environment variable the launcher sets with the path of itself.
///
/// The launcher is the program the user starts, and it never changes: the versions of ShareX live in two slots
/// next to it. Everything in ShareX that has to point at a stable path points at the launcher and not at the copy
/// of the program in the slot.
pub const LAUNCHER_PATH_ENV: &str = "SHAREX_LAUNCHER_PATH";

/// The name of the launcher: `sharex-launcher`, with the suffix of the system on Windows.
///
/// The path the environment holds is only the launcher when the file has this name: anything else is another
/// program, and the path of it is not a path that may be written into an entry of the system.
const LAUNCHER_FILE_NAME: &str = if cfg!(windows) { "sharex-launcher.exe" } else { "sharex-launcher" };

/// The path of the launcher, when the launcher says where it is and it is really there.
///
/// A path that is not a file of its own is not the launcher: the program that is running is then the one to point
/// at. A link is not followed either, so that a path that leads somewhere else cannot be written into an entry of
/// the system. The path comes from the environment of the process and from nowhere else.
pub fn launcher_path() -> Option<PathBuf> {
    let path = std::env::var_os(LAUNCHER_PATH_ENV).filter(|value| !value.is_empty())?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return None;
    }
    // The link is not followed: the file has to be there itself.
    if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    let name = path.file_name().and_then(|name| name.to_str())?;
    let matches = if cfg!(windows) {
        name.eq_ignore_ascii_case(LAUNCHER_FILE_NAME)
    } else {
        name == LAUNCHER_FILE_NAME
    };
    if !matches {
        return None;
    }
    Some(path)
}

/// The path of the program to point at: the launcher when there is one, else the program that is running.
///
/// Without the launcher this is the running program, so everything behaves as it did before the slots existed.
pub fn effective_executable_path() -> Option<PathBuf> {
    launcher_path().or_else(|| std::env::current_exe().ok().map(crate::sys::original_executable))
}

/// The executable's folder (`AppDomain.BaseDirectory`).
///
/// This is the folder of the program that is running and not the folder of the launcher: the libraries and the
/// programs that belong to this copy are next to it.
pub fn application_folder() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The executable's folder as far as portable mode and `PersonalPath.cfg` are concerned: on macOS the folder that
/// holds `ShareX.app`, not the bundle's `Contents/MacOS` (see `sys::portable_base_folder`).
///
/// With slots this is the folder of the launcher and not the folder of the slot: the personal folder of the portable
/// mode is anchored to it and does not move with every update.
fn portable_base_folder() -> PathBuf {
    let folder = effective_executable_path()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    crate::sys::portable_base_folder(&folder)
}

/// `FileHelpers.GetAbsolutePath`: expands variables and resolves relative paths against the executable's folder.
///
/// The paths are the user's (a task's screenshots folder, the FFmpeg path, a file on the command line), so with slots
/// the folder is the launcher's, the one the user sees: a slot's folder is deleted by a later update, and the files
/// saved in it with it.
pub fn absolute_path(path: &str) -> PathBuf {
    let base = effective_executable_path().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(application_folder);
    absolute_path_from(&base, path)
}

/// `absolute_path` with relative paths resolved against `base`. Like `Path.GetFullPath`, `.` and `..` are
/// removed.
pub fn absolute_path_from(base: &Path, path: &str) -> PathBuf {
    let expanded = PathBuf::from(expand_folder_variables(path));
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        base.join(expanded)
    };
    normalize(&joined)
}

/// Removes `.` and `..` components without touching the file system.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// `Documents/ShareX`, with Documents where .NET finds it ([`crate::sys::documents_dir`]), so the Rust app reads the
/// folder ShareX 22.5 wrote on every platform.
pub fn default_personal_folder() -> PathBuf {
    crate::sys::documents_dir()
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
        .join("ShareX")
}

/// The file that holds a custom personal folder path. It lives outside the settings so ShareX can find them.
pub const PERSONAL_PATH_CONFIG_FILE_NAME: &str = "PersonalPath.cfg";

/// `HelpersOptions.LastSaveDirectory`: the folder an image was last saved to from a save dialog, for this run.
static LAST_SAVE_DIRECTORY: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The folder an image was last saved to with a save dialog in this run, while it still exists
/// (`Directory.Exists(HelpersOptions.LastSaveDirectory)`).
pub fn last_save_directory() -> Option<PathBuf> {
    let dir = LAST_SAVE_DIRECTORY.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()?;
    dir.is_dir().then_some(dir)
}

/// Remembers `dir` as [`last_save_directory`].
pub fn set_last_save_directory(dir: &Path) {
    *LAST_SAVE_DIRECTORY.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dir.to_path_buf());
}

/// `SettingManager.UploadersConfigFileName`.
pub const UPLOADERS_CONFIG_FILE_NAME: &str = "UploadersConfig.json";

/// The machine-specific uploader settings file name for `machine` (`GetUploadersConfigFileName`):
/// `UploadersConfig-<name>.json` with the name in lower case and stripped of characters a file name can't have
/// (`FileHelpers.SanitizeFileName`); `None` when nothing is left, which keeps the shared file.
pub fn machine_specific_uploaders_config_name(machine: &str) -> Option<String> {
    let name = crate::name_parser::sanitize_file_name(&machine.to_lowercase());
    (!name.is_empty()).then(|| format!("UploadersConfig-{name}.json"))
}

/// `PersonalPathManager.ConfigFilePath`: `PersonalPath.cfg` next to the executable if that file exists,
/// otherwise in the default personal folder (`Documents/ShareX`).
pub fn personal_path_config_file() -> PathBuf {
    personal_path_config_file_in(&portable_base_folder(), &default_personal_folder())
}

fn personal_path_config_file_in(
    application_folder: &Path,
    default_personal_folder: &Path,
) -> PathBuf {
    let next_to_exe = application_folder.join(PERSONAL_PATH_CONFIG_FILE_NAME);
    if next_to_exe.is_file() {
        next_to_exe
    } else {
        default_personal_folder.join(PERSONAL_PATH_CONFIG_FILE_NAME)
    }
}

/// `PersonalPathManager.ReadConfig`: the file's text, trimmed, or empty when there is no file.
pub fn read_personal_path_config(file: &Path) -> String {
    crate::files::read_text(file)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// `PersonalPathManager.WriteConfig`: stores `path` (trimmed) in `file` as UTF-8 with a byte order mark, like
/// the C# app. Nothing is written when the path is unchanged (ignoring case, but on Linux, where `ShareX` and `sharex`
/// are two folders), or empty and there is no file yet.
/// Returns whether the file was written, so the caller knows a restart is needed.
pub fn write_personal_path_config(file: &Path, path: &str) -> std::io::Result<bool> {
    let path = path.trim();
    let is_default_path = path.is_empty() && !file.exists();
    let stored = read_personal_path_config(file);
    if is_default_path || crate::files::comparable_path(path) == crate::files::comparable_path(&stored) {
        return Ok(false);
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(file, format!("\u{feff}{path}"))?;
    Ok(true)
}

/// `FileHelpers.SanitizePath` for a personal folder path. `Path.GetInvalidFileNameChars` depends on the system:
/// Windows removes `"<>|:*?` and control characters, while Linux and macOS only forbid NUL, so a folder like
/// `/home/me/Team:ShareX` stays as it is there.
pub fn sanitize_personal_path(text: &str) -> String {
    if std::path::MAIN_SEPARATOR == '\\' {
        crate::name_parser::sanitize_path(text)
    } else {
        text.trim().replace('\0', "")
    }
}

/// `UpdatePersonalFolderPreview`: the folder a personal path typed on the Paths page stands for. An empty path
/// means the default folder (`ShareX` next to the executable in portable mode); anything else is sanitized, has
/// its variables expanded and, when relative, is resolved against the executable's folder.
pub fn personal_folder_preview(text: &str, portable: bool) -> PathBuf {
    personal_folder_preview_in(
        &portable_base_folder(),
        &default_personal_folder(),
        text,
        portable,
    )
}

fn personal_folder_preview_in(
    application_folder: &Path,
    default_personal_folder: &Path,
    text: &str,
    portable: bool,
) -> PathBuf {
    let path = sanitize_personal_path(text);
    if path.is_empty() {
        if portable {
            application_folder.join("ShareX")
        } else {
            default_personal_folder.to_path_buf()
        }
    } else {
        absolute_path_from(application_folder, &path)
    }
}

/// The name of the `PersonalPath` system option (`SystemOptions.PersonalPath`).
pub const PERSONAL_PATH_SYSTEM_OPTION: &str = "PersonalPath";

/// What `PersonalPathManager.Initialize` decides at startup: the folders, how the personal folder was chosen,
/// and the errors the C# app shows in message boxes while it does.
#[derive(Clone, Debug)]
pub struct PersonalPathStartup {
    pub paths: AppPaths,
    /// `PersonalPathManager.DetectionMethod`: `Portable CLI flag`, `Portable file (<path>)`, `Registry` or
    /// `PersonalPath.cfg file (<path>)`. `None` for the default folder and in the sandbox. It stays set when the
    /// folder could not be created and the default folder is used instead, like in the C# app.
    pub detection_method: Option<String>,
    /// The message boxes, in the order the C# app shows them.
    pub errors: Vec<StartupError>,
}

/// An error `PersonalPathManager.Initialize` shows in a message box ("ShareX - Error", OK, the error icon). The
/// text is built when it is shown, so it is in the language selected by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupError {
    /// `FileHelpers.CreateDirectory` in `MigrateConfig` could not create `Documents/ShareX`. The C# app shows this
    /// and carries on, so the move that follows fails too.
    CreateDirectory { error: String },
    /// `MigrateConfig` or `MigrateHistoryFile` failed (`exception.ShowError()`).
    Migration { error: String },
    /// `EnsurePersonalFolder`: the personal folder could not be created, and the default folder is used instead.
    PersonalFolder {
        folder: PathBuf,
        detection_method: Option<String>,
        /// `FileHelpers.IsAccessBlocked`: the error is one that anti-virus software or controlled folder access
        /// gives.
        access_blocked: bool,
        error: String,
    },
    /// A settings file could not be read, so its settings came from a backup or the defaults
    /// ([`crate::settings::LoadReport::unreadable`]). Rust only: `SettingsBase` keeps every value it can convert, so
    /// the C# app seldom gets here and then only logs it. `kept_as` is the copy of the file
    /// ([`crate::settings::preserve_unreadable`]), `None` when it could not be made.
    UnreadableSettings { file: PathBuf, kept_as: Option<PathBuf>, error: String },
}

impl StartupError {
    /// The window title: `ShareX - Error`, with "Error" from the catalog the C# code uses.
    pub fn caption(&self) -> String {
        use sharex_l10n::{helpers as h, main as m, tr};
        let error = match self {
            Self::PersonalFolder { .. } | Self::UnreadableSettings { .. } => tr(m::Error),
            Self::CreateDirectory { .. } | Self::Migration { .. } => tr(h::Error),
        };
        format!("ShareX - {error}")
    }

    /// The message text, built like the C# app's (`AppendLine` adds a line break).
    pub fn message(&self) -> String {
        use sharex_l10n::{helpers as h, main as m, tr};
        match self {
            Self::CreateDirectory { error } => {
                format!(
                    "{}\n\n{error}",
                    tr(h::Helpers_CreateDirectoryIfNotExist_Create_failed_)
                )
            }
            Self::Migration { error } => error.clone(),
            Self::PersonalFolder {
                folder,
                detection_method,
                access_blocked,
                error,
            } => {
                let mut text = format!(
                    "{} \"{}\"\n",
                    tr(m::Program_Run_Unable_to_create_folder_),
                    folder.display()
                );
                if let Some(method) = detection_method.as_deref().filter(|m| !m.is_empty()) {
                    text.push_str(&tr(m::Program_Run_Personal_path_detection_method).replace("{0}", method));
                    text.push('\n');
                }
                text.push('\n');
                if *access_blocked {
                    text.push_str(tr(
                        m::YourAntiVirusSoftwareOrTheControlledFolderAccessFeatureInWindowsCouldBeBlockingShareX,
                    ));
                    text.push_str("\n\n");
                }
                text.push_str(error);
                text
            }
            Self::UnreadableSettings { file, kept_as, error } => {
                let mut text = tr(m::Settings_UnreadableSettingsFile).replace("{0}", &file.to_string_lossy());
                if let Some(copy) = kept_as {
                    text.push_str("\n\n");
                    text.push_str(&tr(m::Settings_UnreadableSettingsFileKept).replace("{0}", &copy.to_string_lossy()));
                }
                text.push_str("\n\n");
                text.push_str(error);
                text
            }
        }
    }
}

/// `FileHelpers.IsAccessBlocked`: .NET throws `UnauthorizedAccessException` (access denied, a read-only file
/// system on Unix) or `FileNotFoundException` for these.
fn is_access_blocked(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied || crate::sys::is_file_not_found(error)
}

/// An error about `path`, with the path in the text, the way .NET's messages name it.
fn path_error(path: &Path, error: &std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// What `detect_in` reads from the system, so the decisions can be tested with throwaway folders.
struct DetectEnv<'a> {
    application_folder: PathBuf,
    default_personal_folder: PathBuf,
    /// `%LocalAppData%`, where older ShareX versions kept `ShareX/PersonalPath.cfg`.
    local_app_data: Option<PathBuf>,
    /// `SystemOptions.PersonalPath`.
    policy: &'a dyn Fn() -> Option<String>,
}

/// `PersonalPathManager.MigrateConfig`: moves `previous` (`%LocalAppData%/ShareX/PersonalPath.cfg`) to `current`
/// (`Documents/ShareX/PersonalPath.cfg`) unless `current` already exists, then deletes `previous` and its folder.
/// The folder is deleted only when it is empty; otherwise that is the error. Every error becomes a message.
fn migrate_config(previous: &Path, current: &Path, errors: &mut Vec<StartupError>) {
    if !previous.is_file() {
        return;
    }
    let mut run = || -> Result<(), String> {
        if !current.is_file() {
            // `FileHelpers.CreateDirectoryFromFilePath` shows its own message and returns, and the move fails.
            if let Some(parent) = current
                .parent()
                .filter(|p| !p.as_os_str().is_empty() && !p.is_dir())
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                errors.push(StartupError::CreateDirectory {
                    error: path_error(parent, &e),
                });
            }
            move_file(previous, current).map_err(|e| path_error(previous, &e))?;
        }
        // `File.Delete` is not an error when the file was moved away.
        match std::fs::remove_file(previous) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(path_error(previous, &e));
            }
            _ => {}
        }
        if let Some(folder) = previous.parent() {
            // `Directory.Delete(path)` without `recursive`: only an empty folder.
            std::fs::remove_dir(folder).map_err(|e| path_error(folder, &e))?;
        }
        Ok(())
    };
    if let Err(error) = run() {
        errors.push(StartupError::Migration { error });
    }
}

/// `File.Move`: fails when `to` exists, even if it appeared after the caller checked, and works across volumes.
/// The text is written in full to a new temporary file beside `to`, which is then renamed to `to` in one step that
/// fails instead of replacing a file (`sys::rename_no_replace`), so `to` is never half-written. `from` is removed
/// only once `to` is there, so a failure at any step leaves `from` where it was, and only the temporary file this
/// call created is removed.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let data = std::fs::read(from)?;
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = to.with_file_name(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    // On disk before it is published and the source is removed, so a power loss cannot leave an empty file.
    let written = file.write_all(&data).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| crate::sys::rename_no_replace(&temp, to)) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    std::fs::remove_file(from)
}

/// `PersonalPathManager.Initialize` with the system's values in `env`.
fn detect_in(args: &[String], env: &DetectEnv) -> PersonalPathStartup {
    // A switch only: a file named `sandbox` to upload, or the task of `-task portable`, is not one.
    let has = |names: &[&str]| {
        args.iter().any(|a| {
            let name = a.trim_start_matches(['-', '/']);
            name.len() < a.len() && names.iter().any(|n| name.eq_ignore_ascii_case(n))
        })
    };
    let default = &env.default_personal_folder;
    let sandbox = has(&["sandbox"]);
    // `Initialize` stops at `-sandbox`, before portable mode, the policy and `PersonalPath.cfg`.
    if sandbox {
        return PersonalPathStartup {
            paths: AppPaths {
                personal_folder: default.clone(),
                portable: false,
                sandbox,
            },
            detection_method: None,
            errors: Vec::new(),
        };
    }
    let mut errors = Vec::new();
    let portable_folder = absolute_path_from(&env.application_folder, "ShareX");
    let portable_file = absolute_path_from(&env.application_folder, "Portable");
    let (personal_folder, portable, detection_method) = if has(&["portable", "p"]) {
        (portable_folder, true, Some("Portable CLI flag".to_string()))
    } else if portable_file.is_file() {
        let method = format!("Portable file ({})", portable_file.display());
        (portable_folder, true, Some(method))
    } else if let Some(policy) = (env.policy)().filter(|p| !p.is_empty()) {
        // The C# app uses the policy as it is, without `GetAbsolutePath`: only its variables are expanded
        // (`AppPaths.PersonalFolder`), and a relative path stays relative to the working folder.
        let folder = PathBuf::from(expand_folder_variables(&policy));
        (folder, false, Some("Registry".to_string()))
    } else {
        // The C# app skips `MigrateConfig` in its Microsoft Store build; the Rust app has no Store build.
        if let Some(local) = &env.local_app_data {
            migrate_config(
                &local.join("ShareX").join(PERSONAL_PATH_CONFIG_FILE_NAME),
                &default.join(PERSONAL_PATH_CONFIG_FILE_NAME),
                &mut errors,
            );
        }
        let file = personal_path_config_file_in(&env.application_folder, default);
        let custom = read_personal_path_config(&file);
        if custom.is_empty() {
            (default.clone(), false, None)
        } else {
            let method = format!("PersonalPath.cfg file ({})", file.display());
            (
                absolute_path_from(&env.application_folder, &custom),
                false,
                Some(method),
            )
        }
    };
    let mut paths = AppPaths {
        personal_folder,
        portable,
        sandbox,
    };
    if let Some(error) = paths.ensure_personal_folder(default, detection_method.as_deref()) {
        errors.push(error);
    }
    PersonalPathStartup {
        paths,
        detection_method,
        errors,
    }
}

impl AppPaths {
    /// Detects the personal folder like [`AppPaths::detect_startup`], and logs the errors instead of returning
    /// them.
    pub fn detect(args: &[String]) -> Self {
        let startup = Self::detect_startup(args);
        for error in &startup.errors {
            log::error!("{}", error.message());
        }
        startup.paths
    }

    /// `PersonalPathManager.Initialize`: the personal folder from the command line, a `Portable` file next to the
    /// executable, the `PersonalPath` system policy and `PersonalPath.cfg`, in that order; moves a
    /// `PersonalPath.cfg` from an older version first; and creates the folder. The errors are returned for the
    /// caller to show, so a run without a window never waits on a message box.
    pub fn detect_startup(args: &[String]) -> PersonalPathStartup {
        detect_in(
            args,
            &DetectEnv {
                application_folder: portable_base_folder(),
                default_personal_folder: default_personal_folder(),
                local_app_data: dirs::data_local_dir(),
                policy: &|| crate::sys::system_option_string(PERSONAL_PATH_SYSTEM_OPTION),
            },
        )
    }

    /// `PersonalPathManager.EnsurePersonalFolder`: creates the personal folder, and when that fails (a drive
    /// that is gone, a path ShareX may not write to) falls back to `default`, so the settings still load and save.
    /// Returns the error to show.
    fn ensure_personal_folder(
        &mut self,
        default: &Path,
        detection_method: Option<&str>,
    ) -> Option<StartupError> {
        if self.personal_folder.is_dir() {
            return None;
        }
        // `Directory.CreateDirectory("")` throws, where `create_dir_all("")` does nothing; a policy that expands to
        // nothing must not leave the settings in the working folder.
        let e = if self.personal_folder.as_os_str().is_empty() {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "The path is empty.")
        } else {
            std::fs::create_dir_all(&self.personal_folder).err()?
        };
        log::error!(
            "Unable to create folder: \"{}\": {e}; using {}",
            self.personal_folder.display(),
            default.display()
        );
        let error = StartupError::PersonalFolder {
            folder: self.personal_folder.clone(),
            detection_method: detection_method.map(str::to_string),
            access_blocked: is_access_blocked(&e),
            error: e.to_string(),
        };
        self.personal_folder = default.to_path_buf();
        Some(error)
    }

    /// `AppPaths.ImageEffectsFolder`: where image effect packages keep their images.
    pub fn image_effects_folder(&self) -> PathBuf {
        self.personal_folder.join("ImageEffects")
    }

    /// Creates the personal folder and its `Backup`, `ImageEffects` and screenshots folders.
    pub fn create_folders(&self, screenshots: &Path) {
        if self.sandbox {
            return;
        }
        for dir in [
            self.personal_folder.clone(),
            self.backup_folder(),
            self.image_effects_folder(),
            screenshots.to_path_buf(),
        ] {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::warn!("cannot create {}: {e}", dir.display());
            }
        }
    }

    /// `AppPaths.ModelsFolder`: the Background remover's ONNX models, put there by the user.
    pub fn models_folder(&self) -> PathBuf {
        self.personal_folder.join("Models")
    }

    pub fn backup_folder(&self) -> PathBuf {
        self.personal_folder.join("Backup")
    }

    pub fn logs_folder(&self) -> PathBuf {
        self.personal_folder.join("Logs")
    }

    /// `AppPaths.LogsFilePath`: `Logs/ShareX-Log-yyyy-MM.txt`, or none in the sandbox, which writes nothing, or when
    /// the `DisableLogging` system policy is set.
    pub fn log_file(&self) -> Option<PathBuf> {
        self.log_file_unless(crate::sys::disable_logging_policy())
    }

    /// [`Self::log_file`] with the `DisableLogging` policy given.
    fn log_file_unless(&self, logging_disabled: bool) -> Option<PathBuf> {
        (!self.sandbox && !logging_disabled).then(|| {
            self.logs_folder()
                .join(crate::debug_log::file_name(chrono::Local::now()))
        })
    }

    /// Where SFTP remembers the host keys it trusted (`SftpKnownHosts`, trust on first use, D021). None in sandbox
    /// mode, which writes nothing: an SFTP upload is then refused rather than trusting a key it cannot remember.
    pub fn sftp_known_hosts_file(&self) -> Option<PathBuf> {
        (!self.sandbox).then(|| self.personal_folder.join("SftpKnownHosts"))
    }

    pub fn history_file(&self) -> PathBuf {
        self.personal_folder.join("History.db")
    }

    /// The history of ShareX versions before the database (`HistoryFilePathOld`).
    pub fn old_history_file(&self) -> PathBuf {
        self.personal_folder.join("History.json")
    }

    pub fn application_config_file(&self) -> PathBuf {
        self.personal_folder.join("ApplicationConfig.json")
    }

    /// The folder of a settings file that can be kept elsewhere: `custom_folder`, or the personal folder without one.
    fn config_folder(&self, custom_folder: &str) -> PathBuf {
        if custom_folder.trim().is_empty() { self.personal_folder.clone() } else { PathBuf::from(expand_folder_variables(custom_folder)) }
    }

    pub fn hotkeys_config_file(&self, custom_folder: &str) -> PathBuf {
        self.config_folder(custom_folder).join("HotkeysConfig.json")
    }

    /// `UploadersConfigFilePath`: `UploadersConfig.json` in the custom folder or the personal folder. With
    /// `machine_specific` (`UseMachineSpecificUploadersConfig`, `GetUploadersConfigFileName`) it is
    /// `UploadersConfig-<machine name>.json` instead, which starts as a copy of `UploadersConfig.json` when there is
    /// none yet (not in the sandbox, which writes nothing), so each computer sharing a synced folder keeps its own.
    pub fn uploaders_config_file(&self, custom_folder: &str, machine_specific: bool) -> PathBuf {
        let folder = self.config_folder(custom_folder);
        let default = folder.join(UPLOADERS_CONFIG_FILE_NAME);
        let Some(name) = machine_specific.then(|| machine_specific_uploaders_config_name(&crate::sys::machine_name())).flatten() else {
            return default;
        };
        let path = folder.join(name);
        if !self.sandbox && !path.exists() && default.exists() {
            // A copy that fails (the file was made meanwhile, or the folder is read-only) leaves it to the load.
            let _ = std::fs::copy(&default, &path);
        }
        path
    }

    /// [`Self::uploaders_config_file`] as the application settings `config` choose it: their custom folder and
    /// `UseMachineSpecificUploadersConfig`, read again each time, as `UploadersConfigFilePath` is.
    pub fn uploaders_config_file_for(&self, config: &crate::settings::ApplicationConfig) -> PathBuf {
        self.uploaders_config_file(config.custom_uploaders_config_path.as_deref().unwrap_or(""), config.use_machine_specific_uploaders_config)
    }

    /// Shared file-extension routing table (`FileTypeRoutes.json`), stored beside `UploadersConfig.json`
    /// so CLI and GUI processes share and synchronize it without altering `UploadersConfig.json` parity.
    pub fn file_type_routes_file(&self, custom_folder: &str) -> PathBuf {
        self.config_folder(custom_folder).join("FileTypeRoutes.json")
    }

    /// `AppPaths.ScreenshotsParentFolder`.
    pub fn screenshots_parent_folder(
        &self,
        config: &crate::settings::ApplicationConfig,
    ) -> PathBuf {
        if config.use_custom_screenshots_path {
            let primary = config.custom_screenshots_path.trim();
            let fallback = config
                .custom_screenshots_path2
                .as_deref()
                .unwrap_or("")
                .trim();
            if !primary.is_empty() {
                let p = PathBuf::from(expand_folder_variables(primary));
                if fallback.is_empty() || p.exists() {
                    return p;
                }
            }
            if !fallback.is_empty() {
                let p = PathBuf::from(expand_folder_variables(fallback));
                if p.exists() {
                    return p;
                }
            }
        }
        self.personal_folder.join("Screenshots")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    /// The environment of the process is changed by one test only, and the tests of the crate run in threads.
    /// The lock keeps the other tests from reading the environment at the same time.
    static ENVIRONMENT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_launcher_is_the_path_to_point_at_when_it_says_where_it_is() {
        let _guard = ENVIRONMENT.lock().unwrap_or_else(|error| error.into_inner());
        let dir = temp_dir("launcher");
        let launcher = dir.join(LAUNCHER_FILE_NAME);
        std::fs::write(&launcher, b"the launcher").expect("the launcher is written");

        // Without the launcher the running program is the path to point at.
        unsafe {
            std::env::remove_var(LAUNCHER_PATH_ENV);
        }
        assert_eq!(launcher_path(), None);
        assert_eq!(effective_executable_path(), std::env::current_exe().ok());

        // With the launcher the launcher is the path to point at, and the portable folder is anchored to it.
        unsafe {
            std::env::set_var(LAUNCHER_PATH_ENV, &launcher);
        }
        assert_eq!(launcher_path(), Some(launcher.clone()));
        assert_eq!(effective_executable_path(), Some(launcher));
        assert_eq!(portable_base_folder(), dir);
        // The folder of the program that is running is still the folder of the program: the libraries of this copy
        // are next to it and not next to the launcher.
        assert_ne!(application_folder(), dir);
        // A relative path of the user's is the launcher folder's, not the slot's that a later update deletes.
        assert_eq!(absolute_path("Screenshots"), dir.join("Screenshots"));

        // A path that is not there is not the launcher.
        unsafe {
            std::env::set_var(LAUNCHER_PATH_ENV, dir.join("nothing"));
        }
        assert_eq!(launcher_path(), None);
        assert_eq!(effective_executable_path(), std::env::current_exe().ok());

        unsafe {
            std::env::remove_var(LAUNCHER_PATH_ENV);
        }
    }

    /// Only the launcher itself is the launcher: another program with the name of nothing, and a link that
    /// leads to the launcher, are not it.
    #[test]
    fn only_the_launcher_itself_is_the_launcher() {
        let _guard = ENVIRONMENT.lock().unwrap_or_else(|error| error.into_inner());
        let dir = temp_dir("launcher-itself");
        let launcher = dir.join(LAUNCHER_FILE_NAME);
        std::fs::write(&launcher, b"the launcher").expect("the launcher is written");

        // The launcher itself is the launcher.
        unsafe {
            std::env::set_var(LAUNCHER_PATH_ENV, &launcher);
        }
        // A clone: the Unix link test below links to it.
        assert_eq!(launcher_path(), Some(launcher.clone()));

        // A relative path is not accepted: the launcher path must be absolute.
        unsafe {
            std::env::set_var(LAUNCHER_PATH_ENV, LAUNCHER_FILE_NAME);
        }
        assert_eq!(launcher_path(), None);

        // A file with another name is another program, and not the launcher.
        let other = dir.join("sharex");
        std::fs::write(&other, b"another program").expect("the program is written");
        unsafe {
            std::env::set_var(LAUNCHER_PATH_ENV, &other);
        }
        assert_eq!(launcher_path(), None);

        // A link with the name of the launcher is not the launcher: the link is not followed.
        #[cfg(unix)]
        {
            let linked = temp_dir("launcher-link").join(LAUNCHER_FILE_NAME);
            std::os::unix::fs::symlink(&launcher, &linked).expect("the link is made");
            unsafe {
                std::env::set_var(LAUNCHER_PATH_ENV, &linked);
            }
            assert_eq!(launcher_path(), None);
        }

        unsafe {
            std::env::remove_var(LAUNCHER_PATH_ENV);
        }
    }

    #[test]
    fn the_known_hosts_file_is_in_the_personal_folder_and_none_in_the_sandbox() {
        let mut paths = AppPaths { personal_folder: PathBuf::from("/p"), portable: false, sandbox: false };
        assert_eq!(paths.sftp_known_hosts_file(), Some(PathBuf::from("/p/SftpKnownHosts")));
        paths.sandbox = true;
        assert_eq!(paths.sftp_known_hosts_file(), None);
    }

    /// The fake folder table for the scanner tests: three names matched with `eq_ignore_ascii_case`,
    /// the way the real resolver matches [`SPECIAL_FOLDER_NAMES`]. Every expected value below is a
    /// literal; none is computed by calling `special_folder`.
    fn fake_folder(name: &str) -> Option<String> {
        for (n, v) in [("Desktop", "/d"), ("MyPictures", "/p"), ("Other", "/o")] {
            if n.eq_ignore_ascii_case(name) {
                return Some(v.to_string());
            }
        }
        None
    }

    /// Scanner shorthand: the fake folders above and no environment variables.
    fn fake_expand(path: &str) -> String {
        expand_with(path, fake_folder, |_| None)
    }

    #[test]
    fn names_match_case_insensitively() {
        assert_eq!(fake_expand("%desktop%"), "/d");
        assert_eq!(fake_expand("%DESKTOP%"), "/d");
    }

    #[test]
    fn two_tokens_expand_in_one_path() {
        assert_eq!(fake_expand("%Desktop%/%MyPictures%"), "/d//p");
    }

    #[test]
    fn a_token_inside_a_longer_path_expands() {
        assert_eq!(fake_expand("x/%Desktop%/y"), "x//d/y");
    }

    #[test]
    fn a_token_no_resolver_knows_stays_literal() {
        assert_eq!(fake_expand("%NotAFolder%"), "%NotAFolder%");
        assert_eq!(fake_expand("%NOPE%"), "%NOPE%");
    }

    #[test]
    fn a_leading_tilde_is_the_home_folder() {
        let expand = |path: &str| expand_home(path.into(), Some(Path::new("/home/me")));
        assert_eq!(expand("~"), "/home/me");
        assert_eq!(expand("~/Pictures/ShareX"), "/home/me/Pictures/ShareX");
        // Another user's home, and a `~` anywhere else, are names.
        for path in ["~other/a", "/srv/~/a", "a~", ""] {
            assert_eq!(expand(path), path);
        }
        assert_eq!(expand_home("~/a".into(), Some(Path::new("/"))), "/a");
        assert_eq!(expand_home("~/a".into(), None), "~/a");
        assert_eq!(expand_folder_variables("~/a") == "~/a", cfg!(windows));
    }

    #[test]
    fn a_replacement_that_contains_a_token_is_not_reexpanded() {
        // Every name the replacements mention resolves, in the folder table and in the environment, so a
        // scan that revisited its output would visibly change it.
        let folder = |name: &str| match name {
            "Desktop" => Some("/tmp/%Other%".to_string()),
            "Other" => Some("/BOOM".to_string()),
            "Self" => Some("/tmp/%Self%".to_string()),
            _ => None,
        };
        let env = |name: &str| (name == "Other").then(|| "/BOOM2".to_string());
        assert_eq!(expand_with("%Desktop%", folder, env), "/tmp/%Other%");
        assert_eq!(expand_with("%Self%", folder, env), "/tmp/%Self%");
        assert_eq!(
            expand_with("%Desktop%|%Other%", folder, env),
            "/tmp/%Other%|/BOOM"
        );
    }

    #[test]
    fn a_folder_name_wins_over_an_env_var_of_the_same_name() {
        let env = |name: &str| (name == "Desktop").then(|| "ENV".to_string());
        assert_eq!(expand_with("%Desktop%", fake_folder, env), "/d");
    }

    #[test]
    fn an_env_var_is_used_when_the_folder_table_has_no_entry() {
        let env = |name: &str| (name == "HOME_X").then(|| "E".to_string());
        assert_eq!(expand_with("%HOME_X%", fake_folder, env), "E");
    }

    #[test]
    fn adjacent_tokens_expand_separately() {
        // The `%` that closes the first token opens the second; nothing between them is lost.
        let folder = |name: &str| match name {
            "a" => Some("A".to_string()),
            "b" => Some("B".to_string()),
            _ => None,
        };
        assert_eq!(expand_with("%a%%b%", folder, |_| None), "AB");
    }

    #[test]
    fn percent_edge_cases_with_fake_resolvers() {
        // (input, expected); Desktop -> /d, MyPictures -> /p, Other -> /o, nothing in the environment.
        let cases = [
            ("100%", "100%"),
            ("a%b", "a%b"),
            ("%", "%"),
            ("%%", "%%"),
            ("%Desktop", "%Desktop"),
            ("Desktop%", "Desktop%"),
            ("%Desktop%%", "/d%"),
            ("%%Desktop%", "%/d"),
            ("%%%Desktop%", "%%/d"),
            ("100%/%Desktop%", "100%//d"),
            ("50% off/%MyPictures%", "50% off//p"),
            ("%NOPE%Desktop%", "%NOPE/d"),
            ("%NOPE%", "%NOPE%"),
            ("%a%%b%", "%a%%b%"),
            ("%Desktop%%MyPictures%", "/d/p"),
            ("%Desktop %Desktop%", "%Desktop /d"),
            ("%De sktop%", "%De sktop%"),
            ("%Desktop%Other%", "/dOther%"),
            ("%é%Desktop%", "%é/d"),
            ("%C:\\%Desktop%", "%C:\\/d"),
        ];
        for (input, expected) in cases {
            assert_eq!(fake_expand(input), expected, "input {input:?}");
        }
    }

    #[test]
    fn adjacent_resolvable_names_around_percent_runs() {
        let folder = |name: &str| match name {
            "a" => Some("A".to_string()),
            "b" => Some("B".to_string()),
            _ => None,
        };
        assert_eq!(expand_with("%a%%b%", folder, |_| None), "AB");
        assert_eq!(expand_with("%%a%", folder, |_| None), "%A");
        assert_eq!(expand_with("%a%%", folder, |_| None), "A%");
    }

    #[test]
    fn env_names_are_any_text_between_percents() {
        let long = "x".repeat(200);
        let env = |name: &str| match name {
            "MY-DIR" => Some("/a".to_string()),
            "MY VAR" => Some("/b".to_string()),
            "app.dir" => Some("/c".to_string()),
            n if n == "x".repeat(200) => Some("/long".to_string()),
            _ => None,
        };
        let expand = |input: &str| expand_with(input, fake_folder, env);
        assert_eq!(expand("%MY-DIR%"), "/a");
        assert_eq!(expand("%MY VAR%/%app.dir%"), "/b//c");
        assert_eq!(expand(&format!("[%{long}%]")), "[/long]");
        assert_eq!(expand("%MY-DIR%%Desktop%"), "/a/d");
        assert_eq!(expand("%NOPE-X%%MY-DIR%"), "%NOPE-X%/a");
    }

    #[test]
    fn unmatched_percent_runs_scan_in_linear_time() {
        // No timing assertion: a scan that rescanned to the end of the text from every `%` would make
        // each of these quadratic, and millions of bytes of it would not finish.
        let n = 2_000_000;
        assert_eq!(fake_expand(&"%a".repeat(n)), "%a".repeat(n));
        assert_eq!(fake_expand(&"%".repeat(n)), "%".repeat(n));
        assert_eq!(fake_expand(&"%x%".repeat(n)), "%x%".repeat(n));
        assert_eq!(
            fake_expand(&"%Deskto".repeat(n / 4)),
            "%Deskto".repeat(n / 4)
        );
        assert_eq!(fake_expand(&"% ".repeat(n)), "% ".repeat(n));
        let spaces = format!("%{}", " ".repeat(1_000_000));
        assert_eq!(fake_expand(&spaces), spaces);
        let long = format!("%{}", "x".repeat(n));
        assert_eq!(fake_expand(&long), long);
        // `%a%b%c%...`: every other `%` closes a failed token.
        let alternating = "%a%b%c%d".repeat(n / 4);
        assert_eq!(fake_expand(&alternating), alternating);
    }

    #[test]
    fn a_special_folder_name_never_reaches_the_environment() {
        // A getter that has a value for every folder name; none may be asked for.
        let getter = |name: &str| match name {
            "ProgramFiles" => Some(String::new()),
            "Favorites" | "FAVORITES" | "favorites" | "ProgramFilesX86" | "Cookies" => {
                Some("FROM_ENV".to_string())
            }
            "MY_VAR" => Some("v".to_string()),
            _ => None,
        };
        for name in [
            "Favorites",
            "FAVORITES",
            "favorites",
            "ProgramFiles",
            "ProgramFilesX86",
            "Cookies",
        ] {
            assert_eq!(env_variable_with(name, getter), None, "{name}");
        }
        assert_eq!(env_variable_with("MY_VAR", getter).as_deref(), Some("v"));
        assert_eq!(env_variable_with("OTHER", getter), None);
    }

    #[test]
    fn ten_thousand_tokens_do_not_overflow_the_stack() {
        // Replacing once per occurrence used to recurse once per match and overflow here; the scan is
        // a loop, so this runs in linear time on constant stack.
        assert_eq!(
            fake_expand(&"%Desktop%".repeat(10_000)),
            "/d".repeat(10_000)
        );
    }

    #[test]
    fn multibyte_text_around_a_token_does_not_panic() {
        // U+0130 and U+1E9E change byte length under Unicode lowercasing, and the old
        // case-insensitive replace sliced the original by an index into the lowercased string; the
        // scan never lowercases, so there is no index to go wrong.
        assert_eq!(fake_expand("ẞ%Desktop%İ"), "ẞ/dİ");
    }

    #[test]
    fn a_path_without_percents_is_unchanged() {
        assert_eq!(fake_expand("C:/plain/path"), "C:/plain/path");
    }

    #[test]
    fn expands_env_and_keeps_unknown() {
        let env = |name: &str| (name == "SHAREX_TEST_VAR").then(|| "abc".to_string());
        assert_eq!(
            expand_with("x/%SHAREX_TEST_VAR%/%NOPE_NOT_SET%/y", fake_folder, env),
            "x/abc/%NOPE_NOT_SET%/y"
        );
    }

    // `Environment.SpecialFolder` has these 47 values. This is the test's own copy of the list the
    // resolver uses, so a forgotten or misspelled name fails the first assertion below.
    const SPECIAL_FOLDER_NAMES: &[&str] = &[
        "Desktop",
        "Programs",
        "MyDocuments",
        "Personal",
        "Favorites",
        "Startup",
        "Recent",
        "SendTo",
        "StartMenu",
        "MyMusic",
        "MyVideos",
        "DesktopDirectory",
        "MyComputer",
        "NetworkShortcuts",
        "Fonts",
        "Templates",
        "CommonStartMenu",
        "CommonPrograms",
        "CommonStartup",
        "CommonDesktopDirectory",
        "ApplicationData",
        "PrintHood",
        "LocalApplicationData",
        "InternetCache",
        "Cookies",
        "History",
        "CommonApplicationData",
        "Windows",
        "System",
        "ProgramFiles",
        "MyPictures",
        "UserProfile",
        "SystemX86",
        "ProgramFilesX86",
        "CommonProgramFiles",
        "CommonProgramFilesX86",
        "CommonTemplates",
        "CommonDocuments",
        "CommonAdminTools",
        "AdminTools",
        "CommonMusic",
        "CommonPictures",
        "CommonVideos",
        "Resources",
        "LocalizedResources",
        "CommonOemLinks",
        "CDBurning",
    ];

    #[test]
    fn the_name_list_is_exactly_the_dotnet_special_folders() {
        assert_eq!(super::SPECIAL_FOLDER_NAMES, SPECIAL_FOLDER_NAMES);
        assert_eq!(SPECIAL_FOLDER_NAMES.len(), 47);
        // Any casing canonicalizes through that list.
        assert_eq!(
            special_folder_variable("MYDOCUMENTS"),
            special_folder_variable("MyDocuments")
        );
    }

    /// A fake Windows environment: `(key, value)` pairs.
    fn win(
        vars: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        move |key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| std::ffi::OsString::from(*v))
        }
    }

    #[test]
    fn windows_folders_come_from_environment_variables() {
        let env = win(&[
            ("SystemRoot", "C:\\Windows"),
            ("ProgramFiles", "C:\\PF"),
            ("ProgramFiles(x86)", "C:\\PF86"),
            ("CommonProgramFiles", "C:\\CPF"),
            ("CommonProgramFiles(x86)", "C:\\CPF86"),
            ("ProgramData", "C:\\PD"),
            ("PUBLIC", "C:\\Pub"),
        ]);
        let get = |name: &str| windows_special_folder(name, &env);
        let p = |text: &str| Some(PathBuf::from(text));
        assert_eq!(get("windows"), p("C:\\Windows"));
        assert_eq!(
            get("system"),
            Some(PathBuf::from("C:\\Windows").join("System32"))
        );
        assert_eq!(
            get("systemx86"),
            Some(PathBuf::from("C:\\Windows").join("SysWOW64"))
        );
        assert_eq!(get("programfiles"), p("C:\\PF"));
        assert_eq!(get("programfilesx86"), p("C:\\PF86"));
        assert_eq!(get("commonprogramfiles"), p("C:\\CPF"));
        assert_eq!(get("commonprogramfilesx86"), p("C:\\CPF86"));
        assert_eq!(get("commonapplicationdata"), p("C:\\PD"));
        assert_eq!(
            get("commonstartmenu"),
            Some(
                PathBuf::from("C:\\PD")
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
            )
        );
        assert_eq!(
            get("commonstartup"),
            Some(
                PathBuf::from("C:\\PD")
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
                    .join("StartUp")
            )
        );
        assert_eq!(
            get("commontemplates"),
            Some(
                PathBuf::from("C:\\PD")
                    .join("Microsoft")
                    .join("Windows")
                    .join("Templates")
            )
        );
        assert_eq!(
            get("commonmusic"),
            Some(PathBuf::from("C:\\Pub").join("Music"))
        );
        assert_eq!(
            get("commondocuments"),
            Some(PathBuf::from("C:\\Pub").join("Documents"))
        );
        // No standard variable names these.
        for name in [
            "favorites",
            "recent",
            "sendto",
            "fonts",
            "templates",
            "cdburning",
        ] {
            assert_eq!(get(name), None, "{name}");
        }
    }

    #[test]
    fn windows_empty_or_missing_variables_leave_the_folder_unresolved() {
        let empty = win(&[
            ("ProgramFiles", ""),
            ("SystemRoot", ""),
            ("ProgramData", ""),
        ]);
        for name in [
            "programfiles",
            "windows",
            "system",
            "commonapplicationdata",
            "commonprograms",
            "programfilesx86",
        ] {
            assert_eq!(windows_special_folder(name, &empty), None, "{name}");
        }
        // An empty SystemRoot falls back to WINDIR; a set SystemRoot wins over it.
        let fallback = win(&[("SystemRoot", ""), ("WINDIR", "D:\\Win")]);
        assert_eq!(
            windows_special_folder("windows", &fallback),
            Some(PathBuf::from("D:\\Win"))
        );
        let both = win(&[("SystemRoot", "C:\\A"), ("WINDIR", "D:\\Win")]);
        assert_eq!(
            windows_special_folder("windows", &both),
            Some(PathBuf::from("C:\\A"))
        );
    }

    fn fake_linux_dirs() -> LinuxDirs {
        LinuxDirs {
            home: Some(PathBuf::from("/h")),
            data: Some(PathBuf::from("/h/.d")),
            config: Some(PathBuf::from("/h/.c")),
            cache: Some(PathBuf::from("/h/.k")),
            templates: Some(PathBuf::from("/x/T")),
        }
    }

    #[test]
    fn linux_folders_map_to_xdg_equivalents() {
        let dirs = fake_linux_dirs();
        let get = |name: &str| linux_special_folder(name, &dirs);
        let p = |text: &str| Some(PathBuf::from(text));
        assert_eq!(get("internetcache"), p("/h/.k"));
        assert_eq!(get("fonts"), p("/h/.d/fonts"));
        assert_eq!(get("templates"), p("/x/T"));
        assert_eq!(get("programs"), p("/h/.d/applications"));
        assert_eq!(get("startmenu"), p("/h/.d/applications"));
        assert_eq!(get("startup"), p("/h/.c/autostart"));
        assert_eq!(get("commonstartmenu"), p("/usr/share/applications"));
        assert_eq!(get("commonprograms"), p("/usr/share/applications"));
        assert_eq!(get("commonstartup"), p("/etc/xdg/autostart"));
        assert_eq!(get("commonapplicationdata"), p("/usr/share"));
        assert_eq!(get("programfiles"), p("/opt"));
        for name in ["windows", "system", "favorites", "commonmusic", "cdburning"] {
            assert_eq!(get(name), None, "{name}");
        }
        // Templates falls back to ~/Templates, and to nothing without a home.
        let no_xdg = LinuxDirs {
            templates: None,
            ..fake_linux_dirs()
        };
        assert_eq!(
            linux_special_folder("templates", &no_xdg),
            p("/h/Templates")
        );
        let nothing = LinuxDirs {
            home: None,
            data: None,
            config: None,
            cache: None,
            templates: None,
        };
        assert_eq!(linux_special_folder("templates", &nothing), None);
        assert_eq!(linux_special_folder("fonts", &nothing), None);
    }

    #[test]
    fn macos_folders_map_to_library_equivalents() {
        let home = Some(PathBuf::from("/Users/m"));
        let cache = Some(PathBuf::from("/Users/m/Library/Caches"));
        let get = |name: &str| macos_special_folder(name, home.clone(), cache.clone());
        let p = |text: &str| Some(PathBuf::from(text));
        assert_eq!(get("internetcache"), cache);
        assert_eq!(get("fonts"), p("/Users/m/Library/Fonts"));
        assert_eq!(get("programs"), p("/Applications"));
        assert_eq!(get("commonstartmenu"), p("/Applications"));
        assert_eq!(get("programfiles"), p("/opt"));
        assert_eq!(
            get("commonapplicationdata"),
            p("/Library/Application Support")
        );
        for name in ["templates", "startup", "commonstartup", "windows"] {
            assert_eq!(get(name), None, "{name}");
        }
    }

    /// Smoke test for the real resolver: `%token%` must equal `expected`, a `dirs` value read by the test.
    /// When the host has no such directory (no HOME, no user dirs) the test says so and returns, rather
    /// than comparing `None` to `None`.
    fn assert_real_expansion(token: &str, expected: Option<PathBuf>) {
        let Some(expected) = expected else {
            eprintln!("skipped: this host has no directory for {token}");
            return;
        };
        assert_eq!(
            expand_folder_variables(token),
            expected.to_string_lossy().as_ref(),
            "{token}"
        );
    }

    #[test]
    fn the_real_resolvers_expand_the_dirs_folders_here() {
        assert_real_expansion("%MyDocuments%", crate::sys::documents_dir());
        assert_real_expansion("%personal%", crate::sys::documents_dir());
        assert_real_expansion("%Desktop%", dirs::desktop_dir());
        assert_real_expansion("%MyPictures%", dirs::picture_dir());
        assert_real_expansion("%UserProfile%", dirs::home_dir());
        assert_real_expansion("%ApplicationData%", dirs::config_dir());
    }

    #[test]
    fn no_log_file_in_the_sandbox_or_with_the_disable_logging_policy() {
        let paths = AppPaths { personal_folder: PathBuf::from("p"), portable: false, sandbox: false };
        assert!(paths.log_file_unless(false).is_some_and(|f| f.starts_with(Path::new("p").join("Logs"))));
        assert_eq!(paths.log_file_unless(true), None);
        assert_eq!(AppPaths { sandbox: true, ..paths }.log_file_unless(false), None);
    }

    #[test]
    fn the_machine_specific_uploaders_file_is_named_after_the_machine() {
        assert_eq!(machine_specific_uploaders_config_name("DESKTOP-AB12"), Some("UploadersConfig-desktop-ab12.json".into()));
        // `SanitizeFileName` drops what a file name can't hold; nothing left keeps the shared file.
        assert_eq!(machine_specific_uploaders_config_name(" My:PC* "), Some("UploadersConfig-mypc.json".into()));
        assert_eq!(machine_specific_uploaders_config_name(""), None);
        assert_eq!(machine_specific_uploaders_config_name("::"), None);
    }

    #[test]
    fn the_machine_specific_uploaders_file_starts_as_a_copy_of_the_shared_one() {
        let dir = temp_dir("machine-uploaders");
        let paths = AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false };
        assert_eq!(paths.uploaders_config_file("", false), dir.join("UploadersConfig.json"));
        let Some(name) = machine_specific_uploaders_config_name(&crate::sys::machine_name()) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        // Without a shared file there is nothing to copy.
        assert_eq!(paths.uploaders_config_file("", true), dir.join(&name));
        assert!(!dir.join(&name).exists());
        // The sandbox copies nothing; otherwise the shared file is copied once and the copy kept after.
        std::fs::write(dir.join("UploadersConfig.json"), "shared").unwrap();
        let sandbox = AppPaths { sandbox: true, ..paths.clone() };
        sandbox.uploaders_config_file("", true);
        assert!(!dir.join(&name).exists());
        paths.uploaders_config_file("", true);
        assert_eq!(std::fs::read_to_string(dir.join(&name)).unwrap(), "shared");
        std::fs::write(dir.join(&name), "own").unwrap();
        paths.uploaders_config_file("", true);
        assert_eq!(std::fs::read_to_string(dir.join(&name)).unwrap(), "own");
    }

    #[test]
    fn config_file_next_to_the_executable_wins_when_it_exists() {
        let dir = temp_dir("location");
        let (exe, documents) = (dir.join("app"), dir.join("Documents").join("ShareX"));
        std::fs::create_dir_all(&exe).unwrap();
        assert_eq!(
            personal_path_config_file_in(&exe, &documents),
            documents.join("PersonalPath.cfg")
        );
        std::fs::write(exe.join("PersonalPath.cfg"), "").unwrap();
        assert_eq!(
            personal_path_config_file_in(&exe, &documents),
            exe.join("PersonalPath.cfg")
        );
    }

    #[test]
    fn config_round_trips_like_the_csharp_file() {
        let dir = temp_dir("round-trip");
        let file = dir
            .join("Documents")
            .join("ShareX")
            .join("PersonalPath.cfg");
        // Empty and no file yet: nothing to store.
        assert!(!write_personal_path_config(&file, "  ").unwrap());
        assert!(!file.exists());
        assert_eq!(read_personal_path_config(&file), "");
        // A new path creates the folder and the file, UTF-8 with a byte order mark, trimmed.
        assert!(write_personal_path_config(&file, "  D:\\ShareX data \r\n").unwrap());
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"\xEF\xBB\xBFD:\\ShareX data"
        );
        assert_eq!(read_personal_path_config(&file), "D:\\ShareX data");
        // The same path in another case is not a change.
        assert_eq!(write_personal_path_config(&file, "d:\\sharex DATA").unwrap(), !crate::sys::FILE_NAMES_IGNORE_CASE);
        // Clearing it keeps the file, empty, which means the default folder.
        assert!(write_personal_path_config(&file, "").unwrap());
        assert_eq!(read_personal_path_config(&file), "");
        assert!(!write_personal_path_config(&file, "").unwrap());
        // A file written without a byte order mark, with spaces around the path, reads the same.
        std::fs::write(&file, " %USERPROFILE%\\ShareX \n").unwrap();
        assert_eq!(read_personal_path_config(&file), "%USERPROFILE%\\ShareX");
        // One edited by hand and saved as "Unicode" (UTF-16) too.
        let utf16: Vec<u8> = "\u{FEFF}D:\\ShareX\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        std::fs::write(&file, utf16).unwrap();
        assert_eq!(read_personal_path_config(&file), "D:\\ShareX");
    }

    #[test]
    fn writing_to_a_place_that_is_not_a_folder_is_an_error() {
        let dir = temp_dir("blocked");
        std::fs::write(dir.join("file"), "").unwrap();
        assert!(
            write_personal_path_config(&dir.join("file").join("PersonalPath.cfg"), "x").is_err()
        );
    }

    #[test]
    fn preview_resolves_empty_relative_and_variable_paths() {
        let dir = temp_dir("preview");
        let (exe, documents) = (dir.join("app"), dir.join("Documents").join("ShareX"));
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "", false),
            documents
        );
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "   ", true),
            exe.join("ShareX")
        );
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "Data", false),
            exe.join("Data")
        );
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "./Data/../Other", false),
            exe.join("Other")
        );
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "../Data", false),
            dir.join("Data")
        );
        // A folder variable in the text expands before the path is made absolute.
        match dirs::home_dir().filter(|home| home.is_absolute()) {
            Some(home) => assert_eq!(
                personal_folder_preview_in(&exe, &documents, "%UserProfile%/ShareX", false),
                home.join("ShareX")
            ),
            None => eprintln!("skipped: this host has no absolute home directory"),
        }
        // Characters the system doesn't allow in a file name are removed, like `FileHelpers.SanitizePath`.
        let windows = std::path::MAIN_SEPARATOR == '\\';
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "Da*ta?", false),
            exe.join(if windows { "Data" } else { "Da*ta?" })
        );
        assert_eq!(
            sanitize_personal_path(" Team:Share\0X "),
            if windows { "TeamShareX" } else { "Team:ShareX" }
        );
        assert_eq!(
            sanitize_personal_path("C:\\Sha|reX"),
            if windows { "C:\\ShareX" } else { "C:\\Sha|reX" }
        );
        // A first character of more than one byte used to panic in `sanitize_path`.
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, "éa", false),
            exe.join("éa")
        );
        let absolute = dir.join("abs");
        assert_eq!(
            personal_folder_preview_in(&exe, &documents, &absolute.to_string_lossy(), false),
            absolute
        );
    }

    #[test]
    fn a_folder_that_cannot_be_created_falls_back_to_the_default() {
        let dir = temp_dir("ensure");
        std::fs::write(dir.join("file"), "").unwrap();
        let default = dir.join("Documents").join("ShareX");
        let mut paths = AppPaths {
            personal_folder: dir.join("file").join("ShareX"),
            portable: false,
            sandbox: false,
        };
        let error = paths.ensure_personal_folder(&default, Some("Registry"));
        assert_eq!(paths.personal_folder, default);
        match error {
            Some(StartupError::PersonalFolder {
                folder,
                detection_method,
                access_blocked,
                error,
            }) => {
                assert_eq!(folder, dir.join("file").join("ShareX"));
                assert_eq!(detection_method.as_deref(), Some("Registry"));
                // A file in the way is not what anti-virus software does.
                assert!(!access_blocked);
                assert!(!error.is_empty());
            }
            other => panic!("expected the personal folder error, got {other:?}"),
        }
        let mut paths = AppPaths {
            personal_folder: PathBuf::new(),
            portable: false,
            sandbox: false,
        };
        assert!(matches!(
            paths.ensure_personal_folder(&default, Some("Registry")),
            Some(StartupError::PersonalFolder { .. })
        ));
        assert_eq!(paths.personal_folder, default);
        let mut paths = AppPaths {
            personal_folder: dir.join("new").join("ShareX"),
            portable: false,
            sandbox: false,
        };
        assert_eq!(paths.ensure_personal_folder(&default, None), None);
        assert_eq!(paths.personal_folder, dir.join("new").join("ShareX"));
        assert!(paths.personal_folder.is_dir());
    }

    /// A throwaway layout: `app` (the executable's folder), `Documents/ShareX` and `LocalAppData`.
    struct Layout {
        dir: PathBuf,
        app: PathBuf,
        documents: PathBuf,
        local: PathBuf,
    }

    impl Layout {
        fn new(name: &str) -> Self {
            let dir = temp_dir(name);
            let app = dir.join("app");
            std::fs::create_dir_all(&app).unwrap();
            Self {
                app,
                documents: dir.join("Documents").join("ShareX"),
                local: dir.join("LocalAppData"),
                dir,
            }
        }

        fn detect(
            &self,
            args: &[&str],
            policy: &dyn Fn() -> Option<String>,
        ) -> PersonalPathStartup {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            detect_in(
                &args,
                &DetectEnv {
                    application_folder: self.app.clone(),
                    default_personal_folder: self.documents.clone(),
                    local_app_data: Some(self.local.clone()),
                    policy,
                },
            )
        }

        fn previous_config(&self) -> PathBuf {
            self.local.join("ShareX").join("PersonalPath.cfg")
        }

        fn write_previous_config(&self, text: &str) {
            std::fs::create_dir_all(self.local.join("ShareX")).unwrap();
            std::fs::write(self.previous_config(), text).unwrap();
        }
    }

    impl Drop for Layout {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn no_policy() -> Option<String> {
        None
    }

    fn unread_policy() -> Option<String> {
        panic!("the PersonalPath policy was read")
    }

    #[test]
    fn the_sandbox_comes_first_and_creates_nothing() {
        let layout = Layout::new("detect-sandbox");
        std::fs::write(layout.app.join("Portable"), "").unwrap();
        layout.write_previous_config("Old");
        let startup = layout.detect(&["-sandbox", "-portable"], &unread_policy);
        assert!(startup.paths.sandbox);
        assert!(!startup.paths.portable);
        assert_eq!(startup.paths.personal_folder, layout.documents);
        assert_eq!(startup.detection_method, None);
        assert!(startup.errors.is_empty());
        assert!(!layout.documents.exists());
        // No migration either.
        assert!(layout.previous_config().is_file());
    }

    #[test]
    fn a_file_or_task_named_like_a_folder_switch_is_not_one() {
        let layout = Layout::new("detect-names");
        for args in [&["sandbox"][..], &["portable"], &["-task", "p"]] {
            let startup = layout.detect(args, &no_policy);
            assert!(!startup.paths.sandbox && !startup.paths.portable, "{args:?}");
        }
        assert!(layout.detect(&["/Portable"], &no_policy).paths.portable);
    }

    #[test]
    fn portable_mode_comes_before_the_policy() {
        let layout = Layout::new("detect-portable");
        layout.write_previous_config("Old");
        let startup = layout.detect(&["-p"], &unread_policy);
        assert!(startup.paths.portable);
        assert_eq!(startup.paths.personal_folder, layout.app.join("ShareX"));
        assert_eq!(
            startup.detection_method.as_deref(),
            Some("Portable CLI flag")
        );
        assert!(startup.paths.personal_folder.is_dir());
        assert!(
            layout.previous_config().is_file(),
            "portable mode does not migrate"
        );

        // A folder named `Portable` is not the portable file (`File.Exists`).
        std::fs::create_dir_all(layout.app.join("Portable")).unwrap();
        assert!(!layout.detect(&[], &no_policy).paths.portable);
        std::fs::remove_dir(layout.app.join("Portable")).unwrap();

        std::fs::write(layout.app.join("Portable"), "").unwrap();
        let startup = layout.detect(&[], &unread_policy);
        assert!(startup.paths.portable);
        assert_eq!(
            startup.detection_method,
            Some(format!(
                "Portable file ({})",
                layout.app.join("Portable").display()
            ))
        );
    }

    #[test]
    fn the_policy_comes_before_personal_path_cfg() {
        let layout = Layout::new("detect-policy");
        let from_cfg = layout.dir.join("FromCfg");
        let from_policy = layout.dir.join("FromPolicy");
        write_personal_path_config(
            &layout.documents.join("PersonalPath.cfg"),
            &from_cfg.to_string_lossy(),
        )
        .unwrap();
        layout.write_previous_config("Old");
        let policy_text = from_policy.to_string_lossy().into_owned();
        let policy = move || Some(policy_text.clone());
        let startup = layout.detect(&[], &policy);
        assert!(!startup.paths.portable);
        assert_eq!(startup.paths.personal_folder, from_policy);
        assert_eq!(startup.detection_method.as_deref(), Some("Registry"));
        assert!(startup.errors.is_empty());
        assert!(from_policy.is_dir());
        assert!(
            layout.previous_config().is_file(),
            "the policy does not migrate"
        );

        // An empty policy is no policy (`string.IsNullOrEmpty`).
        let startup = layout.detect(&[], &|| Some(String::new()));
        assert_eq!(startup.paths.personal_folder, from_cfg);
        assert_eq!(
            startup.detection_method,
            Some(format!(
                "PersonalPath.cfg file ({})",
                layout.documents.join("PersonalPath.cfg").display()
            ))
        );
    }

    /// A policy set while ShareX runs, pointing where no folder can be made (#467): the launch gets the "Unable to
    /// create folder" box with `Registry`, ends up on the default folder (whose running instance it then forwards to),
    /// and neither reads `PersonalPath.cfg` nor migrates the old one.
    #[test]
    fn a_policy_folder_that_cannot_be_created_is_the_error_and_the_default_is_used() {
        let layout = Layout::new("detect-policy-blocked");
        std::fs::write(layout.dir.join("file"), "").unwrap();
        let blocked = layout.dir.join("file").join("ShareX");
        write_personal_path_config(
            &layout.documents.join("PersonalPath.cfg"),
            &layout.dir.join("FromCfg").to_string_lossy(),
        )
        .unwrap();
        layout.write_previous_config("Old");
        let policy_text = blocked.to_string_lossy().into_owned();
        let startup = layout.detect(&[], &move || Some(policy_text.clone()));
        assert_eq!(startup.paths.personal_folder, layout.documents);
        assert!(!startup.paths.portable);
        assert_eq!(startup.detection_method.as_deref(), Some("Registry"));
        match startup.errors.as_slice() {
            [
                StartupError::PersonalFolder {
                    folder,
                    detection_method,
                    ..
                },
            ] => {
                assert_eq!(folder, &blocked);
                assert_eq!(detection_method.as_deref(), Some("Registry"));
            }
            other => panic!("expected only the personal folder error, got {other:?}"),
        }
        assert!(
            !layout.dir.join("FromCfg").exists(),
            "PersonalPath.cfg is not read under a policy"
        );
        assert!(
            layout.previous_config().is_file(),
            "the policy does not migrate"
        );
    }

    #[test]
    fn without_anything_set_the_default_folder_is_used() {
        let layout = Layout::new("detect-default");
        let startup = layout.detect(&[], &no_policy);
        assert_eq!(startup.paths.personal_folder, layout.documents);
        assert_eq!(startup.detection_method, None);
        assert!(startup.errors.is_empty());
        assert!(layout.documents.is_dir());
    }

    #[test]
    fn an_old_config_moves_to_documents_and_its_folder_goes() {
        let layout = Layout::new("migrate-move");
        let custom = layout.dir.join("Custom");
        layout.write_previous_config(&custom.to_string_lossy());
        let startup = layout.detect(&[], &no_policy);
        assert!(startup.errors.is_empty(), "{:?}", startup.errors);
        assert!(!layout.local.join("ShareX").exists());
        assert!(layout.local.is_dir());
        // The moved file is the one that is read.
        assert_eq!(
            std::fs::read_to_string(layout.documents.join("PersonalPath.cfg")).unwrap(),
            custom.to_string_lossy()
        );
        assert_eq!(startup.paths.personal_folder, custom);
        assert!(
            startup
                .detection_method
                .unwrap()
                .starts_with("PersonalPath.cfg file (")
        );
    }

    #[test]
    fn an_old_config_is_dropped_when_documents_has_one() {
        let layout = Layout::new("migrate-keep");
        let current = layout.documents.join("PersonalPath.cfg");
        write_personal_path_config(&current, "Current").unwrap();
        layout.write_previous_config("Previous");
        let startup = layout.detect(&[], &no_policy);
        assert!(startup.errors.is_empty(), "{:?}", startup.errors);
        assert_eq!(read_personal_path_config(&current), "Current");
        assert!(!layout.local.join("ShareX").exists());
        assert_eq!(startup.paths.personal_folder, layout.app.join("Current"));
    }

    #[test]
    fn a_folder_with_other_files_stays_and_is_the_error() {
        let layout = Layout::new("migrate-not-empty");
        layout.write_previous_config("Moved");
        let other = layout.local.join("ShareX").join("Other.txt");
        std::fs::write(&other, "keep").unwrap();
        let startup = layout.detect(&[], &no_policy);
        // The file was moved before the folder failed, so the moved path is used.
        assert_eq!(startup.paths.personal_folder, layout.app.join("Moved"));
        assert!(!layout.previous_config().exists());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "keep");
        match startup.errors.as_slice() {
            [StartupError::Migration { error }] => {
                assert!(error.starts_with(&layout.local.join("ShareX").display().to_string()));
            }
            other => panic!("expected one migration error, got {other:?}"),
        }
    }

    #[test]
    fn nothing_migrates_without_an_old_config() {
        let layout = Layout::new("migrate-none");
        std::fs::create_dir_all(layout.local.join("ShareX")).unwrap();
        let startup = layout.detect(&[], &no_policy);
        assert!(startup.errors.is_empty());
        // Without the file, the folder is left alone.
        assert!(layout.local.join("ShareX").is_dir());
    }

    #[test]
    fn a_move_never_replaces_a_file_that_is_there() {
        let layout = Layout::new("move-exists");
        let (from, to) = (layout.dir.join("from.cfg"), layout.dir.join("to.cfg"));
        std::fs::write(&from, "old").unwrap();
        std::fs::write(&to, "new").unwrap();
        assert!(move_file(&from, &to).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert!(from.is_file());
        std::fs::remove_file(&to).unwrap();
        move_file(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "old");
        assert!(!from.exists());
        // A file that happens to have the temporary name is neither replaced nor removed.
        std::fs::write(&from, "again").unwrap();
        let taken = layout
            .dir
            .join(format!("other.cfg.{}.tmp", std::process::id()));
        std::fs::write(&taken, "keep").unwrap();
        assert!(move_file(&from, &layout.dir.join("other.cfg")).is_err());
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "keep");
        assert!(from.is_file());
        std::fs::remove_file(&taken).unwrap();
        // Only the published files are left; the temporary ones are gone either way.
        assert_eq!(
            std::fs::read_dir(&layout.dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
                .count(),
            0
        );
    }

    #[test]
    fn a_documents_folder_that_cannot_be_made_shows_the_csharp_errors() {
        let layout = Layout::new("migrate-blocked");
        // `Documents` is a file, so `Documents/ShareX` cannot be created.
        std::fs::write(layout.dir.join("Documents"), "").unwrap();
        layout.write_previous_config("Previous");
        let startup = layout.detect(&[], &no_policy);
        assert!(
            layout.previous_config().is_file(),
            "nothing is deleted when the move fails"
        );
        match startup.errors.as_slice() {
            [
                StartupError::CreateDirectory { .. },
                StartupError::Migration { .. },
                StartupError::PersonalFolder {
                    folder,
                    detection_method: None,
                    ..
                },
            ] => assert_eq!(folder, &layout.documents),
            other => panic!("expected the create, migration and folder errors, got {other:?}"),
        }
    }

    #[test]
    fn the_personal_folder_message_matches_the_csharp_text() {
        let error = StartupError::PersonalFolder {
            folder: PathBuf::from(r"X:\Team\ShareX"),
            detection_method: Some("Registry".into()),
            access_blocked: true,
            error: "Access is denied. (os error 5)".into(),
        };
        assert_eq!(error.caption(), "ShareX - Error");
        assert_eq!(
            error.message(),
            "Unable to create folder: \"X:\\Team\\ShareX\"\n\
             Personal path detection method: Registry\n\
             \n\
             Your anti-virus software or the controlled folder access feature in Windows could be blocking ShareX.\n\
             \n\
             Access is denied. (os error 5)"
        );
        let error = StartupError::PersonalFolder {
            folder: PathBuf::from(r"X:\ShareX"),
            detection_method: None,
            access_blocked: false,
            error: "gone".into(),
        };
        assert_eq!(
            error.message(),
            "Unable to create folder: \"X:\\ShareX\"\n\ngone"
        );
        let error = StartupError::CreateDirectory { error: "e".into() };
        assert_eq!(error.caption(), "ShareX - Error");
        assert_eq!(error.message(), "Could not create directory.\n\ne");
        assert_eq!(StartupError::Migration { error: "m".into() }.message(), "m");
    }

    #[test]
    fn access_blocked_is_access_denied_or_windows_file_not_found() {
        use std::io::{Error, ErrorKind};
        assert!(is_access_blocked(&Error::from(ErrorKind::PermissionDenied)));
        assert_eq!(
            is_access_blocked(&Error::from_raw_os_error(2)),
            cfg!(windows)
        );
        assert!(!is_access_blocked(&Error::from(ErrorKind::AlreadyExists)));
        assert!(!is_access_blocked(&Error::other("x")));
    }
}
