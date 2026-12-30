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

/// The code of a file with its test modules blank, each line where it was. `#[cfg(test)]` on a single item, or on a
/// module in a file of its own, leaves the code as it is, and so does code after a test module.
pub fn without_tests(source: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(source.len()), source);
    while let Some(at) = rest.find("#[cfg(test)]") {
        let after = at + "#[cfg(test)]".len();
        let item = rest[after..].trim_start();
        let inline = item.starts_with("mod ") && item.find(['{', ';']).is_some_and(|i| item[i..].starts_with('{'));
        // rustfmt ends the module with a brace at the start of a line.
        let end = if inline { rest[after..].find("\n}").map_or(rest.len(), |i| after + i + 2) } else { after };
        out.push_str(&rest[..at]);
        out.extend(rest[at..end].chars().filter(|&c| c == '\n' || c == '\r'));
        rest = &rest[end..];
    }
    out + rest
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

/// The name a statement's line gives the state it makes: `let log = …`, `text = Some(…)`, `field: …`.
pub fn state_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line.strip_prefix("let ").map(|r| r.strip_prefix("mut ").unwrap_or(r)).unwrap_or(line);
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let (name, after) = rest.split_at(end);
    let after = after.trim_start();
    let assigns = (after.starts_with('=') && !after.starts_with("==")) || (after.starts_with(':') && !after.starts_with("::"));
    (!name.is_empty() && assigns).then_some(name)
}

/// The last name in an argument: `&self.list_scroll` is `list_scroll`, `&keys.scroll` is `scroll`, and
/// `self.rows.clone()` is `rows`.
pub fn last_name(mut arg: &str) -> &str {
    arg = arg.trim();
    while let Some(call) = arg.strip_suffix("()") {
        arg = &call[..call.rfind('.').unwrap_or(0)];
    }
    arg.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).find(|s| !s.is_empty()).unwrap_or_default()
}
