//! Helpers shared by the unit tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A new, empty folder under the system temp folder for one test, unique to this process and call
/// (`sharex-test-<label>-<pid>-<n>`).
pub(crate) fn temp_dir(label: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sharex-test-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A new [`temp_dir`] holding a small file for each of `names`, and the files' paths in that order.
pub(crate) fn temp_files(names: &[&str]) -> (PathBuf, Vec<PathBuf>) {
    let dir = temp_dir("files");
    let files = names
        .iter()
        .map(|n| {
            let f = dir.join(n);
            std::fs::write(&f, b"x").unwrap();
            f
        })
        .collect();
    (dir, files)
}
