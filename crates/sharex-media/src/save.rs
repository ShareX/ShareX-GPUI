//! Writing a file that others only see once it is whole, and how an export goes.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Saved,
    Cancelled,
}

/// Why an export was refused or stopped, where the window has its own words for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The project uses the file that is to be written.
    UsedFile,
    /// A file of the project is gone.
    Missing(PathBuf),
    /// A file of the project can't be read, with the reason.
    Unreadable(PathBuf, String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::UsedFile => f.write_str("the project uses this file"),
            Refused::Missing(path) => write!(f, "{} is missing", path.display()),
            Refused::Unreadable(path, reason) => write!(f, "{} can't be read: {reason}", path.display()),
        }
    }
}

impl std::error::Error for Refused {}

/// Has `write` make the file `path`. It appears when it is whole: a cancelled or failed one leaves nothing, and a file
/// that was there stays.
pub fn whole_file(path: &Path, write: impl FnOnce(&Path) -> Result<Outcome>) -> Result<Outcome> {
    let partial = partial_path(path);
    let result = write(&partial);
    if matches!(result, Ok(Outcome::Saved)) {
        std::fs::rename(&partial, path).with_context(|| format!("{} can't be written", path.display())).inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })?;
    } else {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// Whether both name one file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.partial", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_appears_only_when_it_is_whole() {
        let folder = sharex_test_support::temp_dir("whole-file");
        let path = folder.join("a.txt");
        std::fs::write(&path, "old").unwrap();
        let half = |partial: &Path| std::fs::write(partial, "half").map_err(Into::into);
        assert_eq!(whole_file(&path, |p| half(p).map(|()| Outcome::Cancelled)).unwrap(), Outcome::Cancelled);
        assert!(whole_file(&path, |p| half(p).and_then(|()| anyhow::bail!("no"))).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(whole_file(&path, |p| half(p).map(|()| Outcome::Saved)).unwrap(), Outcome::Saved);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "half");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }
}
