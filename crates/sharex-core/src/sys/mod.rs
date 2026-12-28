//! Platform code for `sharex-core` (R003 §6 rule 4): each function here picks the platform's module.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_clipboard;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_clipboard;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland_clipboard;
#[cfg(all(unix, not(target_os = "macos")))]
mod file_clipboard;
#[cfg(all(unix, not(target_os = "macos")))]
pub use file_clipboard::copy_files;
#[cfg(all(unix, not(target_os = "macos")))]
mod file_manager;
#[cfg(all(unix, not(target_os = "macos")))]
pub use file_manager::show_file;
// Compiled everywhere for its tests; only Linux (and the other non-macOS Unixes) uses it.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
mod xdg;

use std::path::{Path, PathBuf};

/// Narrows the folders Windows loads a DLL from to System32 and the executable's own folder, for the rest of the
/// process. Without it a DLL loaded by name is also looked for in the working folder and the folders of the PATH,
/// either of which may hold a file of the same name that is not ours. The executables call it first thing in `main`,
/// before anything loads a DLL. The ONNX Runtime DLLs stay next to the executable, where they are still found. The
/// other systems have no such call and do nothing.
pub fn restrict_dll_search_path() {
    #[cfg(windows)]
    windows::restrict_dll_search_path();
}

/// The folder portable mode keeps its `ShareX` folder, `Portable` file and `PersonalPath.cfg` in: the executable's
/// folder, except on macOS when the executable is inside an `.app` bundle, where it is the folder holding the
/// bundle, so nothing is written into the signed bundle.
pub fn portable_base_folder(application_folder: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(folder) = macos::app_bundle_parent(application_folder) {
        return folder;
    }
    application_folder.to_path_buf()
}

/// The running program `exe` at the path the user has it at, which on macOS need not be the one it runs from
/// (`macos::original_executable`).
pub fn original_executable(exe: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    return macos::original_executable(exe);
    #[cfg(not(target_os = "macos"))]
    exe
}

/// `Environment.GetFolderPath(SpecialFolder.MyDocuments)`: the user's Documents folder where .NET finds it. On Linux
/// that is `XDG_DOCUMENTS_DIR`, its `user-dirs.dirs` line, or `~/Documents` (`dirs` has no fallback and ignores the
/// variable); elsewhere it is `dirs::document_dir`.
pub fn documents_dir() -> Option<PathBuf> {
    #[cfg(all(unix, not(target_os = "macos")))]
    return xdg::documents_dir();
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    return dirs::document_dir();
}

/// The image on the Windows clipboard ([`windows_clipboard::image`]).
#[cfg(target_os = "windows")]
pub fn clipboard_image_windows() -> Option<image::RgbaImage> {
    windows_clipboard::image()
}

/// `WindowsClipboard.SetImage`: puts `dib` (`CF_DIB`), `png` and `html` (`HTML Format`) on the Windows clipboard.
#[cfg(windows)]
pub fn set_clipboard_image_windows(dib: &[u8], png: &[u8], html: Option<&str>) -> std::io::Result<()> {
    windows_clipboard::set_image(dib, png, html)
}

/// `GetSystemWindowsDirectoryW`: the Windows folder shared by every user (`C:\Windows`), even in a Remote Desktop
/// session, where `GetWindowsDirectoryW` can give a folder of the user's own. `None` when the call fails.
#[cfg(windows)]
pub fn windows_folder() -> Option<PathBuf> {
    windows::windows_folder()
}

/// Restricts `path` to owner-only read/write permissions (`0600`) on Unix, so another user of the computer cannot
/// read a file that holds a password or a token. Nothing on Windows, where the permissions of a file come from the
/// folder it is in.
pub fn set_owner_only_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return unix::set_owner_only_permissions(path);
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Writes `bytes` to `path`, which is created with owner-only permissions (`0600`) on Unix: the file holds a secret
/// from the moment it is written. The bytes reach the disk before it returns (`FileOptions.WriteThrough`), as the
/// settings rename the file over the old one next: a power cut after an unflushed rename leaves an empty file.
pub fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    return unix::write_owner_only(path, bytes);
    #[cfg(not(unix))]
    {
        use std::io::Write;
        let mut file = std::fs::File::create(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }
}

/// Creates `dir` and any missing parent directories with owner-only permissions (`0700`) on Unix.
pub fn create_dir_all_owner_only(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return unix::create_dir_all_owner_only(dir);
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Restricts the existing directory `dir` to its owner (`0700`) on Unix. Nothing on Windows.
pub fn set_owner_only_dir_permissions(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return unix::set_owner_only_dir_permissions(dir);
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Creates a brand-new writable file at `path` (`create_new`), with owner-only permissions (`0600`) on Unix.
pub fn create_owner_only_file(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    return unix::create_owner_only_file(path);
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new().write(true).create_new(true).open(path)
    }
}

/// Opens or creates `path` for appending, with owner-only permissions (`0600`) on Unix.
pub fn open_append_owner_only(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    return unix::open_append_owner_only(path);
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new().create(true).append(true).open(path)
    }
}

/// The bytes of the image on the Wayland clipboard in a format arboard does not read ([`crate::clipboard::pick_image_mime`]
/// picks it), or of the one on the Mac's; `None` elsewhere, or without the data-control protocol or such an image.
pub fn read_clipboard_image_bytes() -> Option<Vec<u8>> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        wayland_clipboard::read_image_bytes()
    }
    #[cfg(target_os = "macos")]
    return macos_clipboard::image_bytes();
    #[cfg(windows)]
    None
}

/// The registry key ShareX's system options live under, in `HKEY_LOCAL_MACHINE` and `HKEY_CURRENT_USER`
/// (`SystemOptions.RegistryPath`).
pub const SYSTEM_OPTIONS_KEY: &str = r"SOFTWARE\ShareX";

pub use sharex_imaging::machine_name;

/// `SystemOptions.GetSystemOptionString`: the string value `name` under [`SYSTEM_OPTIONS_KEY`], read from
/// `HKEY_LOCAL_MACHINE` first and from `HKEY_CURRENT_USER` when the machine has no string there. An empty string
/// in `HKEY_LOCAL_MACHINE` is a value, so the user's key is not read. Windows only: elsewhere there is no
/// registry and the option is never set.
pub fn system_option_string(name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::system_option_string(SYSTEM_OPTIONS_KEY, name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        None
    }
}

/// A registry value as .NET's `RegistryKey.GetValue` returns it, reduced to what `Convert.ToBoolean` can read:
/// `REG_SZ` and (expanded) `REG_EXPAND_SZ` are a string, `REG_DWORD` an `int` and `REG_QWORD` a `long`. Every other
/// type (`REG_BINARY`, `REG_MULTI_SZ`, ...) is `Other`, which `Convert.ToBoolean` throws on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum RegistryValue {
    String(String),
    Dword(u32),
    Qword(u64),
    Other,
}

/// `Convert.ToBoolean(object)` on a registry value: a number is on when it is not zero, and a string is
/// `bool.Parse`d ("True" or "False" in any case, with white space and NULs around it allowed). `None` is
/// where .NET throws (any other text, another value type), which `GetSystemOptionBoolean` catches and treats as
/// no value.
pub fn convert_to_boolean(value: &RegistryValue) -> Option<bool> {
    match value {
        RegistryValue::Dword(n) => Some(*n != 0),
        RegistryValue::Qword(n) => Some(*n != 0),
        RegistryValue::String(s) => {
            let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            if s.eq_ignore_ascii_case("true") {
                Some(true)
            } else if s.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        }
        RegistryValue::Other => None,
    }
}

/// `SystemOptions.GetSystemOptionBoolean`: the value `name` under [`SYSTEM_OPTIONS_KEY`] in `HKEY_LOCAL_MACHINE`,
/// then in `HKEY_CURRENT_USER` when the machine has no value `Convert.ToBoolean` can read, and `false` when neither
/// has one. A machine value of "False" is a value, so the user's key is not read. Windows only: elsewhere there is
/// no registry and the option is always `false`.
pub fn system_option_boolean(name: &str) -> bool {
    #[cfg(windows)]
    {
        windows::system_option_boolean(SYSTEM_OPTIONS_KEY, name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

/// The `DisableUpdateCheck` system option (`SystemOptions.DisableUpdateCheck`), read from the registry once per
/// run, as `SystemOptions.UpdateSystemOptions` does at startup. Always `false` off Windows.
pub fn disable_update_check_policy() -> bool {
    static POLICY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *POLICY.get_or_init(|| system_option_boolean("DisableUpdateCheck"))
}

/// The `DisableUpload` system option (`SystemOptions.DisableUpload`), read from the registry once per run, as
/// `SystemOptions.UpdateSystemOptions` does at startup: the upload menus are hidden and uploads are refused. Never set
/// off Windows, which has no registry.
pub fn disable_upload_policy() -> bool {
    static POLICY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *POLICY.get_or_init(|| system_option_boolean("DisableUpload"))
}

/// The `DisableLogging` system option (`SystemOptions.DisableLogging`), read from the registry once per run: no log
/// file is written. Never set off Windows, which has no registry.
pub fn disable_logging_policy() -> bool {
    static POLICY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *POLICY.get_or_init(|| system_option_boolean("DisableLogging"))
}

/// A time zone the system lists (`TimeZoneInfo` from `GetSystemTimeZones`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTimeZone {
    /// `Id`: the Windows id, such as `"Tokyo Standard Time"`.
    pub id: String,
    /// `DisplayName`, such as `"(UTC+09:00) Osaka, Sapporo, Tokyo"`.
    pub display_name: String,
    /// `BaseUtcOffset` in minutes.
    pub base_utc_offset_minutes: i32,
}

/// The system's own time zones where it has a list .NET reads (Windows' registry); `None` elsewhere, where the
/// caller lists the IANA zones as .NET does from the time zone database.
pub fn system_time_zones() -> Option<Vec<SystemTimeZone>> {
    #[cfg(windows)]
    {
        windows::system_time_zones()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// `Process.Start` with `UseShellExecute = false` and `CreateNoWindow = hidden`, then `WaitForExit`: runs `program`
/// with the `arguments` command line and waits for it to end. Windows gets the arguments as they are; elsewhere
/// they are split as .NET splits them ([`crate::external_program::split_arguments`]).
pub fn run_program(program: &Path, arguments: &str, hidden: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        windows::run_program(program, arguments, hidden)
    }
    #[cfg(not(windows))]
    {
        let _ = hidden;
        let arguments = crate::external_program::split_arguments(arguments);
        let mut command = if is_app_bundle(program) {
            let mut open = std::process::Command::new("/usr/bin/open");
            open.args(crate::external_program::open_app_arguments(program, &arguments, |argument| Path::new(argument).is_file()));
            open
        } else {
            let mut run = std::process::Command::new(program);
            run.args(&arguments);
            run
        };
        command.status().map(|_| ())
    }
}

/// Whether `path` is a Mac application (`/Applications/Preview.app`), which is a folder that `open` starts.
pub fn is_app_bundle(path: &Path) -> bool {
    cfg!(target_os = "macos") && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && path.is_dir()
}

/// `RegistryHelpers.SearchProgramPath`: where an installed program is, from the registry's `Applications` open or
/// edit command, else from the shell's `MuiCache`. Windows only.
pub fn search_program_path(file_name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::search_program_path(file_name)
    }
    #[cfg(not(windows))]
    {
        let _ = file_name;
        None
    }
}

/// Whether file names compare ignoring case, as .NET's `FileSystemWatcher` filters them: on Windows and macOS, not
/// on Linux.
pub const FILE_NAMES_IGNORE_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// Whether hotkey display labels use macOS modifier names (`Cmd`, `Option`) and after-capture task labels name Finder
/// instead of explorer (D167, D168): macOS only.
pub(crate) const MACOS_LABELS: bool = cfg!(target_os = "macos");

/// `FileHelpers.IsFileLocked`: whether another program holds the file open so it can't be opened exclusively
/// (`FileShare.None`). Elsewhere than Windows nothing locks a file that way, so it never is.
pub fn is_file_locked(path: &Path) -> bool {
    #[cfg(windows)]
    {
        windows::is_file_locked(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Gives the finished file `from` the name `to` in one step, failing instead of replacing a file named `to`, like
/// .NET's `File.Move`. Both paths must be in the same folder. Windows: `MoveFileExW` without
/// `MOVEFILE_REPLACE_EXISTING`, which also works on FAT32 and exFAT. Elsewhere: a hard link, then `from` is
/// removed (the old `PersonalPath.cfg` this is for only ever existed on Windows).
pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        windows::rename_no_replace(from, to)
    }
    #[cfg(not(windows))]
    {
        std::fs::hard_link(from, to)?;
        let _ = std::fs::remove_file(from);
        Ok(())
    }
}

/// The Windows system colour `index` (a `GetSysColor` index: `COLOR_HIGHLIGHT` is 13) as `0xAARRGGBB`, which is what
/// .NET gives a system colour name on Windows (`KnownColorTable.GetSystemColorArgb`). `None` elsewhere: .NET on Linux
/// and macOS has no system colours and uses fixed values, which the caller holds.
pub fn system_color(index: i32) -> Option<u32> {
    #[cfg(windows)]
    return Some(windows::system_color(index));
    #[cfg(not(windows))]
    {
        let _ = index;
        None
    }
}

/// Whether .NET would throw `FileNotFoundException` for `error` from a folder operation: Windows'
/// `ERROR_FILE_NOT_FOUND`. On Linux and macOS .NET reports a missing path in a folder operation as
/// `DirectoryNotFoundException`, so nothing counts there.
pub fn is_file_not_found(error: &std::io::Error) -> bool {
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    cfg!(windows) && error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND)
}

/// A regional format the system knows for the user (`CultureInfo.CurrentCulture`, which .NET takes from the system
/// on every platform). Patterns are in .NET/Win32 picture syntax (`dd/MM/yyyy`, `h:mm:ss tt`); day indexes start on
/// Monday (0 to 6) and month indexes on January (0 to 11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocaleItem {
    /// `NumberDecimalSeparator`.
    DecimalSeparator,
    /// `NumberGroupSeparator`.
    GroupSeparator,
    /// `ShortDatePattern`.
    ShortDatePattern,
    /// `LongDatePattern`.
    LongDatePattern,
    /// `LongTimePattern`.
    LongTimePattern,
    /// `AMDesignator`.
    AmDesignator,
    /// `PMDesignator`.
    PmDesignator,
    /// `DayNames`, from Monday.
    DayName(u8),
    /// `AbbreviatedDayNames`, from Monday.
    AbbreviatedDayName(u8),
    /// `MonthNames`, from January.
    MonthName(u8),
    /// `AbbreviatedMonthNames`, from January.
    AbbreviatedMonthName(u8),
}

/// The user's regional `item`: `GetLocaleInfoEx` on Windows, the POSIX locale of the environment (`LC_ALL`,
/// `LC_NUMERIC`, `LC_TIME`, `LANG`) on Linux and macOS. `None` where the system has none, or the locale is POSIX's
/// `C`, so the caller falls back to its invariant format.
pub(crate) fn locale_info(item: LocaleItem) -> Option<String> {
    #[cfg(windows)]
    {
        windows::locale_info(item)
    }
    #[cfg(unix)]
    {
        unix::locale_info(item)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = item;
        None
    }
}

/// The `item` of a language, `de` or `es-MX`, whatever the user's region is. `None` where the system has none.
pub(crate) fn language_info(language: &str, item: LocaleItem) -> Option<String> {
    #[cfg(windows)]
    {
        windows::language_info(language, item)
    }
    #[cfg(unix)]
    {
        unix::language_info(language, item)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (language, item);
        None
    }
}

/// The language of the user's region, `de` for Germany. `None` for POSIX's `C`.
pub(crate) fn region_language() -> Option<String> {
    #[cfg(windows)]
    {
        windows::region_language()
    }
    #[cfg(unix)]
    {
        unix::region_language()
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// The first day of the week of the user's region (`DateTimeFormat.FirstDayOfWeek`), or `None` when the system
/// does not say.
pub(crate) fn first_day_of_week() -> Option<chrono::Weekday> {
    #[cfg(windows)]
    {
        windows::first_day_of_week()
    }
    #[cfg(unix)]
    {
        unix::first_day_of_week()
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// The system's own date formatter: on Windows `GetDateFormatEx` with the short date, or with `picture` when there
/// is one, for the user's region or for a `language`. `None` elsewhere, where the caller formats the
/// [`LocaleItem::ShortDatePattern`] itself.
pub(crate) fn format_date(date: &chrono::NaiveDate, picture: Option<&str>, language: Option<&str>) -> Option<String> {
    #[cfg(windows)]
    {
        windows::format_date(date, picture, language)
    }
    #[cfg(not(windows))]
    {
        let _ = (date, picture, language);
        None
    }
}

/// The system's own time formatter: on Windows `GetTimeFormatEx`, with or without the seconds. `None` elsewhere,
/// where the caller formats the [`LocaleItem::LongTimePattern`] itself.
pub(crate) fn format_time(time: &chrono::NaiveTime, seconds: bool) -> Option<String> {
    #[cfg(windows)]
    {
        windows::format_time(time, seconds)
    }
    #[cfg(not(windows))]
    {
        let _ = (time, seconds);
        None
    }
}

/// The order of `GetSystemOptionString`: the machine's value, and the user's only when the machine has none. An
/// empty machine value counts as a value.
#[cfg_attr(not(windows), allow(dead_code))]
fn machine_then_user<T>(
    machine: impl FnOnce() -> Option<T>,
    user: impl FnOnce() -> Option<T>,
) -> Option<T> {
    machine().or_else(user)
}

/// The order of `GetSystemOptionBoolean`: the machine's value when `Convert.ToBoolean` reads it, else the user's,
/// else `false`.
#[cfg_attr(not(windows), allow(dead_code))]
fn machine_then_user_boolean(
    machine: impl FnOnce() -> Option<RegistryValue>,
    user: impl FnOnce() -> Option<RegistryValue>,
) -> bool {
    machine_then_user(
        || machine().as_ref().and_then(convert_to_boolean),
        || user().as_ref().and_then(convert_to_boolean),
    )
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_value_wins_and_an_empty_one_still_counts() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(machine_then_user(|| some("M"), || some("U")), some("M"));
        assert_eq!(machine_then_user(|| None, || some("U")), some("U"));
        // `GetValueString` returned "", which is not null, so `HKEY_CURRENT_USER` is not read.
        assert_eq!(
            machine_then_user(|| some(""), || panic!("the user key was read")),
            some("")
        );
        assert_eq!(machine_then_user(|| None::<String>, || None), None);
    }

    #[test]
    fn registry_values_convert_like_convert_to_boolean() {
        use RegistryValue::*;
        let text = |s: &str| convert_to_boolean(&String(s.to_string()));
        assert_eq!(convert_to_boolean(&Dword(1)), Some(true));
        assert_eq!(convert_to_boolean(&Dword(0xFFFF_FFFF)), Some(true));
        assert_eq!(convert_to_boolean(&Dword(0)), Some(false));
        assert_eq!(convert_to_boolean(&Qword(2)), Some(true));
        assert_eq!(convert_to_boolean(&Qword(0)), Some(false));
        assert_eq!(text("True"), Some(true));
        assert_eq!(text("TRUE"), Some(true));
        assert_eq!(text("  true \0"), Some(true));
        assert_eq!(text("\0true"), Some(true));
        assert_eq!(text("false"), Some(false));
        // `bool.Parse` throws on these, so they are no value.
        for s in ["1", "0", "yes", "", "tru e"] {
            assert_eq!(text(s), None, "{s:?}");
        }
        assert_eq!(convert_to_boolean(&Other), None);
    }

    #[test]
    fn the_machine_boolean_wins_unless_it_cannot_be_read() {
        use RegistryValue::*;
        let s = |v: &str| Some(String(v.to_string()));
        assert!(machine_then_user_boolean(|| Some(Dword(1)), || panic!("the user key was read")));
        // "False" on the machine is a value: an admin's off is not overridden by the user.
        assert!(!machine_then_user_boolean(|| s("False"), || panic!("the user key was read")));
        assert!(machine_then_user_boolean(|| None, || s("true")));
        // A machine value `Convert.ToBoolean` throws on is skipped, as the C# `catch` does.
        assert!(machine_then_user_boolean(|| s("yes"), || Some(Dword(1))));
        assert!(machine_then_user_boolean(|| Some(Other), || Some(Qword(1))));
        assert!(!machine_then_user_boolean(|| s("yes"), || Some(Other)));
        assert!(!machine_then_user_boolean(|| None, || None));
    }

    #[test]
    fn no_policy_off_windows() {
        if !cfg!(windows) {
            assert!(!system_option_boolean("DisableUpdateCheck"));
            assert!(!disable_update_check_policy());
        }
    }

    #[test]
    fn only_windows_file_not_found_counts_as_file_not_found() {
        let not_found = std::io::Error::from_raw_os_error(2);
        assert_eq!(is_file_not_found(&not_found), cfg!(windows));
        assert!(!is_file_not_found(&std::io::Error::from_raw_os_error(3)));
        assert!(!is_file_not_found(&std::io::Error::other("x")));
    }
}
