//! Helpers shared by the unit tests.

pub(crate) use sharex_test_support::temp_dir;
use std::path::PathBuf;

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
