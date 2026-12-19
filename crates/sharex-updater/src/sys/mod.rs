//! The parts of the updater that the system decides.
//!
//! Everything that is different between Windows, Linux and macOS lives here and nowhere else: the file modes, the
//! atomic rename, the folder of the user, the AppImage of the running program, the team the bundle is signed with.
//! The rest of the crate asks this module and does not know which system it is on.
//!
//! The rules are the ones of the security review of the updater:
//!
//! - The slot root is a real folder of the user: not a link, not world-writable, owned by the user.
//! - The state file is written with a temporary file in the same folder, flushed, renamed over the old one and the
//!   folder flushed again, so a crash leaves either the old state or the new one and never half of both.
//! - Files that are downloaded are private until they are installed.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
mod platform {
    pub use super::unix::*;
}

#[cfg(windows)]
mod platform {
    pub use super::windows::*;
}

pub use platform::*;

use crate::error::{Result, UpdaterError};
use crate::manifest::Digest;
use std::path::{Path, PathBuf};

/// The mode of a folder only the user may enter: the slot root.
pub const PRIVATE_DIR: u32 = 0o700;
/// The mode of a folder the user may enter and the system may read.
pub const SLOT_DIR: u32 = 0o755;
/// The mode of a file only the user may read: a download, the state file.
pub const PRIVATE_FILE: u32 = 0o600;
/// The mode of a file everybody may read: a model, a licence, a text file of the payload.
pub const DATA_FILE: u32 = 0o644;
/// The mode of a file the user may run.
pub const EXECUTABLE_FILE: u32 = 0o755;

/// The switches the installer of a release is started with.
///
/// The installer is silent, it closes the ShareX that is running and it starts it again when it is done, so
/// that the user does not have to do anything after asking for the update.
pub const WINDOWS_INSTALLER_SWITCHES: [&str; 3] = ["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"];

/// The name of the program of a slot, on this system.
pub fn slot_executable_name() -> &'static str {
    if cfg!(windows) { "sharex.exe" } else { "sharex" }
}

/// The name of the environment variable that holds the path of the launcher that started the program.
///
/// The launcher sets it for the program it starts, so that everything in ShareX that has to point at a stable
/// path points at the launcher and not at the copy in the slot.
pub const LAUNCHER_PATH_ENV: &str = "SHAREX_LAUNCHER_PATH";

/// The name of the environment variable that holds the root of the slots.
pub const SLOT_ROOT_ENV: &str = "SHAREX_SLOT_ROOT";

/// The name of the environment variable that holds the slot that is running.
pub const ACTIVE_SLOT_ENV: &str = "SHAREX_ACTIVE_SLOT";

/// Creates a folder with the given mode.
pub fn create_dir_with_mode(path: &Path, mode: u32) -> Result<()> {
    match std::fs::create_dir(path) {
        Ok(()) => {
            set_mode(path, mode)?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = symlink_metadata(path)?;
            if !metadata.is_dir() {
                return Err(UpdaterError::Io(format!("{} is not a folder", path.display())));
            }
            Ok(())
        }
        Err(error) => Err(UpdaterError::Io(format!("creating {}: {error}", path.display()))),
    }
}

/// Creates a folder and every folder above it that is missing, with the given mode.
///
/// Stops as soon as it reaches a folder that already exists (or the filesystem root), so it never calls
/// `create_dir` on `C:\` on Windows (which returns AccessDenied) or walks past an existing folder into a
/// system symlink such as `/var` on macOS.
pub fn create_dir_all_with_mode(path: &Path, mode: u32) -> Result<()> {
    if path.as_os_str().is_empty() || path.parent().is_none() {
        return Ok(());
    }
    if let Some(metadata) = symlink_metadata_or_none(path)? {
        if metadata.is_dir() {
            return Ok(());
        }
        return Err(UpdaterError::Io(format!("{} is not a folder", path.display())));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_dir_all_with_mode(parent, mode)?;
    }
    create_dir_with_mode(path, mode)
}

/// Creates a file that only the user may read, and fails when it is already there.
pub fn create_private_file(path: &Path) -> Result<std::fs::File> {
    let file = platform::open_private(path)?;
    file.sync_all()
        .map_err(|error| UpdaterError::Io(format!("flushing {}: {error}", path.display())))?;
    Ok(file)
}

/// Creates a file that only the user may read, and fails when it is already there.
///
/// The file is not flushed here: the caller writes it and flushes it when it is whole.
pub fn create_file(path: &Path) -> Result<std::fs::File> {
    platform::open_private(path)
}

/// Whether a file of the payload is a program and may be run.
///
/// On Unix a program has no name with a dot in it, on Windows it ends with the .exe suffix.
pub fn is_executable_name(name: &str) -> bool {
    if cfg!(windows) {
        name.to_ascii_lowercase().ends_with(".exe")
    } else {
        !name.contains('.')
    }
}

/// Checks that a path itself is not a link or junction.
///
/// System-owned ancestors above the slot root (such as `/home -> /var/home` on immutable Linux or
/// `/var -> /private/var` on macOS) are not rejected here; only the slot root itself and paths inside it are
/// checked. On Windows a junction is a link as well, and the standard library does not call it one, so the
/// attributes of the file are read there too.
pub fn assert_no_symlink_components(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || platform::is_reparse_point(&metadata) {
                return Err(UpdaterError::State(format!("{} is a link", path.display())));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(UpdaterError::Io(format!("reading {}: {error}", path.display()))),
    }
}

/// Checks that `root` itself and every component of `relative` inside `root` are not links or junctions.
pub fn assert_no_symlink_under(root: &Path, relative: &Path) -> Result<()> {
    assert_no_symlink_components(root)?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        assert_no_symlink_components(&current)?;
    }
    Ok(())
}


/// The path of the program that is running.
///
/// On Linux an AppImage is mounted while it runs, so the path of the running binary is inside the mount and not the
/// file the user has. The file itself is named by the APPIMAGE variable of the environment.
pub fn current_executable() -> Result<PathBuf> {
    if let Some(appimage) = appimage_path() {
        return Ok(appimage);
    }
    std::env::current_exe().map_err(|error| UpdaterError::Io(format!("reading the running program: {error}")))
}

/// The folder of the user, or nothing when the system does not say.
pub fn home_dir() -> Option<PathBuf> {
    platform::home_dir()
}

/// The folder where the system keeps the data of the user, or nothing.
pub fn xdg_data_home() -> Option<PathBuf> {
    platform::xdg_data_home()
}

/// The folder of the local data of the user on Windows, or nothing on the other systems.
pub fn local_app_data() -> Option<PathBuf> {
    platform::local_app_data()
}

/// The folder Windows keeps its programs in, or nothing on the other systems.
pub fn program_files() -> Option<PathBuf> {
    platform::program_files()
}

/// The 32-bit Program Files folder on Windows, or nothing on the other systems.
pub fn program_files_x86() -> Option<PathBuf> {
    platform::program_files_x86()
}

/// The AppImage that is running, or nothing when the program is not an AppImage.
pub fn appimage_path() -> Option<PathBuf> {
    platform::appimage_path()
}

/// Whether the program runs inside a Flatpak.
pub fn is_flatpak() -> bool {
    platform::is_flatpak()
}

/// Whether the program runs inside a Snap.
pub fn is_snap() -> bool {
    platform::is_snap()
}

/// The Apple team the bundle is signed with, or nothing when the bundle is not signed with Developer ID.
pub fn macos_team_id() -> Option<String> {
    platform::macos_team_id()
}

/// Whether the folder can be written by the user.
pub fn is_writable_dir(path: &Path) -> Result<bool> {
    platform::is_writable_dir(path)
}

/// Whether the folder may be written by anybody else as well.
pub fn is_world_writable(path: &Path) -> Result<bool> {
    platform::is_world_writable(path)
}

/// Whether the folder is on a mount that is read only.
pub fn is_read_only_mount(path: &Path) -> bool {
    platform::is_read_only_mount(path)
}

/// Whether the file or folder belongs to the user that runs the updater.
pub fn is_owned_by_user(path: &Path) -> Result<bool> {
    platform::is_owned_by_user(path)
}

/// The metadata of a path without following a link.
pub fn symlink_metadata(path: &Path) -> Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path).map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))
}

/// The metadata of a path without following a link, or nothing when the path is not there.
///
/// The kind of the error is asked about and not the words of its message: Windows says "The system cannot find the
/// file specified." and Linux says "No such file or directory (os error 2)", so a message that is looked for is a
/// message that is wrong on the next system.
pub fn symlink_metadata_or_none(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(UpdaterError::Io(format!("reading {}: {error}", path.display()))),
    }
}

/// Sets the mode of a file or a folder.
pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    platform::set_mode(path, mode)
}

/// Makes a file of the payload readable by everybody.
pub fn set_data_permissions(path: &Path) -> Result<()> {
    set_mode(path, DATA_FILE)
}

/// Makes a file of the payload runnable by the user.
pub fn set_executable_permissions(path: &Path) -> Result<()> {
    set_mode(path, EXECUTABLE_FILE)
}

/// Renames a file over another one. On Windows this replaces the old file.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to)
        .map_err(|error| UpdaterError::Io(format!("renaming {} to {}: {error}", from.display(), to.display())))
}

/// Flushes a folder, so that a rename inside it survives a crash.
pub fn sync_dir(path: &Path) -> Result<()> {
    platform::sync_dir(path)
}

/// Removes a folder and everything in it.
pub fn remove_dir_all(path: &Path) -> Result<()> {
    std::fs::remove_dir_all(path).map_err(|error| UpdaterError::Io(format!("removing {}: {error}", path.display())))
}

/// Starts the installer of a release with the switches that keep it quiet, when its bytes are the ones expected.
///
/// The path of the installer is absolute, so that the installer of another program in the folder of the programs
/// is never the one that runs. The file is hashed through a handle that is kept open: on Windows that handle
/// refuses every write and delete until the installer has started, so the bytes that were checked are the bytes
/// that run.
pub fn launch_installer(path: &Path, expected_sha256: &Digest) -> Result<()> {
    platform::launch_installer(path, expected_sha256)
}

/// The SHA-256 digest of everything `reader` gives, hashed as it is read.
pub(crate) fn digest_of_reader(reader: &mut impl std::io::Read) -> std::io::Result<Digest> {
    use sha2::Digest as _;

    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..n]);
    }
    Ok(Digest::from_bytes(hasher.finalize().into()))
}

/// Checks that the bytes of an open file are the ones expected.
///
/// The file is read through the handle that is given, not opened again by its name, so that the bytes that are
/// hashed are the ones of the file the caller holds.
pub(crate) fn check_digest_of_open_file(file: &mut std::fs::File, path: &Path, expected: &Digest) -> Result<()> {
    let digest = digest_of_reader(file)
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
    if &digest != expected {
        return Err(UpdaterError::Digest(format!(
            "{} hashes to {digest}, and not to {expected}",
            path.display()
        )));
    }
    Ok(())
}

/// Who signed a program with Authenticode: the subject and the issuer of the certificate it was signed with, as
/// X.500 names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticodeSigner {
    /// The publisher the certificate was issued to.
    pub subject: String,
    /// The authority that issued the certificate.
    pub issuer: String,
}

/// The signer of a Windows program, when its Authenticode signature verifies.
///
/// A program that carries no signature at all is `None`; a program whose signature does not verify (a changed
/// file, a certificate Windows does not trust) is an error. Only Windows can tell, and the other systems refuse.
pub fn authenticode_signer(path: &Path) -> Result<Option<AuthenticodeSigner>> {
    platform::authenticode_signer(path)
}

/// Requires `target` to carry the same Authenticode signer (subject and issuer) as the reference executable.
///
/// If `reference_signer` is `None` (an unsigned developer build), any `target_signer` is allowed. If
/// `reference_signer` is `Some`, `target_signer` must match both subject and issuer; renewed certificates from the
/// same CA for the same publisher keep the same subject and issuer.
pub fn require_same_signer(
    target: &Path,
    reference_label: &str,
    reference_signer: Option<&AuthenticodeSigner>,
    target_signer: Option<&AuthenticodeSigner>,
) -> Result<()> {
    let Some(expected) = reference_signer else {
        return Ok(());
    };
    match target_signer {
        Some(signer) if signer == expected => Ok(()),
        Some(signer) => Err(UpdaterError::State(format!(
            "{} is signed by {} (issued by {}), and not by {} (issued by {}) like {reference_label}",
            target.display(),
            signer.subject,
            signer.issuer,
            expected.subject,
            expected.issuer
        ))),
        None => Err(UpdaterError::State(format!(
            "{} is not signed, and {reference_label} is",
            target.display()
        ))),
    }
}

/// Exchanges two paths in one step.
///
/// Only macOS can do this: `renameatx_np` with `RENAME_SWAP` swaps the two names without a moment in which
/// one of them is missing. The other systems have no such call and refuse.
pub fn rename_swap(a: &Path, b: &Path) -> Result<()> {
    platform::rename_swap(a, b)
}

/// Whether the bundle of macOS verifies with the codesign of macOS.
pub fn macos_verify_signature(app: &Path) -> Result<()> {
    platform::macos_verify_signature(app)
}

/// The Apple team the bundle is signed with, when it is signed with Developer ID.
///
/// An ad hoc bundle has no team: the answer is `None`, and the caller does not replace it.
pub fn macos_team_id_of(app: &Path) -> Result<Option<String>> {
    platform::macos_team_id_of(app)
}

/// Whether the bundle of macOS is notarized: the stapler says so.
pub fn macos_verify_notarization(app: &Path) -> Result<()> {
    platform::macos_verify_notarization(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer(subject: &str, issuer: &str) -> AuthenticodeSigner {
        AuthenticodeSigner {
            subject: subject.to_string(),
            issuer: issuer.to_string(),
        }
    }

    #[test]
    fn signed_running_program_requires_installer_with_same_signer() {
        let installer = Path::new("ShareX-0.4.0-setup-x64.exe");
        let publisher = signer("CN=ShareX, O=ShareX", "CN=Trusted Signing CA, O=Microsoft");

        // Renewed certificate with the same subject and issuer is accepted.
        let renewed = signer("CN=ShareX, O=ShareX", "CN=Trusted Signing CA, O=Microsoft");
        assert!(require_same_signer(installer, "the running program", Some(&publisher), Some(&renewed)).is_ok());

        // Different publisher subject is refused.
        let other_subject = signer("CN=Mallory, O=Mallory", "CN=Trusted Signing CA, O=Microsoft");
        let err = require_same_signer(installer, "the running program", Some(&publisher), Some(&other_subject))
            .expect_err("different publisher must be refused");
        assert!(err.to_string().contains("like the running program"), "{err}");

        // Different issuer CA is refused.
        let other_issuer = signer("CN=ShareX, O=ShareX", "CN=Untrusted CA, O=Elsewhere");
        assert!(require_same_signer(installer, "the running program", Some(&publisher), Some(&other_issuer)).is_err());

        // Unsigned installer is refused when the running copy is signed.
        let err = require_same_signer(installer, "the running program", Some(&publisher), None)
            .expect_err("unsigned installer must be refused");
        assert!(err.to_string().contains("is not signed"), "{err}");
    }

    #[test]
    fn unsigned_dev_build_allows_installer_regardless_of_signer() {
        let installer = Path::new("ShareX-0.4.0-setup-x64.exe");
        let someone = signer("CN=Someone, O=Someone", "CN=Some CA, O=Some CA");
        assert!(require_same_signer(installer, "the running program", None, None).is_ok());
        assert!(require_same_signer(installer, "the running program", None, Some(&someone)).is_ok());
    }
}
