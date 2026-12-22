//! Watch folders (`ShareX.WatchFolder`, `WatchFolderSettings`, `WatchFolderDuplicateEventTimer`): the folders a task
//! watches, which files there count, and when a new file is complete enough to upload. The watcher itself is the
//! app's (`sharex-app/src/watch_folders.rs`).

use crate::external_program::null_as_empty;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// One watched folder (`WatchFolderSettings`), as ShareX writes it in the task settings' `WatchFolderList`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WatchFolderSettings {
    #[serde(deserialize_with = "null_as_empty")]
    pub folder_path: String,
    #[serde(deserialize_with = "null_as_empty")]
    pub filter: String,
    #[serde(deserialize_with = "flag")]
    pub include_subdirectories: bool,
    #[serde(deserialize_with = "flag")]
    pub move_files_to_screenshots_folder: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(matches!(Value::deserialize(d)?, Value::Bool(true)))
}

/// The folders in `WatchFolderList`; anything that isn't one is left out.
pub fn from_json(value: &Value) -> Vec<WatchFolderSettings> {
    value.as_array().map(|items| items.iter().filter(|v| v.is_object()).filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()).unwrap_or_default()
}

impl WatchFolderSettings {
    /// The folder with its variables expanded (`FileHelpers.ExpandFolderVariables`).
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(crate::paths::expand_folder_variables(&self.folder_path))
    }

    /// `FileSystemWatcher.Filter`: whether a created file's name counts. No filter (or `*.*`) takes every file.
    pub fn takes(&self, file_name: &str) -> bool {
        matches_filter(&self.filter, file_name, crate::sys::FILE_NAMES_IGNORE_CASE)
    }
}

/// .NET's `FileSystemName.MatchesSimpleExpression`, as `FileSystemWatcher` filters names: `*` any run and `?` one
/// character; `*.*` is `*`.
pub fn matches_filter(filter: &str, name: &str, ignore_case: bool) -> bool {
    let filter = filter.trim();
    if filter.is_empty() || filter == "*" || filter == "*.*" {
        return true;
    }
    let fold = |s: &str| -> Vec<char> { if ignore_case { s.to_lowercase().chars().collect() } else { s.chars().collect() } };
    let (p, n) = (fold(filter), fold(name));
    // Iterative wildcard matching with backtracking to the last `*`.
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// `WatchFolderDuplicateEventTimer`: a second created event for a path within a second of the last one is the same
/// file (and restarts the second).
#[derive(Default)]
pub struct DuplicateEvents {
    seen: Vec<(PathBuf, Instant)>,
}

impl DuplicateEvents {
    const EXPIRE: Duration = Duration::from_millis(1000);

    /// Whether `path` is new (and is now remembered), or a duplicate of one seen within the last second.
    pub fn is_new(&mut self, path: &Path, now: Instant) -> bool {
        self.seen.retain(|(_, at)| now.duration_since(*at) < Self::EXPIRE);
        if let Some(entry) = self.seen.iter_mut().find(|(p, _)| p == path) {
            entry.1 = now;
            return false;
        }
        self.seen.push((path.to_path_buf(), now));
        true
    }
}

/// `fileWatcher_Created`'s wait: after a second, every 250ms for up to five seconds, the file must be unlocked and
/// keep the same size above zero four times in a row. Whether it did (a file that never settles isn't uploaded).
/// `size` reads the size (`None` while locked); `sleep` waits.
pub fn wait_until_complete(mut size: impl FnMut() -> Option<u64>, mut sleep: impl FnMut(Duration)) -> bool {
    sleep(Duration::from_millis(1000));
    let mut elapsed = Duration::ZERO;
    let mut previous: Option<u64> = None;
    let mut stable = 0;
    loop {
        match size() {
            Some(current) => {
                // In a row: a size that changed starts the count again, so a file still being written in bursts is
                // not taken while it grows.
                if current > 0 && previous == Some(current) {
                    stable += 1;
                } else {
                    stable = 0;
                }
                previous = Some(current);
                if stable >= 4 {
                    return true;
                }
            }
            None => {
                previous = None;
                stable = 0;
            }
        }
        if elapsed >= Duration::from_millis(5000) {
            return false;
        }
        sleep(Duration::from_millis(250));
        elapsed += Duration::from_millis(250);
    }
}

/// The size of a file that isn't locked (`!IsFileLocked`, `GetFileSize`); `None` for a folder, which `Created` reports
/// too.
pub fn unlocked_size(path: &Path) -> Option<u64> {
    if crate::sys::is_file_locked(path) {
        return None;
    }
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_no_size_to_wait_for() {
        assert_eq!(unlocked_size(&std::env::temp_dir()), None);
    }

    #[test]
    fn filters_match_like_file_system_watcher() {
        assert!(matches_filter("", "a.png", true));
        assert!(matches_filter("*.*", "noext", true));
        assert!(matches_filter("*.png", "Shot.PNG", true));
        assert!(!matches_filter("*.png", "Shot.PNG", false));
        assert!(matches_filter("shot??.jpg", "shot01.jpg", true));
        assert!(!matches_filter("shot??.jpg", "shot1.jpg", true));
        assert!(matches_filter("*_final*", "a_final_b.txt", true));
        assert!(!matches_filter("*.png", "a.png.tmp", true));
    }

    #[test]
    fn a_second_event_within_a_second_is_a_duplicate() {
        let mut d = DuplicateEvents::default();
        let t = Instant::now();
        let p = Path::new("a.png");
        assert!(d.is_new(p, t));
        assert!(!d.is_new(p, t + Duration::from_millis(900)));
        // The duplicate restarted the second.
        assert!(!d.is_new(p, t + Duration::from_millis(1800)));
        assert!(d.is_new(p, t + Duration::from_millis(2900)));
        assert!(d.is_new(Path::new("b.png"), t));
    }

    #[test]
    fn a_file_is_complete_after_four_equal_sizes() {
        let sizes = [None, Some(10), Some(20), Some(20), Some(20), Some(20), Some(20)];
        let mut i = 0;
        let mut slept = Duration::ZERO;
        assert!(wait_until_complete(
            || {
                i += 1;
                sizes[(i - 1).min(sizes.len() - 1)]
            },
            |d| slept += d
        ));
        // Seven reads, six waits between them.
        assert_eq!(slept, Duration::from_millis(1000 + 250 * 6));
        // A file that keeps growing between equal pairs of reads is not complete.
        let growing = [Some(10), Some(10), Some(20), Some(20), Some(30), Some(30), Some(40), Some(40), Some(50)];
        let mut i = 0;
        assert!(!wait_until_complete(
            || {
                i += 1;
                growing.get(i - 1).copied().unwrap_or(Some(60 + i as u64))
            },
            |_| {}
        ));
        // Empty or always locked: never.
        assert!(!wait_until_complete(|| Some(0), |_| {}));
        assert!(!wait_until_complete(|| None, |_| {}));
    }

    #[test]
    fn settings_read_as_sharex_writes_them() {
        let json = serde_json::json!([{ "FolderPath": "%UserProfile%\\Desktop", "Filter": null, "IncludeSubdirectories": true, "MoveFilesToScreenshotsFolder": false }, 5]);
        let folders = from_json(&json);
        assert_eq!(folders.len(), 1);
        assert!(folders[0].include_subdirectories && folders[0].filter.is_empty());
        let f = WatchFolderSettings { folder_path: "C:\\in".into(), filter: "*.png".into(), ..Default::default() };
        assert!(f.takes("a.png") && !f.takes("a.jpg"));
    }
}
