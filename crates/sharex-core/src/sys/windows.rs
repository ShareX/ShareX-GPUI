//! Windows registry reads for the system options (`SystemOptions`, `RegistryHelpers.GetValueString`), and the
//! user's regional formats (`GetLocaleInfoEx`, `GetDateFormatEx`, `GetTimeFormatEx`).

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_EXPAND_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
    RRF_NOEXPAND, RRF_RT_ANY, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_QWORD, RRF_RT_REG_SZ,
    RegGetValueW,
};

use super::RegistryValue;

/// `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR)`. It only fails on a
/// Windows without the call (before Windows 8 without KB2533623), which ShareX does not run on, so the result is not
/// checked.
pub fn restrict_dll_search_path() {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };

    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR);
    }
}

/// `SystemOptions.GetSystemOptionString`: `HKEY_LOCAL_MACHINE\<key>`, then `HKEY_CURRENT_USER\<key>` when the
/// first gave no string.
pub fn system_option_string(key: &str, name: &str) -> Option<String> {
    super::machine_then_user(
        || registry_string(HKEY_LOCAL_MACHINE, key, name),
        || registry_string(HKEY_CURRENT_USER, key, name),
    )
}

/// `SystemOptions.GetSystemOptionBoolean`: `Convert.ToBoolean` of `HKEY_LOCAL_MACHINE\<key>`, then of
/// `HKEY_CURRENT_USER\<key>` when the first gave no value it can read, else `false`.
pub fn system_option_boolean(key: &str, name: &str) -> bool {
    super::machine_then_user_boolean(
        || registry_value(HKEY_LOCAL_MACHINE, key, name),
        || registry_value(HKEY_CURRENT_USER, key, name),
    )
}

/// `RegistryHelpers.GetValue`: the value by its stored type, as .NET's `RegistryKey.GetValue` returns it (strings
/// expanded). `None` for a missing key or value, or a key that cannot be read.
pub fn registry_value(hive: HKEY, key: &str, name: &str) -> Option<RegistryValue> {
    let (wkey, wname) = (wide(key), wide(name));
    let mut kind: REG_VALUE_TYPE = 0;
    let mut bytes: u32 = 0;
    // SAFETY: both strings are NUL-terminated and outlive the call; a null data pointer asks for the type and size.
    let status = unsafe {
        RegGetValueW(
            hive,
            wkey.as_ptr(),
            wname.as_ptr(),
            RRF_RT_ANY | RRF_NOEXPAND,
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    match kind {
        REG_SZ | REG_EXPAND_SZ => registry_string(hive, key, name).map(RegistryValue::String),
        REG_DWORD => {
            let mut value: u32 = 0;
            read_fixed(hive, &wkey, &wname, RRF_RT_REG_DWORD, &mut value).then_some(RegistryValue::Dword(value))
        }
        REG_QWORD => {
            let mut value: u64 = 0;
            read_fixed(hive, &wkey, &wname, RRF_RT_REG_QWORD, &mut value).then_some(RegistryValue::Qword(value))
        }
        _ => Some(RegistryValue::Other),
    }
}

/// Reads a fixed-size value (`REG_DWORD`, `REG_QWORD`) of exactly `T`'s size into `out`; `false` when it fails.
fn read_fixed<T: Copy>(hive: HKEY, key: &[u16], name: &[u16], flags: u32, out: &mut T) -> bool {
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `key` and `name` are NUL-terminated, `out` is valid for `size` bytes, and `flags` restricts the read
    // to one type of that size.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            name.as_ptr(),
            flags,
            std::ptr::null_mut(),
            (out as *mut T).cast(),
            &mut size,
        )
    };
    status == ERROR_SUCCESS && size as usize == std::mem::size_of::<T>()
}

/// `RegistryHelpers.GetValueString`: `RegistryKey.GetValue(name) as string` in the default registry view.
/// A `REG_SZ` value is returned as it is and a `REG_EXPAND_SZ` value with its environment variables expanded,
/// like .NET's `GetValue`. A missing key or value, a value of another type (`REG_DWORD`, `REG_MULTI_SZ`, ...) and
/// a key that cannot be read are all `None`, where .NET returns `null`.
pub fn registry_string(hive: HKEY, key: &str, name: &str) -> Option<String> {
    let key = wide(key);
    let name = wide(name);
    // `RRF_RT_REG_SZ` without `RRF_NOEXPAND` takes `REG_SZ` and, expanded, `REG_EXPAND_SZ`. The size of an
    // expanded string is only known once it is read, so a buffer that turns out too small is grown and the read
    // is tried again.
    let mut bytes: u32 = 0;
    // The stored type, which the expanding read below reports as `REG_SZ`.
    let mut kind: REG_VALUE_TYPE = 0;
    // SAFETY: both strings are NUL-terminated and outlive the call; a null data pointer asks for the size only.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            &mut kind,
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    for _ in 0..4 {
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: `buffer` is valid for `size` bytes, and the strings are NUL-terminated.
        let status = unsafe {
            RegGetValueW(
                hive,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == ERROR_MORE_DATA {
            bytes = size.max(bytes.saturating_mul(2));
            continue;
        }
        if status != ERROR_SUCCESS {
            return None;
        }
        let text = &buffer[..(size as usize / 2).min(buffer.len())];
        let text = if kind == REG_EXPAND_SZ {
            // After the expansion `size` may still be that of the stored text, so the expanded text ends at its NUL.
            &text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]
        } else {
            // `size` counts the terminating NUL. Like .NET, only that one NUL is removed, so a NUL inside the value
            // stays in the text.
            text.strip_suffix(&[0]).unwrap_or(text)
        };
        return Some(String::from_utf16_lossy(text));
    }
    None
}

/// `RegLoadMUIStringW` of the indirect string value `name` (such as `@tzres.dll,-930`) of the open `key`, in the
/// user's language. `None` when it can't be loaded or is empty.
fn load_mui_string(key: HKEY, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::RegLoadMUIStringW;
    let mut text = [0u16; 256];
    let mut written = 0u32;
    let name = wide(name);
    // SAFETY: `text` is valid for its size in bytes and `name` is NUL-terminated; no directory is given, so the
    // system's is used.
    let status = unsafe {
        RegLoadMUIStringW(key, name.as_ptr(), text.as_mut_ptr(), (text.len() * 2) as u32, &mut written, 0, std::ptr::null())
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let text = &text[..(written as usize / 2).min(text.len())];
    let text = String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())]);
    (!text.is_empty()).then_some(text)
}

/// Whether the user's UI language is English, as `CultureInfo.CurrentUICulture.TwoLetterISOLanguageName == "en"`.
fn ui_language_is_english() -> bool {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    const LANG_ENGLISH: u16 = 0x09;
    // SAFETY: takes no arguments and returns the language id.
    let language = unsafe { GetUserDefaultUILanguage() };
    language & 0x3ff == LANG_ENGLISH
}

/// The display name .NET gives `UTC`, which `GetSystemTimeZones` takes from `TimeZoneInfo.Utc` and not from the
/// registry: `"(UTC) "` and `GetUtcStandardDisplayName`. That is the fixed "Coordinated Universal Time" for an
/// English UI language (where the registry may say "Co-ordinated"), else the registry's `MUI_Std` in the user's
/// language, then `Std`, with the fixed name again for nothing, "GMT" or "UTC".
fn utc_display_name(english_ui: bool, mui_std: Option<String>, std: Option<String>) -> String {
    const FIXED: &str = "Coordinated Universal Time";
    let standard = if english_ui {
        None
    } else {
        mui_std.or(std.filter(|s| !s.is_empty()))
    };
    let standard = match standard.as_deref() {
        None | Some("GMT" | "UTC") => FIXED,
        Some(name) => name,
    };
    format!("(UTC) {standard}")
}

/// The time zones under `HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones`, as .NET's
/// `TimeZoneInfo.GetSystemTimeZones` reads them on Windows: the key name is the id, the display name is the
/// localized `MUI_Display` (`Display` when that can't be loaded) except for `UTC` (`utc_display_name`), and the
/// base offset is minus the `TZI` bias. `None` when the key can't be read.
pub fn system_time_zones() -> Option<Vec<super::SystemTimeZone>> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, KEY_READ, RRF_RT_REG_BINARY};
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";
    let key = wide(KEY);
    let mut root: HKEY = std::ptr::null_mut();
    // SAFETY: `key` is NUL-terminated and `root` receives the opened key, closed below.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut root) } != ERROR_SUCCESS {
        return None;
    }
    let mut zones = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` characters; the class and time outputs are not asked for.
        let status = unsafe {
            RegEnumKeyExW(root, index, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let id = String::from_utf16_lossy(&name[..len as usize]);
        let sub = wide(&id);
        let mut zone: HKEY = std::ptr::null_mut();
        // SAFETY: as above, relative to the open `root`.
        if unsafe { RegOpenKeyExW(root, sub.as_ptr(), 0, KEY_READ, &mut zone) } != ERROR_SUCCESS {
            continue;
        }
        let display = if id.eq_ignore_ascii_case("UTC") {
            let std = registry_string(HKEY_LOCAL_MACHINE, &format!(r"{KEY}\{id}"), "Std");
            utc_display_name(ui_language_is_english(), load_mui_string(zone, "MUI_Std"), std)
        } else {
            // `MUI_Display` names a string in tzres.dll in the user's language.
            load_mui_string(zone, "MUI_Display")
                .or_else(|| registry_string(HKEY_LOCAL_MACHINE, &format!(r"{KEY}\{id}"), "Display"))
                .unwrap_or_else(|| id.clone())
        };
        // `TZI`: a `REG_TZI_FORMAT`, whose first field is the bias in minutes (UTC = local + bias).
        let mut tzi = [0u8; 44];
        let mut size = tzi.len() as u32;
        let empty = wide("");
        let tzi_name = wide("TZI");
        // SAFETY: `tzi` is valid for `size` bytes.
        let status = unsafe { RegGetValueW(zone, empty.as_ptr(), tzi_name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), tzi.as_mut_ptr().cast(), &mut size) };
        // SAFETY: `zone` was opened above.
        unsafe { RegCloseKey(zone) };
        if status != ERROR_SUCCESS || size < 4 {
            continue;
        }
        let bias = i32::from_le_bytes([tzi[0], tzi[1], tzi[2], tzi[3]]);
        zones.push(super::SystemTimeZone { id, display_name: display, base_utc_offset_minutes: -bias });
    }
    // SAFETY: `root` was opened above.
    unsafe { RegCloseKey(root) };
    Some(zones)
}

/// [`super::windows_folder`] on Windows.
pub fn windows_folder() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: `buffer` holds `buffer.len()` characters.
        let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 {
            return None;
        }
        // The length without the NUL when it fit, else the size the buffer needs with the NUL.
        if len < buffer.len() {
            return Some(std::ffi::OsString::from_wide(&buffer[..len]).into());
        }
        buffer.resize(len, 0);
    }
}

/// [`super::is_file_locked`] on Windows: opening it for reading with no sharing fails with a sharing violation.
pub fn is_file_locked(path: &std::path::Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(path).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound)
}

/// [`super::search_program_path`] on Windows.
pub fn search_program_path(file_name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY_CLASSES_ROOT, KEY_READ};
    // `HKEY_CLASSES_ROOT\Applications\<file>\shell\<open|edit>\command`, its default value.
    for command in ["open", "edit"] {
        if let Some(value) = registry_string(HKEY_CLASSES_ROOT, &format!(r"Applications\{file_name}\shell\{command}\command"), "") {
            let path = crate::external_program::parse_quote_string(&value);
            if !path.is_empty() && std::path::Path::new(&path).is_file() {
                return Some(path);
            }
        }
    }
    // The value names of `MuiCache`, without `.ApplicationCompany` / `.FriendlyAppName`.
    let key = wide(r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache");
    let mut root: HKEY = std::ptr::null_mut();
    // SAFETY: `key` is NUL-terminated; the opened key is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut root) } != ERROR_SUCCESS {
        return None;
    }
    let mut found = None;
    for index in 0.. {
        let mut name = vec![0u16; 1024];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` characters; the type and data are not asked for.
        let status = unsafe {
            RegEnumValueW(root, index, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if status == ERROR_MORE_DATA {
            continue;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        let mut path = String::from_utf16_lossy(&name[..len as usize]);
        for trim in [".ApplicationCompany", ".FriendlyAppName"] {
            if ends_with_ignore_case(&path, trim) {
                path.truncate(path.len() - trim.len());
            }
        }
        if ends_with_ignore_case(&path, file_name) && std::path::Path::new(&path).is_file() {
            found = Some(path);
            break;
        }
    }
    // SAFETY: `root` was opened above.
    unsafe { RegCloseKey(root) };
    found
}

/// [`super::run_program`] on Windows: the command line is `"program" arguments`, as .NET builds it, and a hidden
/// window is `CREATE_NO_WINDOW`.
pub fn run_program(program: &std::path::Path, arguments: &str, hidden: bool) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    if !arguments.is_empty() {
        command.raw_arg(arguments);
    }
    if hidden {
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.status().map(|_| ())
}

/// `MoveFileExW(from, to, 0)`: a move that fails when `to` exists.
pub fn rename_no_replace(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let path = |p: &std::path::Path| -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (from, to) = (path(from), path(to));
    // SAFETY: both paths are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

// --- Regional formats (`CultureInfo.CurrentCulture`), read with the user's default locale ---

/// `GetLocaleInfoEx` for the user's default locale.
pub(super) fn locale_info(item: super::LocaleItem) -> Option<String> {
    locale_text(None, locale_type(item))
}

/// `GetLocaleInfoEx` for a language's name (`de`, `es-MX`).
pub(super) fn language_info(language: &str, item: super::LocaleItem) -> Option<String> {
    locale_text(Some(language), locale_type(item))
}

/// `LOCALE_SISO639LANGNAME` of the user's default locale.
pub(super) fn region_language() -> Option<String> {
    locale_text(None, windows_sys::Win32::Globalization::LOCALE_SISO639LANGNAME)
}

fn locale_type(item: super::LocaleItem) -> u32 {
    use super::LocaleItem::*;
    use windows_sys::Win32::Globalization::{
        LOCALE_S1159, LOCALE_S2359, LOCALE_SABBREVDAYNAME1, LOCALE_SABBREVMONTHNAME1,
        LOCALE_SDAYNAME1, LOCALE_SDECIMAL, LOCALE_SLONGDATE, LOCALE_SMONTHNAME1, LOCALE_SSHORTDATE, LOCALE_STHOUSAND,
        LOCALE_STIMEFORMAT,
    };
    match item {
        DecimalSeparator => LOCALE_SDECIMAL,
        GroupSeparator => LOCALE_STHOUSAND,
        ShortDatePattern => LOCALE_SSHORTDATE,
        LongDatePattern => LOCALE_SLONGDATE,
        LongTimePattern => LOCALE_STIMEFORMAT,
        AmDesignator => LOCALE_S1159,
        PmDesignator => LOCALE_S2359,
        // The day constants start on Monday, as the index does.
        DayName(i) => LOCALE_SDAYNAME1 + u32::from(i.min(6)),
        AbbreviatedDayName(i) => LOCALE_SABBREVDAYNAME1 + u32::from(i.min(6)),
        MonthName(i) => LOCALE_SMONTHNAME1 + u32::from(i.min(11)),
        AbbreviatedMonthName(i) => LOCALE_SABBREVMONTHNAME1 + u32::from(i.min(11)),
    }
}

/// `GetLocaleInfoEx` for the locale `name`, else for the user's default locale.
fn locale_text(name: Option<&str>, lc_type: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::GetLocaleInfoEx;
    let name = name.map(wide);
    let name = name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
    let mut buf = [0u16; 128];
    // SAFETY: the buffer is valid for its length; the name is NUL-terminated, or null for the user's default locale.
    let n = unsafe { GetLocaleInfoEx(name, lc_type, buf.as_mut_ptr(), buf.len() as i32) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// `LOCALE_IFIRSTDAYOFWEEK`, where 0 is Monday.
pub(super) fn first_day_of_week() -> Option<chrono::Weekday> {
    use windows_sys::Win32::Globalization::LOCALE_IFIRSTDAYOFWEEK;
    let n = locale_number(LOCALE_IFIRSTDAYOFWEEK)?;
    (n < 7).then(|| chrono::Weekday::try_from(n as u8).ok()).flatten()
}

fn locale_number(lc_type: u32) -> Option<u32> {
    use windows_sys::Win32::Globalization::GetLocaleInfoEx;
    let mut buf = [0u16; 16];
    // SAFETY: the buffer is valid for its length; a null locale name is the user's default locale.
    let n = unsafe { GetLocaleInfoEx(std::ptr::null(), lc_type, buf.as_mut_ptr(), buf.len() as i32) };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]).trim().parse().ok()).flatten()
}

fn system_time(date: chrono::NaiveDate, time: chrono::NaiveTime) -> windows_sys::Win32::Foundation::SYSTEMTIME {
    use chrono::{Datelike as _, Timelike as _};
    windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: date.year() as u16,
        wMonth: date.month() as u16,
        wDayOfWeek: date.weekday().num_days_from_sunday() as u16,
        wDay: date.day() as u16,
        wHour: time.hour() as u16,
        wMinute: time.minute() as u16,
        wSecond: time.second().min(59) as u16,
        wMilliseconds: 0,
    }
}

/// `GetDateFormatEx` with the locale of `language`, else the user's default locale: the short date (`DATE_SHORTDATE`)
/// without a picture, else the picture (`d`, `dd`, `ddd`, `dddd`, `M` .. `MMMM`, `y` .. `yyyy`, quoted text).
pub(super) fn format_date(date: &chrono::NaiveDate, picture: Option<&str>, language: Option<&str>) -> Option<String> {
    use windows_sys::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx};
    let st = system_time(*date, chrono::NaiveTime::MIN);
    let picture = picture.map(wide);
    let language = language.map(wide);
    let mut buf = [0u16; 256];
    // SAFETY: the buffer is valid for its length; the picture and the language, when there is one, are NUL-terminated;
    // a null locale name is the user's default locale.
    let n = unsafe {
        GetDateFormatEx(
            language.as_ref().map_or(std::ptr::null(), |l| l.as_ptr()),
            if picture.is_some() { 0 } else { DATE_SHORTDATE },
            &st,
            picture.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            buf.as_mut_ptr(),
            buf.len() as i32,
            std::ptr::null(),
        )
    };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// `GetTimeFormatEx` with the user's default locale and time format, without the seconds (`TIME_NOSECONDS`) unless
/// `seconds`.
pub(super) fn format_time(time: &chrono::NaiveTime, seconds: bool) -> Option<String> {
    use windows_sys::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
    let st = system_time(chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap_or_default(), *time);
    let mut buf = [0u16; 128];
    // SAFETY: the buffer is valid for its length; a null locale name is the user's default locale.
    let n = unsafe {
        GetTimeFormatEx(
            std::ptr::null(),
            if seconds { 0 } else { TIME_NOSECONDS },
            &st,
            std::ptr::null(),
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// `EndsWith(suffix, OrdinalIgnoreCase)` for an ASCII suffix, without slicing inside a character.
fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    let start = text.len().wrapping_sub(suffix.len());
    text.len() >= suffix.len() && text.is_char_boundary(start) && text[start..].eq_ignore_ascii_case(suffix)
}

/// `ColorTranslator.COLORREFToARGB(GetSysColor(index))`: opaque, as .NET makes it.
pub fn system_color(index: i32) -> u32 {
    // SAFETY: `GetSysColor` takes any index and returns 0 for one it does not know.
    let bgr = unsafe { windows_sys::Win32::Graphics::Gdi::GetSysColor(index as _) };
    let (r, g, b) = (bgr & 0xFF, (bgr >> 8) & 0xFF, (bgr >> 16) & 0xFF);
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        REG_BINARY, REG_MULTI_SZ, RegDeleteTreeW, RegSetKeyValueW,
    };

    fn some(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn utc_name_is_the_fixed_one_for_an_english_ui() {
        // The registry of an en-GB machine says "Co-ordinated"; .NET ignores it for English UI languages.
        assert_eq!(
            utc_display_name(true, some("Co-ordinated Universal Time"), some("Co-ordinated Universal Time")),
            "(UTC) Coordinated Universal Time"
        );
        assert_eq!(utc_display_name(true, None, None), "(UTC) Coordinated Universal Time");
    }

    #[test]
    fn utc_name_comes_from_the_registry_for_other_languages() {
        // `MUI_Std` in the user's language wins over `Std`.
        assert_eq!(utc_display_name(false, some("Koordinierte Weltzeit"), some("Co-ordinated Universal Time")), "(UTC) Koordinierte Weltzeit");
        // Without it `Std` is used, as it is when no language file is installed.
        assert_eq!(utc_display_name(false, None, some("Co-ordinated Universal Time")), "(UTC) Co-ordinated Universal Time");
        // Nothing, "GMT" and "UTC" give the fixed name again.
        for std in [None, some(""), some("GMT"), some("UTC")] {
            assert_eq!(utc_display_name(false, None, std), "(UTC) Coordinated Universal Time");
        }
        assert_eq!(utc_display_name(false, some("GMT"), some("Co-ordinated Universal Time")), "(UTC) Coordinated Universal Time");
    }

    #[test]
    fn system_utc_zone_is_listed_under_its_dotnet_name() {
        let zones = system_time_zones().expect("the time zone key can be read");
        let utc: Vec<_> = zones.iter().filter(|z| z.id == "UTC").collect();
        assert_eq!(utc.len(), 1, "UTC is listed once");
        assert_eq!(utc[0].base_utc_offset_minutes, 0);
        assert!(utc[0].display_name.starts_with("(UTC) "), "{}", utc[0].display_name);
        if ui_language_is_english() {
            assert_eq!(utc[0].display_name, "(UTC) Coordinated Universal Time");
        }
    }

    /// A throwaway key under `HKEY_CURRENT_USER\Software`, deleted with everything in it when dropped. Never
    /// ShareX's own key.
    struct TestKey(String);

    impl TestKey {
        fn new(label: &str) -> Self {
            let key = Self(format!(
                r"Software\ShareX-GPUI-Test-{label}-{}",
                std::process::id()
            ));
            key.delete();
            key
        }

        fn set(&self, name: &str, kind: u32, data: &[u8]) {
            let (key, name) = (wide(&self.0), wide(name));
            // SAFETY: the strings are NUL-terminated and `data` is valid for its length. The key is created
            // when it does not exist yet.
            let status = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    kind,
                    data.as_ptr().cast(),
                    data.len() as u32,
                )
            };
            assert_eq!(status, ERROR_SUCCESS, "writing the test value {}", self.0);
        }

        fn set_string(&self, name: &str, kind: u32, text: &str) {
            let data: Vec<u8> = wide(text).iter().flat_map(|c| c.to_le_bytes()).collect();
            self.set(name, kind, &data);
        }

        fn delete(&self) {
            let key = wide(&self.0);
            // SAFETY: the string is NUL-terminated. A key that is not there is not an error here.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            self.delete();
        }
    }

    #[test]
    fn registry_strings_read_like_dotnet_get_value_as_string() {
        let key = TestKey::new("strings");
        key.set_string("Plain", REG_SZ, r"D:\ShareX data");
        key.set_string("Empty", REG_SZ, "");
        key.set_string("Expand", REG_EXPAND_SZ, r"%SystemRoot%\ShareX");
        key.set("Number", REG_DWORD, &1u32.to_le_bytes());
        key.set("Multi", REG_MULTI_SZ, &[b'a', 0, 0, 0, 0, 0]);
        key.set_string("Long", REG_SZ, &"x".repeat(5000));
        let read = |name: &str| registry_string(HKEY_CURRENT_USER, &key.0, name);

        assert_eq!(read("Plain").as_deref(), Some(r"D:\ShareX data"));
        assert_eq!(read("Empty").as_deref(), Some(""));
        let system_root = std::env::var("SystemRoot").unwrap();
        assert_eq!(read("Expand"), Some(format!(r"{system_root}\ShareX")));
        assert_eq!(read("Long").map(|s| s.len()), Some(5000));
        // Not a string: `GetValue(name) as string` is null.
        assert_eq!(read("Number"), None);
        assert_eq!(read("Multi"), None);
        assert_eq!(read("Missing"), None);
        assert_eq!(
            registry_string(HKEY_CURRENT_USER, &format!(r"{}\NoSuchKey", key.0), "Plain"),
            None
        );
    }

    #[test]
    fn only_the_terminating_nul_is_removed() {
        let key = TestKey::new("nul");
        let data: Vec<u8> = "ab\0cd\0"
            .encode_utf16()
            .flat_map(|c| c.to_le_bytes())
            .collect();
        key.set("Embedded", REG_SZ, &data);
        assert_eq!(
            registry_string(HKEY_CURRENT_USER, &key.0, "Embedded").as_deref(),
            Some("ab\0cd")
        );
        key.set_string("Terminated", REG_SZ, "abc");
        key.set("Unterminated", REG_SZ, &[b'a', 0, b'b', 0]);
        let read = |name: &str| registry_string(HKEY_CURRENT_USER, &key.0, name);
        assert_eq!(read("Terminated").as_deref(), Some("abc"));
        assert_eq!(read("Unterminated").as_deref(), Some("ab"));
    }

    #[test]
    fn registry_values_are_read_by_their_type() {
        let key = TestKey::new("values");
        key.set_string("Text", REG_SZ, "True");
        key.set("Dword", REG_DWORD, &7u32.to_le_bytes());
        key.set("Qword", REG_QWORD, &0u64.to_le_bytes());
        key.set("Binary", REG_BINARY, &[1, 0, 0, 0]);
        let read = |name: &str| registry_value(HKEY_CURRENT_USER, &key.0, name);
        assert_eq!(read("Text"), Some(RegistryValue::String("True".into())));
        assert_eq!(read("Dword"), Some(RegistryValue::Dword(7)));
        assert_eq!(read("Qword"), Some(RegistryValue::Qword(0)));
        assert_eq!(read("Binary"), Some(RegistryValue::Other));
        assert_eq!(read("Missing"), None);
    }

    #[test]
    fn a_user_boolean_policy_is_read_when_the_machine_has_none() {
        // The machine key is `HKEY_LOCAL_MACHINE\Software\ShareX-GPUI-Test-...`, which a test never creates.
        let key = TestKey::new("boolean");
        key.set("DisableUpdateCheck", REG_DWORD, &1u32.to_le_bytes());
        key.set_string("Text", REG_SZ, "true");
        key.set_string("NotBool", REG_SZ, "1");
        assert!(system_option_boolean(&key.0, "DisableUpdateCheck"));
        assert!(system_option_boolean(&key.0, "Text"));
        assert!(!system_option_boolean(&key.0, "NotBool"));
        assert!(!system_option_boolean(&key.0, "Missing"));
    }

    #[test]
    fn the_user_key_is_read_when_the_machine_has_no_string() {
        // `HKEY_LOCAL_MACHINE` has no such key, so the value comes from `HKEY_CURRENT_USER`.
        let key = TestKey::new("fallback");
        key.set_string("PersonalPath", REG_SZ, r"E:\Team\ShareX");
        assert_eq!(
            system_option_string(&key.0, "PersonalPath").as_deref(),
            Some(r"E:\Team\ShareX")
        );
        assert_eq!(system_option_string(&key.0, "Other"), None);
    }
}
