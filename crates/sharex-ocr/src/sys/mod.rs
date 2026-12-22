//! Platform path lookup for the OCR models shipped with ShareX.
//!
//! Windows and Linux ship `Models/` next to the executable. A macOS `.app` bundle puts non-code data files in
//! `Contents/Resources/` instead of `Contents/MacOS/`, because `codesign --verify --strict` treats every file in
//! `Contents/MacOS/` as code (#1503); unbundled macOS runs (`target/debug/sharex`) still keep `Models/` beside the
//! executable.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub(crate) fn default_models_folder() -> PathBuf {
    let exe = std::env::current_exe().ok();
    models_folder_for_exe(exe.as_deref())
}

#[cfg(target_os = "macos")]
pub(crate) fn models_folder_for_exe(exe: Option<&Path>) -> PathBuf {
    macos_models_folder(exe)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn models_folder_for_exe(exe: Option<&Path>) -> PathBuf {
    exe.and_then(Path::parent).unwrap_or(Path::new(".")).join("Models")
}

/// The `Contents/Resources` directory of a macOS `.app` bundle when `exe_dir` is `<bundle>/Contents/MacOS`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_resources_dir(exe_dir: &Path) -> Option<PathBuf> {
    if exe_dir.file_name() != Some(OsStr::new("MacOS")) {
        return None;
    }
    let contents = exe_dir.parent()?;
    if contents.file_name() != Some(OsStr::new("Contents")) {
        return None;
    }
    Some(contents.join("Resources"))
}

/// Resolves `Models` for macOS: `Contents/Resources/Models` inside a `.app` bundle (including when launched through a
/// symlink pointing into `Contents/MacOS/`), falling back to `Models` next to the executable for unbundled `target/`
/// runs or a bundle that only has `Contents/MacOS/Models`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_models_folder(exe: Option<&Path>) -> PathBuf {
    let Some(exe) = exe else {
        return Path::new(".").join("Models");
    };
    let exe_dir = exe.parent().unwrap_or(Path::new("."));
    if let Some(resources) = bundle_resources_dir(exe_dir) {
        let bundled = resources.join("Models");
        if bundled.is_dir() || !exe_dir.join("Models").is_dir() {
            return bundled;
        }
    } else if !exe_dir.join("Models").is_dir()
        && let Ok(real_exe) = std::fs::canonicalize(exe)
        && let Some(resources) = real_exe.parent().and_then(bundle_resources_dir)
    {
        let bundled = resources.join("Models");
        if bundled.is_dir() {
            return bundled;
        }
    }
    exe_dir.join("Models")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(test: &str) -> PathBuf {
        sharex_test_support::temp_dir(format!("ocr-sys-{test}"))
    }

    #[test]
    fn macos_bundle_resolves_models_in_contents_resources() {
        // Pure bundle path without touching disk.
        let app = Path::new("ShareX.app");
        let exe = app.join("Contents").join("MacOS").join("sharex");
        assert_eq!(macos_models_folder(Some(&exe)), app.join("Contents").join("Resources").join("Models"));

        // On-disk bundle with Models in Contents/Resources (preferred even if Contents/MacOS/Models exists).
        let root = temp_root("bundle");
        let macos_dir = root.join("ShareX.app").join("Contents").join("MacOS");
        let resources_models = root.join("ShareX.app").join("Contents").join("Resources").join("Models");
        let exe = macos_dir.join("sharex");
        std::fs::create_dir_all(&macos_dir).unwrap();
        std::fs::create_dir_all(&resources_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), resources_models);

        let macos_models = macos_dir.join("Models");
        std::fs::create_dir_all(&macos_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), resources_models);

        // Removing Contents/Resources/Models falls back to Contents/MacOS/Models if present.
        std::fs::remove_dir_all(&resources_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), macos_models);

        // Missing in both still points at Contents/Resources/Models for a bundle.
        std::fs::remove_dir_all(&macos_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), resources_models);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn macos_unbundled_runs_fall_back_to_exe_dir_models() {
        let root = temp_root("unbundled");
        let dev_dir = root.join("target").join("debug");
        let exe = dev_dir.join("sharex");
        let dev_models = dev_dir.join("Models");
        std::fs::create_dir_all(&dev_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), dev_models);

        // Unbundled without a Models directory yet still resolves beside the executable.
        std::fs::remove_dir_all(&dev_models).unwrap();
        assert_eq!(macos_models_folder(Some(&exe)), dev_models);

        // A folder named MacOS without a Contents parent is not treated as an app bundle.
        let other = Path::new("foo").join("MacOS").join("sharex");
        assert_eq!(macos_models_folder(Some(&other)), Path::new("foo").join("MacOS").join("Models"));
        assert_eq!(macos_models_folder(None), Path::new(".").join("Models"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn macos_symlinked_bundle_exe_finds_contents_resources_models() {
        let root = temp_root("symlink");
        let macos_dir = root.join("ShareX.app").join("Contents").join("MacOS");
        let resources_models = root.join("ShareX.app").join("Contents").join("Resources").join("Models");
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&macos_dir).unwrap();
        std::fs::create_dir_all(&resources_models).unwrap();
        std::fs::create_dir_all(&bin_dir).unwrap();
        let real_exe = macos_dir.join("sharex");
        std::fs::write(&real_exe, b"").unwrap();
        let link = bin_dir.join("sharex");
        std::os::unix::fs::symlink(&real_exe, &link).unwrap();

        let expected = std::fs::canonicalize(&resources_models).unwrap();
        assert_eq!(macos_models_folder(Some(&link)), expected);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn models_folder_for_exe_matches_current_platform() {
        let exe = Path::new("ShareX.app").join("Contents").join("MacOS").join("sharex");
        #[cfg(target_os = "macos")]
        assert_eq!(models_folder_for_exe(Some(&exe)), Path::new("ShareX.app").join("Contents").join("Resources").join("Models"));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(models_folder_for_exe(Some(&exe)), Path::new("ShareX.app").join("Contents").join("MacOS").join("Models"));

        let dev_exe = Path::new("target").join("debug").join("sharex");
        assert_eq!(models_folder_for_exe(Some(&dev_exe)), Path::new("target").join("debug").join("Models"));
    }
}
