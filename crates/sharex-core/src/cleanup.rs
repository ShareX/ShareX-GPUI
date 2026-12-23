//! `CleanupManager`: at start-up, the oldest settings backups and log files go, keeping the newest few, when the
//! Advanced settings ask for it (`AutoCleanupBackupFiles`, `AutoCleanupLogFiles`, `CleanupKeepFileCount`).
//!
//! The C# app also deletes its temporary folder (`%TEMP%/ShareX`) here. This one doesn't (D142): it keeps nothing there,
//! and the C# ShareX, which may be running beside it, does.

use crate::paths::AppPaths;
use crate::settings::ApplicationConfig;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The backup files `CleanupManager` thins out: the weekly and the dated copies of each settings file.
const BACKUP_PATTERNS: [(&str, &str); 4] = [("ApplicationConfig-", ".json"), ("HotkeysConfig-", ".json"), ("UploadersConfig-", ".json"), ("History-", ".json")];

/// `CleanupManager.Cleanup` with the settings in `config`; nothing in the sandbox, which writes nothing. Returns the
/// files deleted.
pub fn cleanup(paths: &AppPaths, config: &ApplicationConfig) -> Vec<PathBuf> {
    if paths.sandbox {
        return Vec::new();
    }
    let keep = config.other_i64("CleanupKeepFileCount", 10).max(0) as usize;
    let mut deleted = Vec::new();
    if config.other_bool("AutoCleanupBackupFiles", false) {
        for (prefix, suffix) in BACKUP_PATTERNS {
            deleted.extend(cleanup_folder(&paths.backup_folder(), prefix, suffix, keep));
        }
    }
    if config.other_bool("AutoCleanupLogFiles", false) {
        deleted.extend(cleanup_folder(&paths.logs_folder(), "ShareX-Log-", ".txt", keep));
    }
    deleted
}

/// `CleanupManager.CleanupFolder`: of the files in `folder` named `<prefix>*<suffix>`, all but the `keep` newest
/// (by when they were last written, or made when that isn't known) are deleted. Returns the files deleted; one that
/// can't be is logged and left.
pub fn cleanup_folder(folder: &Path, prefix: &str, suffix: &str, keep: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.len() >= prefix.len() + suffix.len() && n.starts_with(prefix) && n.ends_with(suffix)))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let time = meta.modified().or_else(|_| meta.created()).unwrap_or(SystemTime::UNIX_EPOCH);
            Some((time, e.path()))
        })
        .collect();
    // Newest first; the same time keeps a fixed order.
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut deleted = Vec::new();
    for (_, path) in files.into_iter().skip(keep) {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                log::info!("File deleted: {}", path.display());
                deleted.push(path);
            }
            Err(e) => log::warn!("could not delete {}: {e}", path.display()),
        }
    }
    deleted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use std::time::Duration;

    /// A file written `age` seconds before now.
    fn file(dir: &Path, name: &str, age: u64) {
        let path = dir.join(name);
        std::fs::write(&path, name).unwrap();
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    #[test]
    fn only_the_newest_matching_files_are_kept() {
        let dir = temp_dir("folder");
        file(&dir, "ShareX-Log-2026-09.txt", 300);
        file(&dir, "ShareX-Log-2026-10.txt", 200);
        file(&dir, "ShareX-Log-2026-11.txt", 100);
        file(&dir, "ShareX-Log-2026-12.txt", 0);
        file(&dir, "Other.txt", 1000);
        file(&dir, "ShareX-Log-old.json", 1000);
        let deleted = cleanup_folder(&dir, "ShareX-Log-", ".txt", 2);
        assert_eq!(deleted.len(), 2);
        assert_eq!(names(&dir), ["Other.txt", "ShareX-Log-2026-11.txt", "ShareX-Log-2026-12.txt", "ShareX-Log-old.json"]);
        // Keeping none deletes every match; a missing folder is nothing to do.
        cleanup_folder(&dir, "ShareX-Log-", ".txt", 0);
        assert_eq!(names(&dir), ["Other.txt", "ShareX-Log-old.json"]);
        assert!(cleanup_folder(&dir.join("missing"), "a", ".b", 0).is_empty());
    }

    #[test]
    fn cleanup_follows_the_settings_and_never_runs_in_the_sandbox() {
        let dir = temp_dir("settings");
        let paths = AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false };
        std::fs::create_dir_all(paths.backup_folder()).unwrap();
        std::fs::create_dir_all(paths.logs_folder()).unwrap();
        for (i, week) in ["W01", "W02", "W03"].iter().enumerate() {
            file(&paths.backup_folder(), &format!("ApplicationConfig-2026-01-{week}.json"), 100 - i as u64 * 10);
            file(&paths.backup_folder(), &format!("UploadersConfig-2026-01-{week}.json"), 100 - i as u64 * 10);
        }
        file(&paths.backup_folder(), "ApplicationConfig.json", 500);
        file(&paths.logs_folder(), "ShareX-Log-2026-01.txt", 100);
        file(&paths.logs_folder(), "ShareX-Log-2026-02.txt", 0);

        // Off by default.
        assert!(cleanup(&paths, &ApplicationConfig::default()).is_empty());
        let config: ApplicationConfig = serde_json::from_str(r#"{"AutoCleanupBackupFiles":true,"AutoCleanupLogFiles":true,"CleanupKeepFileCount":1}"#).unwrap();
        let sandbox = AppPaths { sandbox: true, ..paths.clone() };
        assert!(cleanup(&sandbox, &config).is_empty());
        assert_eq!(cleanup(&paths, &config).len(), 5);
        assert_eq!(names(&paths.backup_folder()), ["ApplicationConfig-2026-01-W03.json", "ApplicationConfig.json", "UploadersConfig-2026-01-W03.json"]);
        assert_eq!(names(&paths.logs_folder()), ["ShareX-Log-2026-02.txt"]);
    }
}
