//! Export, import and reset of the settings (`SettingManager.Export`, `SettingManager.Import`,
//! `SettingManager.ResetSettings`).
//!
//! A ShareX backup (`.sxb`) is a ZIP archive, written like `ZipManager.Compress` with Deflate, holding the settings
//! files at its root: `ApplicationConfig.json`, `UploadersConfig.json`, `HotkeysConfig.json` and, when History is
//! exported, `History.db`. This port also writes `FileTypeRoutes.json` (the destination instances) beside them.
//! ShareX's import extracts every `.json` entry, so it would put that file into the personal folder, where it does
//! nothing.
//!
//! Everything here works on bytes and paths, with no window and no application state, so it is tested on its own.
//! An import is read and checked completely before anything is written (`read_package`), the files that are about
//! to be replaced are copied into their own folder under `Backup` (`backup_files`), the new files are staged next to
//! their targets (`stage_files`) and only then moved into place (`commit_staged`), with `restore_files` to undo a
//! commit that stops half way.

use super::{ApplicationConfig, HotkeysConfig, SHAREX_VERSION};
use crate::files::with_suffix;
use sharex_l10n::{main as m, tr};
use std::fmt;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

pub const APPLICATION_CONFIG_NAME: &str = "ApplicationConfig.json";
pub const UPLOADERS_CONFIG_NAME: &str = "UploadersConfig.json";
pub const HOTKEYS_CONFIG_NAME: &str = "HotkeysConfig.json";
pub const FILE_TYPE_ROUTES_NAME: &str = "FileTypeRoutes.json";
pub const HISTORY_NAME: &str = "History.db";

/// The file extension of a ShareX backup.
pub const ARCHIVE_EXTENSION: &str = "sxb";

/// `ZipManager.Extract(..., maxUncompressedSize: 1_000_000_000)`: what an archive may unpack to, counted from the
/// sizes its entries declare. It is the one budget of an import: what is inflated comes out of it.
pub const MAX_UNCOMPRESSED_SIZE: u64 = 1_000_000_000;

/// What one settings file in a backup may be. A settings file is a few hundred KB; this leaves room for years of
/// custom uploaders while stopping a small archive that inflates to gigabytes. `History.db` is not read on import,
/// so it is only bound by [`MAX_UNCOMPRESSED_SIZE`].
pub const MAX_SETTINGS_ENTRY_SIZE: u64 = 64 * 1024 * 1024;

/// Why an archive could not be imported. `Display` is the reason shown after "Error while importing backup:", in the
/// language of the app.
#[derive(Debug)]
pub enum TransferError {
    /// Not a ZIP archive, or cut short: the end of the archive (its central directory) cannot be read.
    NotAnArchive(String),
    /// An entry cannot be unpacked: a damaged or incomplete archive.
    Damaged { name: String, reason: String },
    /// The archive unpacks to more than [`MAX_UNCOMPRESSED_SIZE`], or a settings file to more than
    /// [`MAX_SETTINGS_ENTRY_SIZE`], or an entry inflates past the size it declares.
    TooLarge,
    /// Two entries have the same name (ignoring case): which one ShareX would take is not defined.
    DuplicateEntry(String),
    /// An archive from a ShareX that is newer than this one: its files may hold settings this version does not know.
    NewerVersion { name: String, found: String },
    /// A settings file that is not valid ShareX settings JSON.
    InvalidSettings { name: String, reason: String },
    /// None of the settings files of ShareX is in the archive (a history-only backup, or some other ZIP file).
    NoSettings,
    Io(std::io::Error),
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = |key, args: &[&str]| args.iter().enumerate().fold(tr(key).to_string(), |t, (i, a)| t.replace(&format!("{{{i}}}"), a));
        match self {
            Self::NotAnArchive(reason) => f.write_str(&text(m::SettingManager_BackupNotAnArchive, &[reason])),
            Self::Damaged { name, reason } => f.write_str(&text(m::SettingManager_BackupEntryDamaged, &[name, reason])),
            Self::TooLarge => f.write_str(tr(m::SettingManager_BackupTooLarge)),
            Self::DuplicateEntry(name) => f.write_str(&text(m::SettingManager_BackupDuplicateEntry, &[name])),
            Self::NewerVersion { name, found } => f.write_str(&text(m::SettingManager_BackupNewerVersion, &[name, found, SHAREX_VERSION])),
            Self::InvalidSettings { name, reason } => f.write_str(&text(m::SettingManager_BackupInvalidSettings, &[name, reason])),
            Self::NoSettings => {
                let names = format!("{APPLICATION_CONFIG_NAME}, {UPLOADERS_CONFIG_NAME}, {HOTKEYS_CONFIG_NAME}");
                f.write_str(&text(m::SettingManager_BackupNoSettings, &[&names]))
            }
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TransferError {}

impl From<std::io::Error> for TransferError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// The settings files of an archive, checked and read completely. Each is the file's own text, so an import writes
/// exactly what the export (or ShareX) wrote and every field survives, known or not.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportPackage {
    pub application: Option<String>,
    pub uploaders: Option<String>,
    pub hotkeys: Option<String>,
    /// Only written by this port.
    pub routes: Option<String>,
    /// The archive holds `History.db`. An import does not restore it: `SettingManager.Import` only extracts `json`
    /// and `xml` entries.
    pub has_history: bool,
}

impl ImportPackage {
    pub fn has_settings(&self) -> bool {
        self.application.is_some() || self.uploaders.is_some() || self.hotkeys.is_some() || self.routes.is_some()
    }
}

/// Builds the archive: every entry Deflated at the root, like `ZipManager.Compress`.
pub fn build_archive(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, TransferError> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    write_archive_to(&mut buffer, entries)?;
    Ok(buffer.into_inner())
}

/// Writes the archive to `path` through a temp file, so a failed export never leaves a half written backup there.
pub fn write_archive(path: &Path, entries: &[(&str, &[u8])]) -> Result<(), TransferError> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    // A name of our own in the same folder: never a file the user has beside the target.
    let temp = with_suffix(path, &format!(".{}-{:08x}.tmp", std::process::id(), fastrand::u32(..)));
    let result = (|| {
        let mut file = crate::sys::create_owner_only_file(&temp)?;
        write_archive_to(&mut file, entries)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        crate::sys::set_owner_only_permissions(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn write_archive_to<W: Write + Seek>(out: &mut W, entries: &[(&str, &[u8])]) -> Result<(), TransferError> {
    let mut zip = zip::ZipWriter::new(&mut *out);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(false);
    for (name, data) in entries {
        zip.start_file(*name, options).map_err(zip_error)?;
        zip.write_all(data)?;
    }
    zip.finish().map_err(zip_error)?;
    Ok(())
}

fn zip_error(e: zip::result::ZipError) -> TransferError {
    match e {
        zip::result::ZipError::Io(e) => TransferError::Io(e),
        e => TransferError::Io(std::io::Error::other(e.to_string())),
    }
}

/// Reads and checks the archive at `path`.
pub fn read_package_from_path(path: &Path) -> Result<ImportPackage, TransferError> {
    read_package(std::io::BufReader::new(std::fs::File::open(path)?))
}

/// Reads every settings file of the archive (the CRC of each is checked as it is unpacked) and checks it: valid
/// JSON of the right shape, saved by a ShareX this version can read. Nothing is written. An archive that is cut
/// short, damaged, too large, newer or without any settings file is refused as a whole. Entries it does not know,
/// and entries in folders, are ignored, and only the known entries are opened, so an unrelated entry in a method
/// this build cannot read does not matter.
///
/// What is unpacked comes out of one budget ([`MAX_UNCOMPRESSED_SIZE`]): a settings file may use at most
/// [`MAX_SETTINGS_ENTRY_SIZE`] of it and at most the size its header declares, so a header that lies small is a
/// damaged archive, not a zip bomb. `History.db` is noted and never unpacked.
pub fn read_package<R: Read + Seek>(reader: R) -> Result<ImportPackage, TransferError> {
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| TransferError::NotAnArchive(e.to_string()))?;
    let mut total: u64 = 0;
    // (index, known name, declared size) of the entries to read.
    let mut wanted: Vec<(usize, &'static str, u64)> = Vec::new();
    let mut package = ImportPackage::default();
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| TransferError::NotAnArchive(e.to_string()))?;
        total = total.saturating_add(entry.size());
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| TransferError::NotAnArchive(e.to_string()))?;
        let Some(known) = known_name(&name) else { continue };
        if known == HISTORY_NAME {
            if package.has_history {
                return Err(TransferError::DuplicateEntry(known.to_string()));
            }
            package.has_history = true;
        } else if wanted.iter().any(|(_, name, _)| *name == known) {
            return Err(TransferError::DuplicateEntry(known.to_string()));
        } else {
            wanted.push((i, known, entry.size()));
        }
    }
    if total > MAX_UNCOMPRESSED_SIZE {
        return Err(TransferError::TooLarge);
    }
    let mut budget = MAX_UNCOMPRESSED_SIZE;
    for (index, known, declared) in wanted {
        if declared > MAX_SETTINGS_ENTRY_SIZE.min(budget) {
            return Err(TransferError::TooLarge);
        }
        let mut entry = archive.by_index(index).map_err(|e| TransferError::Damaged { name: known.to_string(), reason: e.to_string() })?;
        let text = read_entry_text(&mut entry, known, declared)?;
        budget -= declared;
        let slot = match known {
            APPLICATION_CONFIG_NAME => &mut package.application,
            UPLOADERS_CONFIG_NAME => &mut package.uploaders,
            HOTKEYS_CONFIG_NAME => &mut package.hotkeys,
            _ => &mut package.routes,
        };
        *slot = Some(text);
    }
    if !package.has_settings() {
        return Err(TransferError::NoSettings);
    }
    check_package(&package)?;
    Ok(package)
}

/// The bytes of one root level entry (such as `History.db`, which an import does not read), up to
/// [`MAX_UNCOMPRESSED_SIZE`] and the size its header declares; `None` when the archive has no such entry.
pub fn read_entry_bytes(path: &Path, name: &str) -> Result<Option<Vec<u8>>, TransferError> {
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?)).map_err(|e| TransferError::NotAnArchive(e.to_string()))?;
    let Some(index) = (0..archive.len()).find(|&i| archive.name_for_index(i).is_some_and(|n| n.is_ok_and(|n| n == name))) else { return Ok(None) };
    let mut entry = archive.by_index(index).map_err(|e| TransferError::Damaged { name: name.to_string(), reason: e.to_string() })?;
    let declared = entry.size();
    if declared > MAX_UNCOMPRESSED_SIZE {
        return Err(TransferError::TooLarge);
    }
    let mut bytes = Vec::new();
    (&mut entry).take(declared + 1).read_to_end(&mut bytes).map_err(|e| TransferError::Damaged { name: name.to_string(), reason: e.to_string() })?;
    if bytes.len() as u64 > declared {
        return Err(TransferError::Damaged { name: name.to_string(), reason: tr(m::SettingManager_BackupEntryLargerThanDeclared).into() });
    }
    Ok(Some(bytes))
}

/// A plain root level file name (no folder, no `..`) of the files an archive may hold, in the spelling of the first
/// match (Windows file names do not differ in case).
fn known_name(name: &str) -> Option<&'static str> {
    if name.contains(['/', '\\']) || name.contains("..") {
        return None;
    }
    [APPLICATION_CONFIG_NAME, UPLOADERS_CONFIG_NAME, HOTKEYS_CONFIG_NAME, FILE_TYPE_ROUTES_NAME, HISTORY_NAME]
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(name))
}

fn read_entry_text<R: Read>(entry: &mut R, name: &str, declared: u64) -> Result<String, TransferError> {
    let mut bytes = Vec::with_capacity(declared.min(1 << 20) as usize);
    // The header is not trusted: stop one byte past what it declares.
    entry
        .take(declared + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| TransferError::Damaged { name: name.to_string(), reason: e.to_string() })?;
    if bytes.len() as u64 > declared {
        return Err(TransferError::Damaged { name: name.to_string(), reason: tr(m::SettingManager_BackupEntryLargerThanDeclared).into() });
    }
    String::from_utf8(bytes).map_err(|_| TransferError::InvalidSettings { name: name.to_string(), reason: tr(m::SettingManager_BackupNotUtf8).into() })
}

/// The JSON of a settings file: ShareX writes a byte order mark.
pub fn strip_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

fn check_package(package: &ImportPackage) -> Result<(), TransferError> {
    let invalid = |name: &str, reason: String| TransferError::InvalidSettings { name: name.to_string(), reason };
    for (name, text) in [
        (APPLICATION_CONFIG_NAME, &package.application),
        (UPLOADERS_CONFIG_NAME, &package.uploaders),
        (HOTKEYS_CONFIG_NAME, &package.hotkeys),
        (FILE_TYPE_ROUTES_NAME, &package.routes),
    ] {
        let Some(text) = text else { continue };
        let value: serde_json::Value = serde_json::from_str(strip_bom(text)).map_err(|e| invalid(name, e.to_string()))?;
        if !value.is_object() {
            return Err(invalid(name, tr(m::SettingManager_BackupNotJsonObject).into()));
        }
        if let Some(found) = value.get("ApplicationVersion").and_then(|v| v.as_str())
            && is_newer_version(found, SHAREX_VERSION)
        {
            return Err(TransferError::NewerVersion { name: name.to_string(), found: found.to_string() });
        }
        // The files this crate knows the shape of: a wrong type for a field refuses the whole import here, not at
        // the next start. Read as the app reads them, so the `null`s a C# file holds are no reason to refuse it.
        match name {
            APPLICATION_CONFIG_NAME => {
                super::parse_value(value, &mut |v| Ok(serde_json::from_value::<ApplicationConfig>(v)?))
                    .map_err(|e| invalid(name, format!("{e:#}")))?;
            }
            HOTKEYS_CONFIG_NAME => {
                super::parse_value(value, &mut |v| Ok(serde_json::from_value::<HotkeysConfig>(v)?))
                    .map_err(|e| invalid(name, format!("{e:#}")))?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether `found` is a newer version than `ours`, compared number by number (`22.10` is newer than `22.4`). A
/// version that is empty or has no numbers (the first run) is not newer.
pub fn is_newer_version(found: &str, ours: &str) -> bool {
    parse_version(found) > parse_version(ours)
}

fn parse_version(text: &str) -> [u64; 4] {
    let mut out = [0u64; 4];
    // `22.4.0+abc123`, `22.4.0-beta`
    let core = text.split(['+', '-']).next().unwrap_or("");
    for (slot, part) in out.iter_mut().zip(core.trim().split('.')) {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    out
}

/// Copies the files that exist into a new folder `<backup_folder>/<reason>-yyyy-MM-dd-HHmmss` (with the files' own
/// names), before an import or a reset replaces them. It is a folder of its own, not `Backup/<name>`: that file is
/// the single previous version `settings::save_private` keeps, which the next save would overwrite with the imported
/// settings. Returns the folder, or `None` when none of the files exists.
pub fn backup_files(backup_folder: &Path, reason: &str, files: &[&Path]) -> std::io::Result<Option<PathBuf>> {
    let existing: Vec<&Path> = files.iter().copied().filter(|f| f.is_file()).collect();
    if existing.is_empty() {
        return Ok(None);
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
    let mut folder = backup_folder.join(format!("{reason}-{stamp}"));
    let mut n = 1;
    while folder.exists() {
        n += 1;
        folder = backup_folder.join(format!("{reason}-{stamp}-{n}"));
    }
    crate::sys::create_dir_all_owner_only(&folder)?;
    // A Backup folder an earlier build made may still be open to other users.
    if let Err(e) = crate::sys::set_owner_only_dir_permissions(backup_folder) {
        log::warn!("setting permissions on {}: {e}", backup_folder.display());
    }
    for file in existing {
        let Some(name) = file.file_name() else { continue };
        let bytes = std::fs::read(file)?;
        crate::sys::write_owner_only(&folder.join(name), &bytes)?;
    }
    Ok(Some(folder))
}

/// A new file written beside its target, waiting to be moved over it.
#[derive(Debug)]
pub struct Staged {
    temp: PathBuf,
    target: PathBuf,
}

/// Writes each file beside its target (`<target>.import`). Nothing at a target changes; if any file cannot be
/// written the ones already staged are removed.
pub fn stage_files(files: &[(PathBuf, String)]) -> std::io::Result<Vec<Staged>> {
    let mut staged: Vec<Staged> = Vec::new();
    let result = (|| {
        for (target, text) in files {
            if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir)?;
            }
            let temp = with_suffix(target, ".import");
            crate::sys::write_owner_only(&temp, text.as_bytes())?;
            staged.push(Staged { temp, target: target.clone() });
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(staged),
        Err(e) => {
            discard_staged(&staged);
            Err(e)
        }
    }
}

/// Removes staged files that were not committed.
pub fn discard_staged(staged: &[Staged]) {
    for s in staged {
        let _ = std::fs::remove_file(&s.temp);
    }
}

/// A commit that stopped: the targets already replaced, and why.
#[derive(Debug)]
pub struct CommitFailure {
    pub committed: Vec<PathBuf>,
    pub error: std::io::Error,
}

/// Moves each staged file over its target. On the first failure it stops, removes the staged files that were not
/// moved and reports the targets that were: [`restore_files`] puts those back.
pub fn commit_staged(staged: &[Staged]) -> Result<(), CommitFailure> {
    let mut committed = Vec::new();
    for (i, s) in staged.iter().enumerate() {
        if let Err(error) = std::fs::rename(&s.temp, &s.target) {
            discard_staged(&staged[i..]);
            return Err(CommitFailure { committed, error });
        }
        committed.push(s.target.clone());
    }
    Ok(())
}

/// Puts `targets` back as `backup_folder` (from [`backup_files`], or `None` when nothing existed) has them: a file
/// that was backed up is copied back, a file that did not exist is removed. Returns what could not be restored.
pub fn restore_files(backup_folder: Option<&Path>, targets: &[PathBuf]) -> Vec<(PathBuf, std::io::Error)> {
    let mut failed = Vec::new();
    for target in targets {
        let saved = backup_folder.zip(target.file_name()).map(|(folder, name)| folder.join(name)).filter(|p| p.is_file());
        let result = match saved {
            Some(saved) => std::fs::read(&saved).and_then(|bytes| crate::sys::write_owner_only(target, &bytes)),
            None => match std::fs::remove_file(target) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        if let Err(e) = result {
            failed.push((target.clone(), e));
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use std::io::Cursor;

    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, d)| (*n, d.as_bytes())).collect();
        build_archive(&entries).unwrap()
    }

    fn read(bytes: Vec<u8>) -> Result<ImportPackage, TransferError> {
        read_package(Cursor::new(bytes))
    }

    #[test]
    fn a_full_archive_reads_back_exactly() {
        let app = "{\"ApplicationVersion\":\"22.4.0\",\"SomethingNew\":{\"A\":[1,2,3]}}";
        let bytes = archive(&[(APPLICATION_CONFIG_NAME, app), (UPLOADERS_CONFIG_NAME, "{}"), (HOTKEYS_CONFIG_NAME, "{\"Hotkeys\":[]}"), (FILE_TYPE_ROUTES_NAME, "{}")]);
        let package = read(bytes).unwrap();
        assert_eq!(package.application.as_deref(), Some(app));
        assert_eq!(package.uploaders.as_deref(), Some("{}"));
        assert_eq!(package.hotkeys.as_deref(), Some("{\"Hotkeys\":[]}"));
        assert_eq!(package.routes.as_deref(), Some("{}"));
        assert!(!package.has_history);
    }

    #[test]
    fn a_settings_only_or_history_only_archive_is_valid_as_far_as_it_goes() {
        let package = read(archive(&[(HOTKEYS_CONFIG_NAME, "{}")])).unwrap();
        assert!(package.application.is_none() && package.hotkeys.is_some());
        // A history-only backup holds no settings: nothing to import.
        let err = read(archive(&[(HISTORY_NAME, "SQLite format 3")])).unwrap_err();
        assert!(matches!(err, TransferError::NoSettings), "{err}");
    }

    #[test]
    fn history_is_noted_but_not_unpacked() {
        let package = read(archive(&[(APPLICATION_CONFIG_NAME, "{}"), (HISTORY_NAME, "not read as json")])).unwrap();
        assert!(package.has_history);
    }

    #[test]
    fn a_file_that_is_not_an_archive_is_refused() {
        assert!(matches!(read(b"{\"ApplicationVersion\":\"22.4.0\"}".to_vec()), Err(TransferError::NotAnArchive(_))));
        assert!(matches!(read(Vec::new()), Err(TransferError::NotAnArchive(_))));
    }

    #[test]
    fn a_truncated_archive_is_refused() {
        let bytes = archive(&[(APPLICATION_CONFIG_NAME, "{\"A\":1,\"Pad\":\"x\"}")]);
        for cut in [bytes.len() - 5, bytes.len() / 2, 10] {
            let result = read(bytes[..cut].to_vec());
            assert!(matches!(result, Err(TransferError::NotAnArchive(_))), "cut at {cut}: {result:?}");
        }
    }

    #[test]
    fn a_damaged_entry_is_refused() {
        let mut bytes = archive(&[(APPLICATION_CONFIG_NAME, &format!("{{\"Text\":\"{}\"}}", "ShareX ".repeat(200)))]);
        // Flip a byte inside the compressed data (after the 30 byte local header and the name).
        let at = 30 + APPLICATION_CONFIG_NAME.len() + 4;
        bytes[at] ^= 0xFF;
        let result = read(bytes);
        assert!(matches!(result, Err(TransferError::Damaged { .. })), "{result:?}");
    }

    #[test]
    fn malformed_or_misshapen_json_is_refused_with_the_file_name() {
        for (name, text) in [
            (APPLICATION_CONFIG_NAME, "{\"ApplicationVersion\":"),
            (APPLICATION_CONFIG_NAME, "[1,2]"),
            (APPLICATION_CONFIG_NAME, "{\"ShowTray\":\"yes please\"}"),
            (HOTKEYS_CONFIG_NAME, "{\"Hotkeys\":5}"),
            (UPLOADERS_CONFIG_NAME, "not json"),
            (FILE_TYPE_ROUTES_NAME, "null"),
        ] {
            match read(archive(&[(name, text)])) {
                Err(TransferError::InvalidSettings { name: n, .. }) => assert_eq!(n, name, "{text}"),
                other => panic!("{name} {text}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_bad_file_refuses_the_whole_archive() {
        let result = read(archive(&[(APPLICATION_CONFIG_NAME, "{}"), (HOTKEYS_CONFIG_NAME, "{broken")]));
        assert!(matches!(result, Err(TransferError::InvalidSettings { .. })));
    }

    #[test]
    fn a_byte_order_mark_is_accepted() {
        let package = read(archive(&[(APPLICATION_CONFIG_NAME, "\u{feff}{\"ApplicationVersion\":\"19.0.2\"}")])).unwrap();
        assert!(package.application.unwrap().starts_with('\u{feff}'));
    }

    #[test]
    fn a_newer_version_is_refused_and_an_older_one_is_not() {
        let newer = format!("{{\"ApplicationVersion\":\"{}\"}}", "99.0.0");
        assert!(matches!(read(archive(&[(APPLICATION_CONFIG_NAME, &newer)])), Err(TransferError::NewerVersion { .. })));
        // Any of the files counts.
        assert!(matches!(read(archive(&[(APPLICATION_CONFIG_NAME, "{}"), (UPLOADERS_CONFIG_NAME, &newer)])), Err(TransferError::NewerVersion { .. })));
        for ok in ["", "19.0.2", "22.4.0", "22.3.9", "22.5.0"] {
            read(archive(&[(APPLICATION_CONFIG_NAME, &format!("{{\"ApplicationVersion\":\"{ok}\"}}"))])).unwrap();
        }
    }

    /// A backup ShareX 22.5 exported: its own version, and the `null`s Json.NET writes for members with no value,
    /// which the app reads (`settings::parse_value`), so the import takes them too.
    #[test]
    fn a_22_5_backup_with_nulls_is_imported() {
        let app = r#"{"ApplicationVersion":"22.5.0","CustomScreenshotsPath":null,"HiddenTools":null,
            "DefaultTaskSettings":{"Description":null,"AdvancedSettings":{"TextFormat":null}}}"#;
        let hotkeys = r#"{"ApplicationVersion":"22.5.0","Hotkeys":[{"HotkeyInfo":{"Hotkey":"PrintScreen, Control","Win":false},
            "TaskSettings":{"Description":null,"Job":"RectangleRegion"}}]}"#;
        let package = read(archive(&[(APPLICATION_CONFIG_NAME, app), (HOTKEYS_CONFIG_NAME, hotkeys)])).unwrap();
        assert!(package.application.is_some() && package.hotkeys.is_some());
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert!(is_newer_version("22.10.0", "22.4.0"));
        assert!(is_newer_version("23", "22.4.0"));
        assert!(is_newer_version("22.4.1", "22.4.0"));
        assert!(!is_newer_version("22.4.0", "22.4.0"));
        assert!(!is_newer_version("22.4", "22.4.0"));
        assert!(!is_newer_version("", "22.4.0"));
        assert!(!is_newer_version("22.4.0+abc", "22.4.0"));
        assert!(!is_newer_version("not a version", "22.4.0"));
    }

    #[test]
    fn folders_unknown_entries_and_unsafe_names_are_not_read() {
        let bytes = archive(&[
            ("../ApplicationConfig.json", "{\"ShowTray\":\"never read\"}"),
            ("sub/HotkeysConfig.json", "{broken"),
            ("Other.json", "{broken"),
            (UPLOADERS_CONFIG_NAME, "{}"),
        ]);
        let package = read(bytes).unwrap();
        assert!(package.application.is_none() && package.hotkeys.is_none());
        assert_eq!(package.uploaders.as_deref(), Some("{}"));
    }

    #[test]
    fn file_names_match_without_regard_to_case() {
        let package = read(archive(&[("applicationconfig.JSON", "{}")])).unwrap();
        assert_eq!(package.application.as_deref(), Some("{}"));
    }

    /// Patches the sizes the central directory declares for the first entry (offset 20 compressed, 24 uncompressed).
    fn declare(bytes: &mut [u8], uncompressed: u32) {
        let central = bytes.windows(4).rposition(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&uncompressed.to_le_bytes());
    }

    #[test]
    fn an_archive_that_declares_too_much_is_refused() {
        let mut bytes = archive(&[(APPLICATION_CONFIG_NAME, "{}")]);
        declare(&mut bytes, 1_500_000_000);
        assert!(matches!(read(bytes), Err(TransferError::TooLarge)));
        // Under the archive's budget but over what a settings file may be.
        let mut bytes = archive(&[(APPLICATION_CONFIG_NAME, "{}")]);
        declare(&mut bytes, (MAX_SETTINGS_ENTRY_SIZE + 1) as u32);
        assert!(matches!(read(bytes), Err(TransferError::TooLarge)));
    }

    #[test]
    fn a_header_that_lies_small_does_not_make_the_entry_inflate() {
        // 20 MB of spaces compress to a few KB; the header says 40 bytes.
        let big = format!("{{\"A\":\"{}\"}}", " ".repeat(20_000_000));
        let mut bytes = archive(&[(APPLICATION_CONFIG_NAME, &big)]);
        declare(&mut bytes, 40);
        match read(bytes) {
            Err(TransferError::Damaged { name, .. }) => assert_eq!(name, APPLICATION_CONFIG_NAME),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_settings_file_past_the_cap_is_refused_without_being_inflated() {
        let big = format!("{{\"A\":\"{}\"}}", " ".repeat(MAX_SETTINGS_ENTRY_SIZE as usize));
        assert!(matches!(read(archive(&[(APPLICATION_CONFIG_NAME, &big)])), Err(TransferError::TooLarge)));
    }

    #[test]
    fn two_entries_with_one_name_are_refused() {
        for (a, b) in [(APPLICATION_CONFIG_NAME, "applicationconfig.JSON"), (HISTORY_NAME, "history.DB")] {
            let result = read(archive(&[(UPLOADERS_CONFIG_NAME, "{}"), (a, "{}"), (b, "{}")]));
            assert!(matches!(result, Err(TransferError::DuplicateEntry(_))), "{a} {b}: {result:?}");
        }
    }

    #[test]
    fn many_unknown_entries_are_cheap_and_an_unreadable_one_does_not_matter() {
        let names: Vec<String> = (0..2000).map(|i| format!("extra-{i}.txt")).collect();
        let mut entries: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).collect();
        entries.push((APPLICATION_CONFIG_NAME, "{}"));
        assert!(read(archive(&entries)).unwrap().application.is_some());
        // An entry stored with a method this build cannot read (patched to LZMA) is never opened.
        let mut bytes = archive(&[("readme.txt", "hello"), (APPLICATION_CONFIG_NAME, "{}")]);
        let central = bytes.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        bytes[central + 10..central + 12].copy_from_slice(&14u16.to_le_bytes());
        assert!(read(bytes).unwrap().application.is_some());
    }

    /// An archive written by .NET's `System.IO.Compression.ZipArchive` (what `ZipManager.Compress` uses) from the
    /// files ShareX 22.4 writes: byte order marks, CRLF, `ApplicationVersion` and fields this port does not model.
    #[test]
    fn a_dotnet_written_backup_is_imported() {
        let package = read_package(Cursor::new(include_bytes!("../../tests/data/legacy-backup.sxb").as_slice())).unwrap();
        let app: serde_json::Value = serde_json::from_str(strip_bom(package.application.as_deref().unwrap())).unwrap();
        assert_eq!(app["ApplicationVersion"], "22.4.0");
        assert_eq!(app["LegacyOnlyField"]["Nested"], serde_json::json!([1, "two", null]));
        assert!(package.hotkeys.is_some() && package.uploaders.is_some());
        assert!(package.has_history);
    }

    #[test]
    fn the_archive_file_is_written_whole_or_not_at_all_and_never_through_a_neighbour() {
        let dir = temp_dir("write");
        let target = dir.join("out").join("backup.sxb");
        // The user's own files beside the target are not touched.
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let neighbour = dir.join("out").join("backup.sxb.tmp");
        std::fs::write(&neighbour, "mine").unwrap();
        write_archive(&target, &[(APPLICATION_CONFIG_NAME, b"{}")]).unwrap();
        assert_eq!(read_package_from_path(&target).unwrap().application.as_deref(), Some("{}"));
        assert_eq!(std::fs::read_to_string(&neighbour).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(dir.join("out")).unwrap().count(), 2);
        // The target is a folder: the rename fails, and no temp file is left.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("child")).unwrap();
        assert!(write_archive(&blocked, &[(APPLICATION_CONFIG_NAME, b"{}")]).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "only out and blocked");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_backup_copies_the_files_into_a_folder_of_their_own() {
        let dir = temp_dir("backup");
        let (a, b, missing) = (dir.join("ApplicationConfig.json"), dir.join("HotkeysConfig.json"), dir.join("UploadersConfig.json"));
        std::fs::write(&a, "app").unwrap();
        std::fs::write(&b, "keys").unwrap();
        let backup = dir.join("Backup");
        let folder = backup_files(&backup, "Before-import", &[&a, &b, &missing]).unwrap().unwrap();
        assert!(folder.starts_with(&backup) && folder.file_name().unwrap().to_string_lossy().starts_with("Before-import-"));
        assert_eq!(std::fs::read_to_string(folder.join("ApplicationConfig.json")).unwrap(), "app");
        assert_eq!(std::fs::read_to_string(folder.join("HotkeysConfig.json")).unwrap(), "keys");
        assert!(!folder.join("UploadersConfig.json").exists());
        // A second backup in the same second gets its own folder.
        let second = backup_files(&backup, "Before-import", &[&a]).unwrap().unwrap();
        assert_ne!(folder, second);
        // Nothing to back up: no folder.
        assert!(backup_files(&backup, "Before-import", &[&missing]).unwrap().is_none());
        // The name never looks like a weekly backup (`<stem>-...`), which `settings::load` falls back to.
        assert!(!folder.file_name().unwrap().to_string_lossy().starts_with("ApplicationConfig-"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn staging_changes_no_target_and_a_failed_stage_leaves_nothing() {
        let dir = temp_dir("stage");
        let (a, b) = (dir.join("a.json"), dir.join("b.json"));
        std::fs::write(&a, "old a").unwrap();
        let staged = stage_files(&[(a.clone(), "new a".into()), (b.clone(), "new b".into())]).unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old a");
        assert!(!b.exists());
        discard_staged(&staged);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // The second file cannot be staged (its staging name is a folder): the first staged file is removed.
        std::fs::create_dir_all(dir.join("d.json.import")).unwrap();
        let result = stage_files(&[(dir.join("c.json"), "c".into()), (dir.join("d.json"), "d".into())]);
        assert!(result.is_err());
        assert!(!dir.join("c.json.import").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_commit_that_stops_half_way_is_restored_from_the_backup() {
        let dir = temp_dir("commit");
        let (a, b, c) = (dir.join("a.json"), dir.join("b.json"), dir.join("c.json"));
        std::fs::write(&a, "old a").unwrap();
        // b did not exist; c is a folder, so the third rename fails.
        std::fs::create_dir_all(c.join("child")).unwrap();
        let backup = backup_files(&dir.join("Backup"), "Before-import", &[&a, &b]).unwrap();
        let staged = stage_files(&[(a.clone(), "new a".into()), (b.clone(), "new b".into()), (c.clone(), "new c".into())]).unwrap();
        let failure = commit_staged(&staged).unwrap_err();
        assert_eq!(failure.committed, vec![a.clone(), b.clone()]);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new a", "mixed state before the restore");
        assert!(!with_suffix(&c, ".import").exists(), "the staged file that was not moved is removed");
        let failed = restore_files(backup.as_deref(), &failure.committed);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old a");
        assert!(!b.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_restore_that_cannot_finish_says_which_file() {
        let dir = temp_dir("restore");
        let folder = dir.join("gone");
        std::fs::create_dir_all(dir.join("x.json").join("child")).unwrap();
        let failed = restore_files(Some(&folder), &[dir.join("x.json")]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, dir.join("x.json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_exported_application_config_imports_equal_with_unknown_fields() {
        let json = r#"{"ApplicationVersion":"22.4.0","TaskViewMode":"ListView","UnknownTop":{"A":[1,2,{"B":null}]},
            "DefaultTaskSettings":{"AfterCaptureJob":"SaveImageToFile","FutureNested":{"X":1.5},
            "CaptureSettings":{"ShowCursor":false,"FFmpegOptions":{"VideoCodec":"libx264","NewCodecOption":"on"}}}}"#;
        let config: ApplicationConfig = serde_json::from_str(json).unwrap();
        let hotkeys: HotkeysConfig = serde_json::from_str(r#"{"Hotkeys":[],"FutureHotkeysField":[true]}"#).unwrap();
        let app_json = serde_json::to_string_pretty(&config).unwrap();
        let keys_json = serde_json::to_string_pretty(&hotkeys).unwrap();
        let bytes = build_archive(&[(APPLICATION_CONFIG_NAME, app_json.as_bytes()), (HOTKEYS_CONFIG_NAME, keys_json.as_bytes())]).unwrap();
        let package = read(bytes).unwrap();
        let back: ApplicationConfig = serde_json::from_str(package.application.as_deref().unwrap()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&config).unwrap());
        let value = serde_json::to_value(&back).unwrap();
        assert_eq!(value["UnknownTop"]["A"][2]["B"], serde_json::Value::Null);
        assert_eq!(value["DefaultTaskSettings"]["FutureNested"]["X"], 1.5);
        assert_eq!(value["DefaultTaskSettings"]["CaptureSettings"]["FFmpegOptions"]["NewCodecOption"], "on");
        let keys: HotkeysConfig = serde_json::from_str(package.hotkeys.as_deref().unwrap()).unwrap();
        assert_eq!(serde_json::to_value(&keys).unwrap()["FutureHotkeysField"], serde_json::json!([true]));
    }
}
