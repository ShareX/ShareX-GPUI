//! What the launcher needs from a Unix system.

use sharex_updater::error::{Result, UpdaterError};
use std::path::{Path, PathBuf};

/// A Unix system has no DLLs to narrow the search of.
pub fn restrict_dll_search_path() {}

/// Starts the program of the slot and waits for it.
///
/// The path of the program is absolute, so that the program of the slot is the one that runs and not another
/// program of the same name in the PATH. The child starts in `folder`, and finds its own libraries next to its program.
///
/// The launcher waits for the program instead of replacing itself with it, because it has to know whether the
/// program started well: a program that ended well makes its slot the active one.
pub fn run(program: &Path, arguments: &[String], folder: &Path, environment: &[(String, String)]) -> Result<i32> {
    let mut command = std::process::Command::new(program);
    command.args(arguments);
    command.current_dir(folder);
    for (name, value) in environment {
        command.env(name, value);
    }
    let status = command
        .status()
        .map_err(|error| UpdaterError::Io(format!("starting {}: {error}", program.display())))?;
    // A program that was killed by a signal has no code of its own: it did not end well, and the launcher
    // says so with a code that is not zero.
    Ok(status.code().unwrap_or(1))
}

/// The root of the slots, when it is not next to the launcher.
///
/// On Linux an install under the local folder of the user keeps the slots in the data folder of the user, so
/// that the launcher may be replaced without the slots. The other systems keep them next to the launcher.
pub fn default_slot_root(launcher: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let local = home.join(".local");
        if !launcher.starts_with(&local) {
            return None;
        }
        let data = match std::env::var_os("XDG_DATA_HOME") {
            Some(value) if !value.is_empty() => PathBuf::from(value),
            _ => local.join("share"),
        };
        Some(data.join("sharex").join("updater"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = launcher;
        None
    }
}

/// A Unix program carries no Authenticode signature, so there is nothing to check here.
pub fn check_signed_like_launcher(_launcher: &Path, _program: &Path) -> Result<()> {
    Ok(())
}
