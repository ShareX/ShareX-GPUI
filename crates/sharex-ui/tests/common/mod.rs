//! Helpers shared by the source guard tests, which read every crate's code.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Every `.rs` file under `dir`, recursively, skipping `target` and `tests` folders.
pub fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target" && n != "tests") {
                rust_files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The code before a file's test module: `#[cfg(test)]` on a single item, or on a module in a file of its own, doesn't
/// end the code.
pub fn without_tests(source: &str) -> &str {
    for (at, attr) in source.match_indices("#[cfg(test)]") {
        let item = source[at + attr.len()..].trim_start();
        if item.starts_with("mod ") && item.find(['{', ';']).is_some_and(|i| item[i..].starts_with('{')) {
            return &source[..at];
        }
    }
    source
}

/// The `crates` folder holding this crate and its siblings.
pub fn crates_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

/// Every `.rs` file in every crate's `src`.
pub fn all_crate_sources() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(crates_dir()).unwrap().flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    files
}
