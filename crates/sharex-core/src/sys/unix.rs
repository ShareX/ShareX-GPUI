//! Unix file permissions: files and directories that hold secrets are accessible by their owner only. And the
//! user's regional formats from the POSIX locale of the environment (`newlocale`, `nl_langinfo_l`).

use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;

/// The mode of a file only its owner may read and write.
const OWNER_ONLY: u32 = 0o600;
/// The mode of a directory only its owner may read, write, and traverse.
const OWNER_ONLY_DIR: u32 = 0o700;

/// Restricts `path` to owner-only read/write permissions (`0600`).
pub fn set_owner_only_permissions(path: &Path) -> std::io::Result<()> {
    std::fs::set_permissions(path, Permissions::from_mode(OWNER_ONLY))
}

/// Restricts the existing directory `dir` to its owner (`0700`).
pub fn set_owner_only_dir_permissions(dir: &Path) -> std::io::Result<()> {
    std::fs::set_permissions(dir, Permissions::from_mode(OWNER_ONLY_DIR))
}

/// Creates `dir` and any missing parent directories with owner-only permissions (`0700`).
pub fn create_dir_all_owner_only(dir: &Path) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(OWNER_ONLY_DIR).create(dir)
}

/// Creates a brand-new writable file at `path` with owner-only permissions (`0600`), failing if `path` already exists
/// and never following symlinks.
pub fn create_owner_only_file(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).mode(OWNER_ONLY).open(path)?;
    file.set_permissions(Permissions::from_mode(OWNER_ONLY))?;
    Ok(file)
}

/// Writes `bytes` to `path` as a fresh `0600` inode, unlinking any stale file or symlink at `path` first and syncing
/// before returning so the secret is never written into a world-readable inode or through a symlink.
pub fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut file = create_owner_only_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Opens or creates `path` for appending with owner-only permissions (`0600`), refusing symlinks.
pub fn open_append_owner_only(path: &Path) -> std::io::Result<File> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to open symlinked file",
        ));
    }
    let file = OpenOptions::new().create(true).append(true).mode(OWNER_ONLY).open(path)?;
    file.set_permissions(Permissions::from_mode(OWNER_ONLY))?;
    Ok(file)
}

// --- Regional formats (#310, #371) ---
//
// .NET takes `CurrentCulture` from the environment's locale on Linux and macOS, so these read the POSIX locale the
// environment names (`LC_ALL`, then `LC_NUMERIC` or `LC_TIME`, then `LANG`) with `newlocale` and `nl_langinfo_l`.
// They never call `setlocale`, which would change how every thread of the process formats and parses numbers.

use super::LocaleItem;
use crate::locale::{DATE_FIELDS, Part, TIME_FIELDS, push_text, render_picture};
use std::ffi::{CStr, CString, c_int};

unsafe extern "C" {
    // POSIX.1-2008, in glibc, musl and macOS's libc; the `libc` crate declares it only for some other systems.
    fn nl_langinfo_l(item: libc::nl_item, locale: libc::locale_t) -> *const libc::c_char;
}

/// A POSIX locale object for some categories, freed when it is dropped.
pub(crate) struct Locale(libc::locale_t);

impl Locale {
    /// `newlocale` for the `categories` (`LC_NUMERIC_MASK`, `LC_TIME_MASK`) of the locale `name`, `None` when the
    /// system does not have it.
    pub(crate) fn from_name(categories: c_int, name: &str) -> Option<Self> {
        let name = CString::new(name).ok()?;
        // SAFETY: the name is NUL-terminated; with a null base `newlocale` makes a new object, which `drop` frees.
        let locale = unsafe { libc::newlocale(categories | libc::LC_CTYPE_MASK, name.as_ptr(), std::ptr::null_mut()) };
        if locale.is_null() { None } else { Some(Self(locale)) }
    }

    /// `nl_langinfo_l`: the item as text, `None` when it is empty or not UTF-8.
    pub(crate) fn text(&self, item: libc::nl_item) -> Option<String> {
        let raw = self.raw(item);
        if raw.is_null() {
            return None;
        }
        // SAFETY: `nl_langinfo_l` returns a NUL-terminated string that lives as long as the locale object, and it is
        // copied out before that ends.
        let text = unsafe { CStr::from_ptr(raw) }.to_str().ok()?;
        (!text.is_empty()).then(|| text.to_string())
    }

    fn raw(&self, item: libc::nl_item) -> *const libc::c_char {
        // SAFETY: the locale object is valid until `drop`; an item the system does not know gives an empty string.
        unsafe { nl_langinfo_l(item, self.0) }
    }
}

impl Drop for Locale {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the non-null object came from `newlocale` and is freed once, here.
            unsafe { libc::freelocale(self.0) };
        }
    }
}

/// The locale the environment names for a category, as `newlocale(…, "")` reads it: `LC_ALL`, then the category's
/// variable, then `LANG`, skipping empty ones.
fn environment_locale(category: &str) -> String {
    let var = |name: &str| std::env::var(name).ok();
    resolve_locale_name(var("LC_ALL").as_deref(), var(category).as_deref(), var("LANG").as_deref()).to_string()
}

fn resolve_locale_name<'a>(lc_all: Option<&'a str>, category: Option<&'a str>, lang: Option<&'a str>) -> &'a str {
    [lc_all, category, lang].into_iter().flatten().find(|v| !v.is_empty()).unwrap_or_default()
}

/// Whether a locale name is POSIX's own locale, which has no regional format: the caller's invariant one is used.
fn is_posix_locale(name: &str) -> bool {
    name.is_empty() || name == "C" || name == "POSIX" || name.starts_with("C.") || name.starts_with("C@")
}

/// The `strftime` formats a locale's date and time formats can refer to (`%x`, `%X`, `%r`).
struct PosixFormats {
    date: String,
    time: String,
    time_ampm: String,
}

/// Converts a POSIX `strftime` format (`D_FMT`, `T_FMT`) to a .NET/Win32 picture with only the `fields` letters
/// ([`DATE_FIELDS`] or [`TIME_FIELDS`]). Conversions that have no field (the time zone, week numbers) are left out.
fn strftime_picture(format: &str, formats: &PosixFormats, fields: &[char]) -> String {
    let mut parts = Vec::new();
    convert_strftime(format, formats, fields, 0, &mut parts);
    render_picture(&parts).trim().to_string()
}

fn convert_strftime(format: &str, formats: &PosixFormats, fields: &[char], depth: u8, parts: &mut Vec<Part>) {
    // `%x`, `%X` and `%r` refer to other formats; a locale that loops is cut off.
    if depth > 3 {
        return;
    }
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            push_text(parts, c.encode_utf8(&mut [0; 4]));
            continue;
        }
        // GNU flags (`-` and `_` drop the zero padding) and a field width, then POSIX's `E` and `O` modifiers
        // (alternative era and digits), which keep the field.
        let mut unpadded = false;
        while let Some(&flag) = chars.peek() {
            match flag {
                '-' | '_' => unpadded = true,
                '0' | '^' | '#' => {}
                _ => break,
            }
            chars.next();
        }
        while chars.next_if(char::is_ascii_digit).is_some() {}
        chars.next_if(|c| matches!(c, 'E' | 'O'));
        let Some(conversion) = chars.next() else {
            push_text(parts, "%");
            break;
        };
        let padded = if unpadded { 1 } else { 2 };
        let mut field = |letter: char, n: usize| {
            if fields.contains(&letter) {
                parts.push(Part::Field(letter, n));
            }
        };
        match conversion {
            'd' => field('d', padded),
            'e' => field('d', 1),
            'a' => field('d', 3),
            'A' => field('d', 4),
            'm' => field('M', padded),
            'b' | 'h' => field('M', 3),
            'B' => field('M', 4),
            'y' | 'g' => field('y', 2),
            'Y' | 'G' => field('y', 4),
            'H' => field('H', padded),
            'k' => field('H', 1),
            'I' => field('h', padded),
            'l' => field('h', 1),
            'M' => field('m', padded),
            'S' => field('s', padded),
            'p' | 'P' => field('t', 2),
            'D' if fields.contains(&'d') => convert_strftime("%m/%d/%y", formats, fields, depth + 1, parts),
            'F' if fields.contains(&'d') => convert_strftime("%Y-%m-%d", formats, fields, depth + 1, parts),
            'T' if fields.contains(&'H') => convert_strftime("%H:%M:%S", formats, fields, depth + 1, parts),
            'R' if fields.contains(&'H') => convert_strftime("%H:%M", formats, fields, depth + 1, parts),
            'r' if fields.contains(&'h') => {
                let ampm = if formats.time_ampm.is_empty() { "%I:%M:%S %p" } else { &formats.time_ampm };
                convert_strftime(ampm, formats, fields, depth + 1, parts);
            }
            'x' if fields.contains(&'d') => convert_strftime(&formats.date, formats, fields, depth + 1, parts),
            'X' if fields.contains(&'H') => convert_strftime(&formats.time, formats, fields, depth + 1, parts),
            'n' | 't' => push_text(parts, " "),
            '%' => push_text(parts, "%"),
            _ => {}
        }
    }
}

/// `DAY_1` is Sunday.
const DAYS: [libc::nl_item; 7] =
    [libc::DAY_1, libc::DAY_2, libc::DAY_3, libc::DAY_4, libc::DAY_5, libc::DAY_6, libc::DAY_7];
const ABBREVIATED_DAYS: [libc::nl_item; 7] =
    [libc::ABDAY_1, libc::ABDAY_2, libc::ABDAY_3, libc::ABDAY_4, libc::ABDAY_5, libc::ABDAY_6, libc::ABDAY_7];
const MONTHS: [libc::nl_item; 12] = [
    libc::MON_1,
    libc::MON_2,
    libc::MON_3,
    libc::MON_4,
    libc::MON_5,
    libc::MON_6,
    libc::MON_7,
    libc::MON_8,
    libc::MON_9,
    libc::MON_10,
    libc::MON_11,
    libc::MON_12,
];
const ABBREVIATED_MONTHS: [libc::nl_item; 12] = [
    libc::ABMON_1,
    libc::ABMON_2,
    libc::ABMON_3,
    libc::ABMON_4,
    libc::ABMON_5,
    libc::ABMON_6,
    libc::ABMON_7,
    libc::ABMON_8,
    libc::ABMON_9,
    libc::ABMON_10,
    libc::ABMON_11,
    libc::ABMON_12,
];

/// The regional formats of the environment's locale, read once per run as .NET reads `CurrentCulture`.
#[derive(Debug, Default, PartialEq)]
struct LocaleData {
    decimal: Option<String>,
    group: Option<String>,
    short_date: Option<String>,
    long_time: Option<String>,
    am: Option<String>,
    pm: Option<String>,
    days: [Option<String>; 7],
    abbreviated_days: [Option<String>; 7],
    months: [Option<String>; 12],
    abbreviated_months: [Option<String>; 12],
    first_day: Option<chrono::Weekday>,
}

impl LocaleData {
    /// Reads the formats of the locales named for numbers and for dates and times. A POSIX (`C`) or missing locale
    /// gives no formats for its categories.
    fn load(numeric_name: &str, time_name: &str) -> Self {
        let open = |categories: c_int, name: &str| {
            if is_posix_locale(name) { None } else { Locale::from_name(categories, name) }
        };
        if numeric_name == time_name {
            let both = open(libc::LC_NUMERIC_MASK | libc::LC_TIME_MASK, numeric_name);
            Self::read(both.as_ref(), both.as_ref(), time_name)
        } else {
            let numeric = open(libc::LC_NUMERIC_MASK, numeric_name);
            let time = open(libc::LC_TIME_MASK, time_name);
            Self::read(numeric.as_ref(), time.as_ref(), time_name)
        }
    }

    fn read(numeric: Option<&Locale>, time: Option<&Locale>, time_name: &str) -> Self {
        let mut data = Self::default();
        if let Some(locale) = numeric {
            data.decimal = locale.text(libc::RADIXCHAR);
            // Empty where the locale does not group digits; `locale::group_separator` then picks one.
            data.group = locale.text(libc::THOUSEP);
        }
        if let Some(locale) = time {
            let formats = PosixFormats {
                date: locale.text(libc::D_FMT).unwrap_or_default(),
                time: locale.text(libc::T_FMT).unwrap_or_default(),
                time_ampm: locale.text(libc::T_FMT_AMPM).unwrap_or_default(),
            };
            let non_empty = |p: String| (!p.is_empty()).then_some(p);
            data.short_date = non_empty(strftime_picture(&formats.date, &formats, DATE_FIELDS));
            data.long_time = non_empty(strftime_picture(&formats.time, &formats, TIME_FIELDS));
            data.am = locale.text(libc::AM_STR);
            data.pm = locale.text(libc::PM_STR);
            // The index starts on Monday, the POSIX items on Sunday.
            data.days = std::array::from_fn(|i| locale.text(DAYS[(i + 1) % 7]));
            data.abbreviated_days = std::array::from_fn(|i| locale.text(ABBREVIATED_DAYS[(i + 1) % 7]));
            data.months = std::array::from_fn(|i| locale.text(MONTHS[i]));
            data.abbreviated_months = std::array::from_fn(|i| locale.text(ABBREVIATED_MONTHS[i]));
            data.first_day = first_weekday(locale).or_else(|| territory_first_day(time_name));
        }
        data
    }

    fn get(&self, item: LocaleItem) -> Option<String> {
        match item {
            LocaleItem::DecimalSeparator => self.decimal.clone(),
            LocaleItem::GroupSeparator => self.group.clone(),
            LocaleItem::ShortDatePattern => self.short_date.clone(),
            LocaleItem::LongDatePattern => None,
            LocaleItem::LongTimePattern => self.long_time.clone(),
            LocaleItem::AmDesignator => self.am.clone(),
            LocaleItem::PmDesignator => self.pm.clone(),
            LocaleItem::DayName(i) => self.days.get(i as usize).cloned().flatten(),
            LocaleItem::AbbreviatedDayName(i) => self.abbreviated_days.get(i as usize).cloned().flatten(),
            LocaleItem::MonthName(i) => self.months.get(i as usize).cloned().flatten(),
            LocaleItem::AbbreviatedMonthName(i) => self.abbreviated_months.get(i as usize).cloned().flatten(),
        }
    }
}

/// glibc's first day of the week (`first_weekday` in the locale's `LC_TIME`), which POSIX does not have.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn first_weekday(locale: &Locale) -> Option<chrono::Weekday> {
    // `_NL_ITEM (LC_TIME, …)` for `_NL_TIME_WEEK_1STDAY` and `_NL_TIME_FIRST_WEEKDAY`, which the `libc` crate does
    // not name.
    const WEEK_1STDAY: libc::nl_item = (libc::LC_TIME << 16) | 0x66;
    const FIRST_WEEKDAY: libc::nl_item = (libc::LC_TIME << 16) | 0x68;
    let first = locale.raw(FIRST_WEEKDAY);
    if first.is_null() {
        return None;
    }
    // SAFETY: the item is a NUL-terminated string, so its first byte can be read; it is empty when glibc does not
    // know the item.
    let first = unsafe { *first } as u8;
    if !(1..=7).contains(&first) {
        return None;
    }
    // `first_weekday` counts in the `day` list, which starts on the date `week_1stday` holds as a number: 19971130
    // (a Sunday) in most locales, 19971201 (a Monday) in some.
    let list_starts_monday = locale.raw(WEEK_1STDAY) as usize as u32 == 19971201;
    let start = if list_starts_monday { 0 } else { 6 };
    chrono::Weekday::try_from((start + first - 1) % 7).ok()
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn first_weekday(_locale: &Locale) -> Option<chrono::Weekday> {
    None
}

/// The first day of the week of the locale name's territory (`en_US.UTF-8` is `US`), from the Unicode CLDR's week
/// data, for systems whose locales do not say (macOS, musl). `None` without a territory.
fn territory_first_day(name: &str) -> Option<chrono::Weekday> {
    const SUNDAY: &[&str] = &[
        "AG", "AS", "BD", "BR", "BS", "BT", "BW", "BZ", "CA", "CN", "CO", "DM", "DO", "ET", "GT", "GU", "HK", "HN",
        "ID", "IL", "IN", "JM", "JP", "KE", "KH", "KR", "LA", "MH", "MM", "MO", "MT", "MX", "MZ", "NI", "NP", "PA",
        "PE", "PH", "PK", "PR", "PT", "PY", "SA", "SG", "SV", "TH", "TT", "TW", "UM", "US", "VE", "VI", "WS", "YE",
        "ZA", "ZW",
    ];
    const SATURDAY: &[&str] =
        &["AE", "AF", "BH", "DJ", "DZ", "EG", "IQ", "IR", "JO", "KW", "LY", "OM", "QA", "SD", "SY"];
    let base = name.split(['.', '@']).next().unwrap_or_default();
    let territory = base.split_once('_')?.1;
    Some(if SUNDAY.contains(&territory) {
        chrono::Weekday::Sun
    } else if SATURDAY.contains(&territory) {
        chrono::Weekday::Sat
    } else if territory == "MV" {
        chrono::Weekday::Fri
    } else {
        chrono::Weekday::Mon
    })
}

fn locale_data() -> &'static LocaleData {
    static DATA: std::sync::OnceLock<LocaleData> = std::sync::OnceLock::new();
    DATA.get_or_init(|| LocaleData::load(&environment_locale("LC_NUMERIC"), &environment_locale("LC_TIME")))
}

/// The environment locale's `item`, `None` for POSIX's `C` locale and items POSIX locales do not have.
pub(super) fn locale_info(item: LocaleItem) -> Option<String> {
    locale_data().get(item)
}

/// The `item` of a language's own locale, which macOS has for every language and Linux only when it is installed.
pub(super) fn language_info(language: &str, item: LocaleItem) -> Option<String> {
    type Read = Vec<(String, LocaleData)>;
    static DATA: std::sync::Mutex<Read> = std::sync::Mutex::new(Vec::new());
    let mut read = DATA.lock().unwrap_or_else(|e| e.into_inner());
    let at = read.iter().position(|(name, _)| name == language).unwrap_or_else(|| {
        read.push((language.to_string(), LocaleData::load("C", &language_locale(language))));
        read.len() - 1
    });
    read[at].1.get(item)
}

/// The POSIX locale of a language in its main territory: `de_DE.UTF-8` for `de`, `es_MX.UTF-8` for `es-MX`.
fn language_locale(language: &str) -> String {
    let (language, territory) = language.split_once('-').unwrap_or((language, ""));
    let territory = match (language, territory) {
        ("cs", "") => "CZ",
        ("da", "") => "DK",
        ("en", "") => "US",
        ("hi", "") => "IN",
        ("sv", "") => "SE",
        ("uk", "") => "UA",
        (_, "") => &language.to_ascii_uppercase(),
        (_, territory) => territory,
    };
    format!("{language}_{territory}.UTF-8")
}

/// The language of the environment's locale for dates, `None` for POSIX's `C`.
pub(super) fn region_language() -> Option<String> {
    let name = environment_locale("LC_TIME");
    (!is_posix_locale(&name)).then(|| name.split(['_', '.', '@']).next().unwrap_or_default().to_string())
}

/// The environment locale's first day of the week: glibc's, else the territory's.
pub(super) fn first_day_of_week() -> Option<chrono::Weekday> {
    locale_data().first_day
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt as _;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn write_owner_only_replaces_stale_wide_file_and_unlinks_symlinks() {
        let dir = sharex_test_support::temp_path("unix-perm");
        create_dir_all_owner_only(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);

        let path = dir.join("secret.json.temp");
        std::fs::write(&path, "stale").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let old_ino = std::fs::metadata(&path).unwrap().ino();
        // A second link keeps the old inode alive: once it is freed, the file system may hand its number straight back
        // to the new file (ext4 does), and comparing numbers would prove nothing.
        let old_link = dir.join("old-link");
        std::fs::hard_link(&path, &old_link).unwrap();

        write_owner_only(&path, b"fresh-secret").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_ne!(meta.ino(), old_ino, "must allocate a fresh 0600 inode");
        assert_eq!(std::fs::read(&path).unwrap(), b"fresh-secret");
        assert_eq!(std::fs::read(&old_link).unwrap(), b"stale", "the old file must not be written in place");
        std::fs::remove_file(&old_link).unwrap();

        // A symlink at `path` must be unlinked, never followed to overwrite `victim`.
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "keep-me").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        write_owner_only(&path, b"new-secret").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");
        assert!(!std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(mode(&path), 0o600);

        let log_path = dir.join("log.txt");
        std::fs::write(&log_path, "first\n").unwrap();
        std::fs::set_permissions(&log_path, Permissions::from_mode(0o644)).unwrap();
        let mut f = open_append_owner_only(&log_path).unwrap();
        f.write_all(b"second\n").unwrap();
        drop(f);
        assert_eq!(mode(&log_path), 0o600);
        assert_eq!(std::fs::read_to_string(&log_path).unwrap(), "first\nsecond\n");

        let link_log = dir.join("link-log.txt");
        std::os::unix::fs::symlink(&victim, &link_log).unwrap();
        assert!(open_append_owner_only(&link_log).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-me");

        // Transfer exports, staged imports, pre-import backups, and DebugLog files all land with 0600/0700.
        let sxb = dir.join("export.sxb");
        crate::settings::transfer::write_archive(&sxb, &[("UploadersConfig.json", b"{}")]).unwrap();
        assert_eq!(mode(&sxb), 0o600);

        let uploaders = dir.join("UploadersConfig.json");
        write_owner_only(&uploaders, b"{\"old\":true}").unwrap();
        let before_import = crate::settings::transfer::backup_files(&dir.join("Backup"), "Before-import", &[&uploaders])
            .unwrap()
            .unwrap();
        assert_eq!(mode(&before_import), 0o700);
        assert_eq!(mode(&before_import.join("UploadersConfig.json")), 0o600);

        let staged = crate::settings::transfer::stage_files(&[(uploaders.clone(), "{\"new\":true}".into())]).unwrap();
        crate::settings::transfer::commit_staged(&staged).unwrap();
        assert_eq!(mode(&uploaders), 0o600);

        let dbg_file = dir.join("Logs").join("ShareX-Log-2026-12.txt");
        let mut dbg = crate::debug_log::DebugLog::new();
        dbg.set_file(&dbg_file).unwrap();
        assert_eq!(mode(&dbg_file), 0o600);
    }
}

#[cfg(test)]
mod locale_tests {
    use super::*;
    use chrono::Weekday;

    /// The `D_FMT`, `T_FMT` and `T_FMT_AMPM` of glibc's locales, so the conversions are tested without them installed.
    fn glibc(date: &str, time: &str) -> PosixFormats {
        PosixFormats { date: date.into(), time: time.into(), time_ampm: "%I:%M:%S %p".into() }
    }

    fn date_picture(formats: &PosixFormats) -> String {
        strftime_picture(&formats.date, formats, DATE_FIELDS)
    }

    fn time_picture(formats: &PosixFormats) -> String {
        strftime_picture(&formats.time, formats, TIME_FIELDS)
    }

    #[test]
    fn glibc_date_and_time_formats_become_pictures() {
        let cases = [
            ("en_US", glibc("%m/%d/%Y", "%r"), "MM/dd/yyyy", "hh:mm:ss tt"),
            ("en_GB", glibc("%d/%m/%y", "%T"), "dd/MM/yy", "HH:mm:ss"),
            ("de_DE", glibc("%d.%m.%Y", "%T"), "dd.MM.yyyy", "HH:mm:ss"),
            ("fr_FR", glibc("%d/%m/%Y", "%T"), "dd/MM/yyyy", "HH:mm:ss"),
            ("ja_JP", glibc("%Y年%m月%d日", "%H時%M分%S秒"), "yyyy年MM月dd日", "HH時mm分ss秒"),
            ("da_DK", glibc("%d.%m.%Y", "%T"), "dd.MM.yyyy", "HH:mm:ss"),
            ("C", glibc("%m/%d/%y", "%H:%M:%S"), "MM/dd/yy", "HH:mm:ss"),
        ];
        for (name, formats, date, time) in cases {
            assert_eq!(date_picture(&formats), date, "{name}");
            assert_eq!(time_picture(&formats), time, "{name}");
            assert!(!crate::locale::without_seconds(&time_picture(&formats)).contains('s'), "{name}");
        }
    }

    #[test]
    fn strftime_flags_modifiers_and_composites_convert() {
        let formats = glibc("%Ey/%Om/%Od", "%X");
        let picture = |format: &str, fields| strftime_picture(format, &formats, fields);
        // POSIX's alternative era and digits keep the field.
        assert_eq!(picture("%Ey %EY %Od %Om", DATE_FIELDS), "yy yyyy dd MM");
        // GNU's `-` and `_` drop the padding; `%e` is the day without it.
        assert_eq!(picture("%-d.%-m.%Y", DATE_FIELDS), "d.M.yyyy");
        assert_eq!(picture("%_d %e %B %Y", DATE_FIELDS), "d d MMMM yyyy");
        assert_eq!(picture("%a %A %b %h %B", DATE_FIELDS), "ddd dddd MMM MMM MMMM");
        assert_eq!(picture("%D", DATE_FIELDS), "MM/dd/yy");
        assert_eq!(picture("%F", DATE_FIELDS), "yyyy-MM-dd");
        assert_eq!(picture("%x", DATE_FIELDS), "yy/MM/dd");
        assert_eq!(picture("%-I:%M %p", TIME_FIELDS), "h:mm tt");
        assert_eq!(picture("%l:%M %P", TIME_FIELDS), "h:mm tt");
        assert_eq!(picture("%k.%M", TIME_FIELDS), "H.mm");
        assert_eq!(picture("%R", TIME_FIELDS), "HH:mm");
        // Letters in the text are quoted; time zones and week numbers have no field and are left out.
        assert_eq!(picture("%d de %B de %Y", DATE_FIELDS), "dd 'de' MMMM 'de' yyyy");
        assert_eq!(picture("%d.%m.%Y %Z", DATE_FIELDS), "dd.MM.yyyy");
        assert_eq!(picture("%V %d", DATE_FIELDS), "dd");
        assert_eq!(picture("100%% %d%", DATE_FIELDS), "100% dd%");
        // Time conversions are left out of a date picture.
        assert_eq!(picture("%a %d %b %Y %r %Z", DATE_FIELDS), "ddd dd MMM yyyy");
    }

    #[test]
    fn formats_that_refer_to_themselves_end() {
        let formats = glibc("%x", "%X");
        assert_eq!(date_picture(&formats), "");
        assert_eq!(time_picture(&formats), "");
    }

    #[test]
    fn posix_locale_names_have_no_regional_format() {
        for name in ["", "C", "POSIX", "C.UTF-8", "C.utf8", "C@euro"] {
            assert!(is_posix_locale(name), "{name}");
            assert_eq!(LocaleData::load(name, name), LocaleData::default(), "{name}");
        }
        assert!(!is_posix_locale("en_US.UTF-8"));
        assert!(!is_posix_locale("ca_ES"));
        // A locale the system does not have gives no formats either, instead of failing.
        assert_eq!(LocaleData::load("xx_INVALID.UTF-8", "zz_NOPE"), LocaleData::default());
    }

    #[test]
    fn the_c_locale_is_read_without_setlocale() {
        let locale = Locale::from_name(libc::LC_NUMERIC_MASK | libc::LC_TIME_MASK, "C").expect("C is always there");
        assert_eq!(locale.text(libc::RADIXCHAR).as_deref(), Some("."));
        assert_eq!(locale.text(libc::THOUSEP), None, "C does not group digits");
        assert_eq!(locale.text(libc::D_FMT).as_deref(), Some("%m/%d/%y"));
        assert_eq!(locale.text(libc::DAY_1).as_deref(), Some("Sunday"));
        assert_eq!(locale.text(libc::ABMON_12).as_deref(), Some("Dec"));
        assert!(Locale::from_name(libc::LC_TIME_MASK, "xx_INVALID.UTF-8").is_none());
        assert!(Locale::from_name(libc::LC_TIME_MASK, "bad\0name").is_none());
    }

    #[test]
    fn locales_are_read_from_many_threads_at_once() {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..200 {
                        let locale = Locale::from_name(libc::LC_NUMERIC_MASK | libc::LC_TIME_MASK, "C").unwrap();
                        assert_eq!(locale.text(libc::RADIXCHAR).as_deref(), Some("."));
                        assert_eq!(locale.text(libc::MON_1).as_deref(), Some("January"));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn an_installed_us_locale_is_read() {
        let Some(name) = ["en_US.UTF-8", "en_US.utf8"].into_iter().find(|n| Locale::from_name(libc::LC_ALL_MASK, n).is_some())
        else {
            return;
        };
        let data = LocaleData::load(name, name);
        assert_eq!(data.decimal.as_deref(), Some("."));
        assert_eq!(data.group.as_deref(), Some(","));
        assert_eq!(data.short_date.as_deref(), Some("MM/dd/yyyy"));
        // macOS's libc has a 24-hour `T_FMT` for en_US; glibc's is 12-hour.
        let long_time = if cfg!(target_os = "macos") { "HH:mm:ss" } else { "hh:mm:ss tt" };
        assert_eq!(data.long_time.as_deref(), Some(long_time));
        assert_eq!(data.am.as_deref(), Some("AM"));
        assert_eq!(data.get(LocaleItem::DayName(0)).as_deref(), Some("Monday"));
        assert_eq!(data.get(LocaleItem::AbbreviatedDayName(6)).as_deref(), Some("Sun"));
        assert_eq!(data.get(LocaleItem::MonthName(11)).as_deref(), Some("December"));
        assert_eq!(data.get(LocaleItem::LongDatePattern), None);
        assert_eq!(data.first_day, Some(Weekday::Sun));
        // Numbers in C and dates in the US: each category follows its own variable.
        let mixed = LocaleData::load("C", name);
        assert_eq!(mixed.decimal, None);
        assert_eq!(mixed.short_date.as_deref(), Some("MM/dd/yyyy"));
    }

    #[test]
    fn a_language_has_the_locale_of_its_main_territory() {
        for (language, locale) in [("de", "de_DE.UTF-8"), ("en", "en_US.UTF-8"), ("cs", "cs_CZ.UTF-8"), ("es-MX", "es_MX.UTF-8"), ("zh-TW", "zh_TW.UTF-8")] {
            assert_eq!(language_locale(language), locale);
        }
        // Read once, and the same the second time, installed or not.
        assert_eq!(language_info("de", LocaleItem::DayName(3)), language_info("de", LocaleItem::DayName(3)));
        // macOS has them all.
        #[cfg(target_os = "macos")]
        assert_eq!(language_info("de", LocaleItem::DayName(3)).as_deref(), Some("Donnerstag"));
    }

    #[test]
    fn the_territory_gives_the_first_day_where_the_locale_does_not() {
        assert_eq!(territory_first_day("en_US.UTF-8"), Some(Weekday::Sun));
        assert_eq!(territory_first_day("ja_JP"), Some(Weekday::Sun));
        assert_eq!(territory_first_day("de_DE.UTF-8@euro"), Some(Weekday::Mon));
        assert_eq!(territory_first_day("en_GB"), Some(Weekday::Mon));
        assert_eq!(territory_first_day("ar_EG.UTF-8"), Some(Weekday::Sat));
        assert_eq!(territory_first_day("dv_MV"), Some(Weekday::Fri));
        assert_eq!(territory_first_day("C.UTF-8"), None);
        assert_eq!(territory_first_day("fr"), None);
    }

    #[test]
    fn environment_locale_follows_posix_order() {
        assert_eq!(resolve_locale_name(Some("fr_FR.UTF-8"), Some("de_DE.UTF-8"), Some("en_US.UTF-8")), "fr_FR.UTF-8");
        assert_eq!(resolve_locale_name(Some(""), Some("de_DE.UTF-8"), Some("en_US.UTF-8")), "de_DE.UTF-8");
        assert_eq!(resolve_locale_name(None, Some(""), Some("da_DK.UTF-8")), "da_DK.UTF-8");
        assert_eq!(resolve_locale_name(None, None, None), "");
    }
}
