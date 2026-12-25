//! What the updater needs from a Unix system: the modes, the atomic rename, the folders of the user.
//!
//! A Unix file has the mode the user set, so the rules of the slot root can be checked with it: the root belongs to
//! the user, nobody else may write into it, and a link is never followed.

use crate::error::{Result, UpdaterError};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Creates a file only the user may read, and fails when it is already there.
pub fn open_private(path: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(crate::sys::PRIVATE_FILE)
        .open(path)
        .map_err(|error| UpdaterError::Io(format!("creating {}: {error}", path.display())))
}

/// Sets the mode of a file or a folder.
pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    let permissions = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(path, permissions)
        .map_err(|error| UpdaterError::Io(format!("setting the mode of {}: {error}", path.display())))
}

/// Flushes a folder, so that a rename inside it survives a crash.
///
/// macOS does not support flushing a folder: `fsync` on a folder is `EINVAL` there, and on some file systems it
/// is `ENOTSUP`. The rename inside the folder is atomic without it, so the answer of the system is not a failure.
pub fn sync_dir(path: &Path) -> Result<()> {
    let folder = File::open(path)
        .map_err(|error| UpdaterError::Io(format!("opening {}: {error}", path.display())))?;
    match folder.sync_all() {
        Ok(()) => Ok(()),
        Err(error) if is_not_supported(&error) => Ok(()),
        Err(error) => Err(UpdaterError::Io(format!("flushing {}: {error}", path.display()))),
    }
}

/// Whether the system says it does not support what was asked of it.
fn is_not_supported(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOTSUP))
}

/// Windows keeps this; a Unix system has no such folder.
pub fn local_app_data() -> Option<PathBuf> {
    None
}

/// Windows keeps this; a Unix system has no such folder.
pub fn program_files() -> Option<PathBuf> {
    None
}

/// Windows keeps this; a Unix system has no such folder.
pub fn program_files_x86() -> Option<PathBuf> {
    None
}

/// The AppImage that is running, when the program itself actually runs inside that AppImage's `$APPDIR`.
///
/// Child processes inherit `$APPIMAGE` and `$APPDIR` from any parent AppImage (for example an IDE, terminal,
/// or launcher packaged as an AppImage). Requiring `current_exe()` to reside inside `$APPDIR` and `$APPIMAGE`
/// to be an existing file prevents an unrelated parent AppImage from being mistaken for ShareX and overwritten.
pub fn appimage_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    own_appimage(std::env::var_os("APPIMAGE"), std::env::var_os("APPDIR"), &exe)
}

fn own_appimage(
    appimage: Option<std::ffi::OsString>,
    appdir: Option<std::ffi::OsString>,
    exe: &Path,
) -> Option<PathBuf> {
    let appimage = PathBuf::from(appimage?);
    let appdir = PathBuf::from(appdir?);
    if !appimage.is_absolute() || !appdir.is_absolute() {
        return None;
    }
    let appdir = appdir.canonicalize().ok()?;
    // The filesystem root holds every file, so it says nothing about where `exe` runs from.
    appdir.parent()?;
    let inside = exe.canonicalize().ok()?.starts_with(&appdir);
    (inside && appimage.metadata().ok()?.is_file()).then_some(appimage)
}

/// Whether the program runs inside a Flatpak.
pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Whether the program runs inside a Snap.
pub fn is_snap() -> bool {
    std::env::var_os("SNAP").is_some_and(|value| !value.is_empty())
}

/// The Apple team the running bundle is signed with.
///
/// Reads the Developer ID team from the running `.app` bundle at runtime via `codesign`; a build that is not
/// inside a bundle or is not signed with Developer ID has none, and may not swap its bundle.
pub fn macos_team_id() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().ok()?;
        macos_team_id_of(&crate::mode::bundle_of(&exe)?).ok().flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Whether the file or folder is a link.
///
/// A Unix system has links and nothing else, so the standard library is enough to know.
pub fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Whether the folder can be written by the user.
pub fn is_writable_dir(path: &Path) -> Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let metadata = std::fs::metadata(path)
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
    if !metadata.is_dir() {
        return Ok(false);
    }
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return Ok(false);
    };
    Ok(unsafe { libc::access(c_path.as_ptr(), libc::W_OK | libc::X_OK) == 0 })
}

/// Whether the folder may be written by anybody else as well.
///
/// Rejects world-writable folders (`0o002`), without rejecting standard Ubuntu/Fedora user-private-group folders
/// (`0o775` from `umask 0002`).
pub fn is_world_writable(path: &Path) -> Result<bool> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
    Ok(metadata.permissions().mode() & 0o002 != 0)
}

/// Whether the file or folder belongs to the user that runs the updater.
pub fn is_owned_by_user(path: &Path) -> Result<bool> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
    // The owner of the slot root has to be the user that runs the updater, or somebody else may write into it.
    Ok(metadata.uid() == unsafe { libc::geteuid() })
}

/// Whether the folder is on a mount that is read only.
///
/// Uses `statvfs` on both Linux and macOS so read-only DMGs and subdirectories under read-only mounts are caught.
pub fn is_read_only_mount(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) == 0 };
    ok && (stat.f_flag as u64 & libc::ST_RDONLY as u64) != 0
}

/// Starts the installer of a release.
///
/// The installer of Windows is a Windows program, so there is nothing to start here. The file is still checked
/// first, so that a file that is not the one expected is reported as such on every system.
pub fn launch_installer(path: &Path, expected_sha256: &crate::manifest::Digest) -> Result<()> {
    let mut file =
        File::open(path).map_err(|error| UpdaterError::Io(format!("opening {}: {error}", path.display())))?;
    crate::sys::check_digest_of_open_file(&mut file, path, expected_sha256)?;
    Err(UpdaterError::State("the installer of a release can only be started on Windows".into()))
}

/// The Authenticode signer of a program. Authenticode is a Windows thing.
pub fn authenticode_signer(path: &Path) -> Result<Option<crate::sys::AuthenticodeSigner>> {
    let _ = path;
    Err(UpdaterError::State("only Windows can verify an Authenticode signature".into()))
}

/// Exchanges two paths in one step.
///
/// Only macOS can do this. The other systems have no such call, and a swap there is two renames, which is why
/// the bundle of macOS is the only thing that uses it.
#[cfg(not(target_os = "macos"))]
pub fn rename_swap(a: &Path, b: &Path) -> Result<()> {
    let _ = (a, b);
    Err(UpdaterError::State("only macOS can exchange two paths in one step".into()))
}

/// Whether the bundle verifies with the codesign of macOS.
///
/// The tool is called by its own path and not by its name, so that the PATH of the user cannot put another
/// program in its place.
pub fn macos_verify_signature(app: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "--deep", "--verbose=2"])
            .arg(app)
            .output()
            .map_err(|error| UpdaterError::Io(format!("running codesign: {error}")))?;
        if !output.status.success() {
            return Err(UpdaterError::State(format!(
                "{} does not verify: {}",
                app.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err(UpdaterError::State("only macOS can verify the signature of a bundle".into()))
    }
}

/// Parses the Developer ID team identifier from `codesign -dv --verbose=4` output.
///
/// Requires both an `Authority=Developer ID Application:` line and a non-empty `TeamIdentifier=` (not `"not set"`).
#[cfg(any(target_os = "macos", test))]
fn parse_macos_developer_id_team(text: &str) -> Option<String> {
    let mut has_developer_id = false;
    let mut team_id = None;
    for line in text.lines() {
        if line.starts_with("Authority=Developer ID Application:") {
            has_developer_id = true;
        } else if let Some(team) = line.strip_prefix("TeamIdentifier=") {
            let team = team.trim();
            if !team.is_empty() && team != "not set" {
                team_id = Some(team.to_string());
            }
        }
    }
    if has_developer_id { team_id } else { None }
}

/// The Apple team the bundle is signed with.
///
/// The information is on the error stream of `codesign -dv`. Requires the command to succeed, an
/// `Authority=Developer ID Application:` line, and a `TeamIdentifier=` that is not `"not set"`.
pub fn macos_team_id_of(app: &Path) -> Result<Option<String>> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/codesign")
            .args(["-dv", "--verbose=4"])
            .arg(app)
            .output()
            .map_err(|error| UpdaterError::Io(format!("running codesign: {error}")))?;
        if !output.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&output.stderr);
        Ok(parse_macos_developer_id_team(&text))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err(UpdaterError::State("only macOS can tell the team of a bundle".into()))
    }
}

/// Whether the bundle is accepted by macOS Gatekeeper (notarized Developer ID).
///
/// Uses `/usr/bin/spctl` instead of `/usr/bin/xcrun stapler` so end-user Macs without Xcode Command Line Tools
/// do not trigger an interactive install dialog.
pub fn macos_verify_notarization(app: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/spctl")
            .args(["--assess", "--type", "execute", "--verbose"])
            .arg(app)
            .output()
            .map_err(|error| UpdaterError::Io(format!("running spctl: {error}")))?;
        if !output.status.success() {
            return Err(UpdaterError::State(format!(
                "{} is not accepted by Gatekeeper: {}",
                app.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err(UpdaterError::State("only macOS can tell whether a bundle is notarized".into()))
    }
}

/// Exchanges two paths in one step, with `renameatx_np`.
///
/// The two names are swapped in one step, so that a crash cannot leave the bundle half replaced. The call is
/// macOS 10.12 and later.
#[cfg(target_os = "macos")]
pub fn rename_swap(a: &Path, b: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    // The names are the ones of macOS: bytes with a zero at the end. A name with a zero in it is not a name.
    let first = CString::new(a.as_os_str().as_bytes())
        .map_err(|_| UpdaterError::State(format!("{} is not a name", a.display())))?;
    let second = CString::new(b.as_os_str().as_bytes())
        .map_err(|_| UpdaterError::State(format!("{} is not a name", b.display())))?;
    let result = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            first.as_ptr(),
            libc::AT_FDCWD,
            second.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if result != 0 {
        return Err(UpdaterError::Io(format!(
            "exchanging {} and {}: {}",
            a.display(),
            b.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_of_the_user_are_read() {
        assert!(local_app_data().is_none());
        assert!(program_files().is_none());
    }

    #[test]
    fn the_mode_of_a_file_is_read_back() {
        let folder = sharex_test_support::temp_dir("updater-sys");
        let file = folder.join("file");
        std::fs::write(&file, b"x").expect("the file is written");
        set_mode(&file, 0o600).expect("the mode is set");
        let metadata = std::fs::metadata(&file).expect("the file is read");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        assert!(is_owned_by_user(&file).expect("the owner is read"));
        set_mode(&folder, 0o775).expect("the mode is set");
        assert!(!is_world_writable(&folder).expect("0775 is not world writable"));
        set_mode(&folder, 0o777).expect("the mode is set");
        assert!(is_world_writable(&folder).expect("0777 is world writable"));
        set_mode(&folder, 0o755).expect("the mode is restored");
    }

    #[test]
    fn inherited_appimage_from_another_process_is_ignored() {
        let root = sharex_test_support::temp_dir("updater-appimage");
        let mount = root.join(".mount_ShareX");
        let other_mount = root.join(".mount_Other");
        std::fs::create_dir_all(mount.join("usr/bin")).expect("the mount is made");
        std::fs::create_dir_all(&other_mount).expect("the other mount is made");
        let exe_in_mount = mount.join("usr/bin/sharex");
        let native_exe = root.join("sharex");
        let sharex_appimage = root.join("ShareX.AppImage");
        let other_appimage = root.join("Other.AppImage");
        for file in [&exe_in_mount, &native_exe, &sharex_appimage, &other_appimage] {
            std::fs::write(file, b"").expect("the file is written");
        }

        // Running inside its own AppImage mount matches.
        assert_eq!(
            own_appimage(Some(sharex_appimage.clone().into()), Some(mount.clone().into()), &exe_in_mount),
            Some(sharex_appimage)
        );
        // A native program that inherits another AppImage's environment ignores it.
        assert_eq!(
            own_appimage(Some(other_appimage.clone().into()), Some(other_mount.into()), &native_exe),
            None
        );
        // APPIMAGE without APPDIR is ignored, and so is the filesystem root as APPDIR.
        assert_eq!(own_appimage(Some(other_appimage.clone().into()), None, &native_exe), None);
        assert_eq!(own_appimage(Some(other_appimage.into()), Some("/".into()), &native_exe), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn developer_id_team_requires_developer_id_authority() {
        let valid = "Authority=Developer ID Application: Example Corp (ABCDE12345)
TeamIdentifier=ABCDE12345
";
        assert_eq!(parse_macos_developer_id_team(valid).as_deref(), Some("ABCDE12345"));

        let apple_dev = "Authority=Apple Development: Dev (ABCDE12345)
TeamIdentifier=ABCDE12345
";
        assert_eq!(parse_macos_developer_id_team(apple_dev), None);

        let adhoc = "TeamIdentifier=not set
";
        assert_eq!(parse_macos_developer_id_team(adhoc), None);
    }
}
