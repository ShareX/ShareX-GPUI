//! macOS and Linux: the C# app's shell integration is Windows-only (Explorer verbs, the registry, the Send To
//! folder), so there is no registry and no Send To folder. Linux has file manager entries instead ([`file_manager`],
//! #399, D007); macOS has none (Finder Quick Actions need a bundle) and the Integration page hides the options. The
//! browser extensions' native messaging host is registered with manifest files on both ([`NATIVE_MESSAGING`]).

use crate::integration::Registry;
use std::path::{Path, PathBuf};

pub mod file_manager;

/// The Windows options do not exist here.
pub const AVAILABLE: bool = false;

/// The file manager entries exist on Linux only.
pub const FILE_MANAGER_AVAILABLE: bool = cfg!(target_os = "linux");

/// The browsers read native messaging manifests from files in the home folder (#500, D074).
pub const NATIVE_MESSAGING: Option<crate::integration::native_messaging::Layout> = if cfg!(target_os = "macos") {
    Some(crate::integration::native_messaging::Layout::MacOs)
} else if cfg!(target_os = "linux") {
    Some(crate::integration::native_messaging::Layout::Linux)
} else {
    None
};

/// There is no registry.
pub fn with_registry<R>(_f: impl FnOnce(&mut dyn Registry) -> R) -> Option<R> {
    None
}

pub fn notify_associations_changed() {}

/// There is no Send To folder.
pub fn send_to_folder() -> Option<PathBuf> {
    None
}

/// Paths have no short form here.
pub fn long_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

pub fn shortcut_target(_shortcut: &Path) -> Option<String> {
    None
}

pub fn create_shortcut(_shortcut: &Path, _target: &Path, _arguments: &str) -> Result<(), String> {
    Err("shortcuts are not supported on this system".into())
}
