//! Putting a new version in place: the slot swap, the Windows installer, the AppImage and the macOS bundle.
//!
//! There are four ways to install a release, and the same rules hold for all of them:
//!
//! - The bytes are checked against the digest of the release before anything is written.
//! - The new files are written next to the old ones and put in place with a rename, so that a crash never
//!   leaves half of a version behind.
//! - The old files are kept until the new ones are proved to work: the slot that is left over is taken away at
//!   the next start, the AppImage keeps a `.prev` file, and the bundle of macOS is exchanged in one step.
//!
//! Nothing here starts a program except the installer of Windows, which the user asked for.

use crate::error::{Result, UpdaterError};
use crate::extract::{self, ArchiveFormat, Budget, ExtractedFile};
use crate::release::{Asset, Digest};
use crate::slots::{Slot, SlotStore};
use crate::sys;
use std::io::Write;
use std::path::{Path, PathBuf};

/// What was put in a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedSlot {
    /// The slot the new payload is in.
    pub slot: Slot,
    /// The version of the new payload.
    pub version: String,
    /// The program of the slot.
    pub exe_path: PathBuf,
    /// What the program must hash to.
    pub exe_sha256: Digest,
}

/// Puts a release into the slot that is not running.
///
/// The payload is checked against the digest of the release, unpacked into a folder that was just made inside the slot
/// root, and that folder is renamed over the slot that is not running. The state file then says that the new
/// payload waits to be tried, with the digest of its program, so that the launcher starts it and rolls back
/// when it fails twice.
///
/// The slot that is running is never touched: a program that is running cannot be replaced on Windows.
pub fn stage_into_inactive_slot(
    store: &SlotStore,
    version: &str,
    asset: &Asset,
    archive_bytes: &[u8],
) -> Result<StagedSlot> {
    // The bytes are what the release says they are, before anything is unpacked.
    asset.verify(archive_bytes)?;
    let format = ArchiveFormat::from_file_name(&asset.name).ok_or_else(|| {
        UpdaterError::Archive(format!("{} is not an archive this build can unpack", asset.name))
    })?;

    // Loading the state checks the root (not a link, not writable by others, the user's own) before anything is
    // written into it.
    let mut state = store.load()?;

    let (staging, extracted) = extract::extract_into_staging(archive_bytes, format, store.root(), &Budget::default())?;

    // The program of the slot is either at the top of the payload (`sharex` / `sharex.exe`) or inside the
    // Linux tarball layout (`ShareX-*-linux-*/app/sharex`).
    let Some(program) = find_slot_program(&extracted.files) else {
        let _ = sys::remove_dir_all(&staging);
        return Err(UpdaterError::Archive(format!(
            "the payload does not hold {}",
            sys::slot_executable_name()
        )));
    };

    // The slot that is not running takes the new payload.
    let slot = state.active.other();
    let target = store.slot_dir(slot);
    if !store.slot_is_free(slot)? {
        let _ = sys::remove_dir_all(&staging);
        return Err(UpdaterError::State(format!(
            "{} holds files that are not ShareX's",
            target.display()
        )));
    }

    if let Err(error) = swap_directory(&staging, &target, store.root()) {
        let _ = sys::remove_dir_all(&staging);
        return Err(error);
    }

    // The state says the new payload waits to be tried.
    let exe_rel_path = if program.path == sys::slot_executable_name() {
        None
    } else {
        Some(program.path.as_str())
    };
    store.stage_complete_with_path(
        &mut state,
        slot,
        version,
        program.sha256,
        exe_rel_path,
    )?;
    let exe_path = store.executable_path(slot, exe_rel_path)?;

    Ok(StagedSlot {
        slot,
        version: version.to_string(),
        exe_path,
        exe_sha256: program.sha256,
    })
}

/// Finds the executable entry in a slot payload: either directly at the top of the slot or inside
/// `<dir>/app/<exe>` (the Linux release tarball layout).
fn find_slot_program(files: &[ExtractedFile]) -> Option<&ExtractedFile> {
    let exe = sys::slot_executable_name();
    if let Some(top) = files.iter().find(|file| file.path == exe) {
        return Some(top);
    }
    let suffix = format!("/app/{exe}");
    files.iter().find(|file| {
        file.path
            .strip_suffix(&suffix)
            .is_some_and(|prefix| !prefix.is_empty() && !prefix.contains('/'))
    })
}

/// Puts a folder in the place of another one, with a rename.
///
/// The old folder is moved out of the way first, so that the rename is over a name that is not there: a rename
/// over a folder that is there fails on Windows. When the second rename fails, the old folder is put back, so
/// that the slot is never left empty.
fn swap_directory(staging: &Path, target: &Path, root: &Path) -> Result<()> {
    let old = root.join(format!(".old-{}", sys::unique_suffix()));
    let had_old = sys::symlink_metadata_or_none(target)?.is_some();
    if had_old {
        sys::rename(target, &old)?;
    }
    if let Err(error) = sys::rename(staging, target) {
        if had_old {
            let _ = sys::rename(&old, target);
        }
        return Err(error);
    }
    if had_old {
        let _ = sys::remove_dir_all(&old);
    }
    sys::sync_dir(root)
}

/// Writes the installer of a release into the folder of the updates of Windows.
///
/// The installer is a file the user may run, so it is checked against the release first: the digest and the
/// size it has are the ones the release says. It is written to a file of its own in the same folder
/// and renamed over the old one, so that the folder never holds half of an installer.
///
/// The folder is the updates folder in the local data of the user: the user may write there, and the
/// installer asks for the rights it needs when it runs.
pub fn prepare_windows_installer(
    updates_dir: &Path,
    asset: &Asset,
    exe_bytes: &[u8],
) -> Result<PathBuf> {
    asset.verify(exe_bytes)?;
    let path = updates_dir.join(plain_file_name(&asset.name)?);
    sys::create_dir_all_with_mode(updates_dir, sys::PRIVATE_DIR)?;

    write_file_atomically(&path, exe_bytes, sys::DATA_FILE)?;
    remove_other_installers(updates_dir, &path);
    Ok(path)
}

/// Deletes the installers of earlier releases from the updates folder, which would otherwise keep one of about a
/// hundred megabytes for every update. One that can't be deleted (it is running) goes with the next update.
fn remove_other_installers(updates_dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(updates_dir) else { return };
    for path in entries.flatten().map(|entry| entry.path()) {
        let is_installer = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_installer_file_name);
        if is_installer && path != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Whether `name` matches a ShareX Windows installer from Phase 1 (`ShareX-*-setup-*.exe`), Phase 2
/// (`ShareX-*-windows-*-setup.exe`), or legacy (`ShareX-*-setup.exe`).
fn is_installer_file_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("ShareX-").and_then(|s| s.strip_suffix(".exe")) else {
        return false;
    };
    if let Some(prefix) = rest.strip_suffix("-setup") {
        if let Some((version, arch)) = prefix.split_once("-windows-") {
            return !version.is_empty() && !arch.is_empty();
        }
        return !prefix.is_empty();
    }
    rest.split_once("-setup-")
        .is_some_and(|(version, arch)| !version.is_empty() && !arch.is_empty())
}

/// The name of an installer, when it is a plain file name: nothing the release says can name a file outside the updates
/// folder.
fn plain_file_name(name: &str) -> Result<&str> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    if name.starts_with("ShareX-") && name.bytes().all(plain) {
        Ok(name)
    } else {
        Err(UpdaterError::NotForUs(format!("not the name of an installer: {name:?}")))
    }
}

/// Starts the installer of a release.
///
/// The switches make the installer silent, close the ShareX that is running and start it again when it is
/// done. The path of the installer is absolute, so that the installer of another program in the folder of the
/// programs is never the one that runs.
///
/// The file is hashed again right before it is started, and on Windows its Authenticode signer must match the
/// running program's signer (unsigned dev builds are allowed): the file that is in the folder is the one that runs,
/// and it may have been changed since the download was checked. The hash, signer check, and start happen while the
/// handle stays locked against writes and deletes until the installer has started.
pub fn launch_windows_installer(path: &Path, expected_sha256: &Digest) -> Result<()> {
    sys::launch_installer(path, expected_sha256)
}

/// Puts a new AppImage in the place of the old one.
///
/// The new file is written next to the old one, in the same folder, so that the rename over it is on the same
/// file system and is atomic. The old file is kept as a `.prev` file, preserving any existing `.prev` backup as
/// `.prev-kept` until the swap succeeds so a failed swap rolls back cleanly. The path of the AppImage does not
/// change, so desktop entries and PATH keep working.
///
/// The swap is refused when `current_appimage` is missing, not a regular file, or a symlink; when any swap
/// sidecar path (`.new`, `.prev`, `.prev-kept`) is a symlink; or when the folder is unwritable, on a read-only
/// mount, world-writable, or not owned by the current user.
pub fn swap_linux_appimage(current_appimage: &Path, verified_bytes: &[u8]) -> Result<PathBuf> {
    let folder = current_appimage
        .parent()
        .ok_or_else(|| UpdaterError::State(format!("{} has no folder", current_appimage.display())))?;
    let name = current_appimage
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| UpdaterError::State(format!("{} has no name", current_appimage.display())))?;

    let Some(metadata) = sys::symlink_metadata_or_none(current_appimage)? else {
        return Err(UpdaterError::State(format!(
            "{} does not exist and cannot be replaced",
            current_appimage.display()
        )));
    };
    if sys::is_reparse_point(&metadata) {
        return Err(UpdaterError::State(format!(
            "{} is a link and is not replaced",
            current_appimage.display()
        )));
    }
    if !metadata.is_file() {
        return Err(UpdaterError::State(format!(
            "{} is not a regular file and is not replaced",
            current_appimage.display()
        )));
    }
    if !sys::is_writable_dir(folder)? || sys::is_read_only_mount(folder) {
        return Err(UpdaterError::State(format!(
            "the folder {} of the AppImage cannot be written",
            folder.display()
        )));
    }
    if sys::is_world_writable(folder)? {
        return Err(UpdaterError::State(format!(
            "the folder {} of the AppImage may be written by other users",
            folder.display()
        )));
    }
    if !sys::is_owned_by_user(folder)? {
        return Err(UpdaterError::State(format!(
            "the folder {} of the AppImage belongs to another user",
            folder.display()
        )));
    }

    let new_path = folder.join(format!("{name}.new"));
    let prev_path = folder.join(format!("{name}.prev"));
    let kept_prev_path = folder.join(format!("{name}.prev-kept"));
    for path in [&new_path, &prev_path, &kept_prev_path] {
        if sys::symlink_metadata_or_none(path)?.is_some_and(|m| sys::is_reparse_point(&m)) {
            return Err(UpdaterError::State(format!(
                "{} is a link and cannot be used during update",
                path.display()
            )));
        }
    }

    write_file_atomically(&new_path, verified_bytes, sys::EXECUTABLE_FILE)?;

    // The old file becomes the .prev file, and the new one takes its place. The .prev file that was there is
    // only taken away when the new file is in place, so that a swap that fails leaves the last good backup
    // where it is.
    let had_prev = sys::symlink_metadata_or_none(&prev_path)?.is_some();
    if had_prev {
        let _ = std::fs::remove_file(&kept_prev_path);
        if let Err(error) = sys::rename(&prev_path, &kept_prev_path) {
            let _ = std::fs::remove_file(&new_path);
            return Err(error);
        }
    }
    if let Err(error) = sys::rename(current_appimage, &prev_path) {
        if had_prev {
            let _ = sys::rename(&kept_prev_path, &prev_path);
        }
        let _ = std::fs::remove_file(&new_path);
        return Err(error);
    }
    if let Err(error) = sys::rename(&new_path, current_appimage) {
        let _ = sys::rename(&prev_path, current_appimage);
        if had_prev {
            let _ = sys::rename(&kept_prev_path, &prev_path);
        }
        let _ = std::fs::remove_file(&new_path);
        return Err(error);
    }
    if had_prev {
        let _ = std::fs::remove_file(&kept_prev_path);
    }
    sys::sync_dir(folder)?;
    Ok(prev_path)
}

/// Puts a new bundle of macOS in the place of the old one.
///
/// Both bundles must verify with `codesign --verify --strict --deep`. When the installed bundle is signed with
/// Developer ID (`expected_team_id` is `Some`), the new bundle must carry the exact same Developer ID team and
/// pass Gatekeeper notarization (`spctl --assess`). Ad-hoc signed builds (where both `expected_team_id` and the
/// installed bundle have no Developer ID team) still verify their code signature integrity and SHA-256 release
/// digest before swapping.
///
/// The two bundles are exchanged in one step with `renameatx_np`, so that there is no moment in which one of
/// them is missing.
pub fn swap_macos_bundle(
    current_app: &Path,
    staged_app: &Path,
    expected_team_id: Option<&str>,
) -> Result<()> {
    if sys::is_reparse_point(&sys::symlink_metadata(current_app)?) {
        return Err(UpdaterError::State(format!(
            "{} is a link and is not replaced",
            current_app.display()
        )));
    }
    if sys::is_reparse_point(&sys::symlink_metadata(staged_app)?) {
        return Err(UpdaterError::State(format!(
            "{} is a link and is not swapped in",
            staged_app.display()
        )));
    }
    let folder = current_app
        .parent()
        .ok_or_else(|| UpdaterError::State(format!("{} has no folder", current_app.display())))?;
    if !sys::is_writable_dir(folder)? || sys::is_read_only_mount(folder) {
        return Err(UpdaterError::State(format!(
            "the folder {} of the bundle cannot be written",
            folder.display()
        )));
    }
    if sys::is_world_writable(folder)? {
        return Err(UpdaterError::State(format!(
            "the folder {} of the bundle may be written by other users",
            folder.display()
        )));
    }

    sys::macos_verify_signature(current_app)?;
    let installed_team = sys::macos_team_id_of(current_app)?;

    sys::macos_verify_signature(staged_app)?;
    let new_team = sys::macos_team_id_of(staged_app)?;

    let require_notarization = require_macos_signing_continuity(
        expected_team_id,
        installed_team.as_deref(),
        new_team.as_deref(),
    )?;
    if require_notarization {
        sys::macos_verify_notarization(staged_app)?;
    }

    sys::rename_swap(current_app, staged_app)?;
    sys::sync_dir(folder)?;
    Ok(())
}

/// Checks Developer ID signing continuity between the installed and staged macOS bundles.
///
/// Returns `Ok(true)` when the installed or staged bundle is signed with Developer ID and Gatekeeper
/// notarization must be verified, or `Ok(false)` when both bundles are ad-hoc signed.
fn require_macos_signing_continuity(
    expected_team_id: Option<&str>,
    installed_team: Option<&str>,
    new_team: Option<&str>,
) -> Result<bool> {
    let expected = expected_team_id.filter(|team| !team.is_empty());
    let installed = installed_team.filter(|team| !team.is_empty());
    let new_team = new_team.filter(|team| !team.is_empty());
    match (expected, installed) {
        (Some(expected), Some(installed)) if installed == expected => {
            if new_team != Some(expected) {
                return Err(UpdaterError::State(match new_team {
                    Some(team) => format!("the new bundle is signed by {team}, not by {expected}"),
                    None => "the new bundle is not signed with Developer ID".to_string(),
                }));
            }
            Ok(true)
        }
        (Some(expected), Some(installed)) => Err(UpdaterError::State(format!(
            "the installed bundle is signed by {installed}, not by {expected}"
        ))),
        (Some(_), None) => Err(UpdaterError::State(
            "the installed bundle is not signed with Developer ID, so it is not replaced".to_string(),
        )),
        (None, Some(installed)) => Err(UpdaterError::State(format!(
            "the installed bundle is signed by {installed}, refusing to replace it without a matching Developer ID team"
        ))),
        (None, None) => Ok(new_team.is_some()),
    }
}

/// Writes bytes to a file, whole or not at all.
///
/// The bytes go to a file of their own in the same folder, are flushed, and are then renamed over the file
/// that is there. A crash leaves the old file or the new one, never half of either.
pub fn write_file_atomically(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| UpdaterError::State(format!("{} has no folder", path.display())))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| UpdaterError::State(format!("{} has no name", path.display())))?;
    let temp = folder.join(format!(".{name}.new-{}", sys::unique_suffix()));

    let result = (|| -> Result<()> {
        let mut file = sys::create_file(&temp)?;
        file.write_all(bytes)
            .map_err(|error| UpdaterError::Io(format!("writing {}: {error}", temp.display())))?;
        file.sync_all()
            .map_err(|error| UpdaterError::Io(format!("flushing {}: {error}", temp.display())))?;
        drop(file);
        sys::set_mode(&temp, mode)?;
        sys::rename(&temp, path)?;
        sys::sync_dir(folder)
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root of the tests, made fresh.
    fn root(name: &str) -> SlotStore {
        let path = sharex_test_support::temp_dir(format!("updater-swap-{name}"));
        let path = path.canonicalize().unwrap_or(path);
        crate::test_support::make_private(&path);
        SlotStore::new(path)
    }

    /// The digest of some bytes.
    fn digest(bytes: &[u8]) -> Digest {
        Digest::of(bytes)
    }

    /// An asset of a release.
    fn asset(name: &str, bytes: &[u8]) -> Asset {
        Asset {
            name: name.to_string(),
            size: bytes.len() as u64,
            sha256: Some(digest(bytes)),
        }
    }

    /// A gzipped tarball with the given files.
    fn tarball(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, path, *bytes)
                .expect("the file is added to the tarball");
        }
        let archive = builder.into_inner().expect("the tarball is made");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&archive).expect("the tarball is compressed");
        encoder.finish().expect("the compression is finished")
    }

    #[test]
    fn a_payload_is_put_in_the_slot_that_is_not_running() {
        let store = root("stage");
        let program = b"the new program";
        let archive = tarball(&[(sys::slot_executable_name(), program)]);
        let payload = asset("payload.tar.gz", &archive);

        let staged = stage_into_inactive_slot(&store, "0.3.0", &payload, &archive).expect("the payload is staged");
        assert_eq!(staged.slot, Slot::B, "the slot that is not running takes it");
        assert_eq!(staged.version, "0.3.0");
        assert_eq!(staged.exe_sha256, digest(program));

        // The program is in the slot, with its bytes.
        let path = store.executable_of(Slot::B);
        assert_eq!(std::fs::read(&path).expect("the program is read"), program);

        // The state says the new payload waits to be tried, with its digest.
        let state = store.load().expect("the state is read");
        let pending = state.pending.as_ref().expect("the payload waits");
        assert_eq!(pending.slot, Slot::B);
        assert_eq!(pending.exe_sha256, digest(program));
        assert_eq!(state.active, Slot::A, "the running slot did not change");
    }

    #[test]
    fn a_slot_folder_of_somebody_else_takes_no_update() {
        let store = root("stage-foreign");
        let theirs = store.slot_dir(Slot::B).join("notes.txt");
        std::fs::create_dir_all(store.slot_dir(Slot::B)).expect("the folder is made");
        std::fs::write(&theirs, b"mine").expect("the file is written");
        let program = b"the new program";
        let archive = tarball(&[(sys::slot_executable_name(), program)]);
        let payload = asset("payload.tar.gz", &archive);

        let error = stage_into_inactive_slot(&store, "0.3.0", &payload, &archive)
            .expect_err("the folder is not ours");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
        assert_eq!(std::fs::read(&theirs).expect("still there"), b"mine");
    }

    #[test]
    fn a_payload_that_is_not_the_one_of_the_release_is_refused() {
        let store = root("stage-bad");
        let program = b"the new program";
        let archive = tarball(&[(sys::slot_executable_name(), program)]);
        let payload = asset("payload.tar.gz", &archive);

        let mut other = payload;
        other.sha256 = Some(digest(b"something else"));
        let error = stage_into_inactive_slot(&store, "0.3.0", &other, &archive)
            .expect_err("the payload is not the one of the release");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        assert!(!store.slot_dir(Slot::B).exists(), "nothing was written");
    }

    #[test]
    fn a_payload_without_a_program_is_refused() {
        let store = root("stage-no-program");
        let archive = tarball(&[("readme.txt", b"hello")]);
        let payload = asset("payload.tar.gz", &archive);
        let error = stage_into_inactive_slot(&store, "0.3.0", &payload, &archive)
            .expect_err("the payload holds no program");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
        assert_eq!(std::fs::read_dir(store.root()).expect("the root is read").count(), 0, "nothing is left behind");
    }

    #[test]
    fn the_installer_of_windows_is_written_with_its_name() {
        let folder = root("installer").root().join("updates");
        let installer = b"the installer";
        let setup = asset("ShareX-0.3.0-windows-x64-setup.exe", installer);

        std::fs::create_dir_all(&folder).expect("the folder is made");
        let (earlier, other) = (folder.join("ShareX-0.2.0-windows-x64-setup.exe"), folder.join("notes.txt"));
        std::fs::write(&earlier, b"an earlier installer").expect("an earlier installer is there");
        std::fs::write(&other, b"something else").expect("another file is there");

        let path = prepare_windows_installer(&folder, &setup, installer)
            .expect("the installer is written");
        assert!(!earlier.exists() && other.exists(), "only the earlier installer goes");
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("ShareX-0.3.0-windows-x64-setup.exe")
        );
        assert_eq!(std::fs::read(&path).expect("the installer is read"), installer);

        // An installer that is not the one of the release is not written.
        let mut other = setup;
        other.sha256 = Some(digest(b"something else"));
        let error = prepare_windows_installer(&folder, &other, installer)
            .expect_err("the installer is not the one of the release");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn phase1_and_phase2_installers_clean_up_each_other_without_touching_unrelated_files() {
        let folder = root("installer-cleanup").root().join("updates");
        std::fs::create_dir_all(&folder).expect("the folder is made");

        let unrelated = [
            folder.join("notes.txt"),
            folder.join("other-0.5.0-setup-x64.exe"),
            folder.join("ShareX-0.5.0-helper.exe"),
            folder.join("ShareX-0.5.0-setup-x64.exe.sig"),
            folder.join("ShareX-0.5.0-portable-x64.zip"),
            folder.join("ShareX-0.5.0-windows--setup.exe"),
        ];
        for file in &unrelated {
            std::fs::write(file, b"keep me").expect("unrelated file is written");
        }

        // Phase 1 cleans up earlier Phase 1, Phase 2, and legacy installers.
        let old_phase1 = folder.join("ShareX-0.4.0-setup-x64.exe");
        let old_phase2 = folder.join("ShareX-0.3.0-windows-x64-setup.exe");
        let old_legacy = folder.join("ShareX-0.2.0-setup.exe");
        for file in [&old_phase1, &old_phase2, &old_legacy] {
            std::fs::write(file, b"old installer").expect("old installer is written");
        }

        let phase1_bytes = b"phase 1 installer";
        let phase1_asset = asset("ShareX-0.5.0-setup-x64.exe", phase1_bytes);
        let phase1_path = prepare_windows_installer(&folder, &phase1_asset, phase1_bytes)
            .expect("phase 1 installer is written");
        assert!(phase1_path.exists());
        for file in [&old_phase1, &old_phase2, &old_legacy] {
            assert!(!file.exists(), "should have removed {}", file.display());
        }
        for file in &unrelated {
            assert!(file.exists(), "should have kept {}", file.display());
        }

        // Phase 2 cleans up the earlier Phase 1 installer.
        let phase2_bytes = b"phase 2 installer";
        let phase2_asset = asset("ShareX-0.6.0-windows-x64-setup.exe", phase2_bytes);
        let phase2_path = prepare_windows_installer(&folder, &phase2_asset, phase2_bytes)
            .expect("phase 2 installer is written");
        assert!(phase2_path.exists());
        assert!(!phase1_path.exists(), "phase 2 should have removed phase 1 installer");
        for file in &unrelated {
            assert!(file.exists(), "should have kept {}", file.display());
        }
    }

    #[test]
    fn the_installer_name_cannot_leave_the_updates_folder() {
        assert!(plain_file_name("ShareX-0.5.0-rc.1-windows-x64-setup.exe").is_ok());
        assert!(plain_file_name("ShareX-0.5.0-setup-x64.exe").is_ok());
        assert!(plain_file_name("ShareX-0.5.0-rc.1-setup-arm64.exe").is_ok());
        for bad in ["ShareX-/../../Startup/x-setup.exe", r"ShareX-\x-setup.exe", "ShareX-0.5.0-setup.exe:x", "..", "setup.exe", ""] {
            assert!(plain_file_name(bad).is_err(), "{bad}");
        }
    }

    /// A payload whose program is in a folder of the archive records the path of the program inside the slot.
    #[test]
    fn a_nested_linux_tarball_layout_records_exe_rel_path() {
        let store = root("stage-nested");
        let program = b"the nested program";
        let rel = format!("ShareX-0.3.0-linux-x64/app/{}", sys::slot_executable_name());
        let archive = tarball(&[(&rel, program)]);
        let payload = asset("payload.tar.gz", &archive);

        let staged = stage_into_inactive_slot(&store, "0.3.0", &payload, &archive)
            .expect("the nested payload is staged");
        assert_eq!(staged.exe_path, store.slot_dir(Slot::B).join(&rel));

        let mut state = store.load().expect("the state is read");
        assert_eq!(
            state.pending.as_ref().and_then(|p| p.exe_rel_path.as_deref()),
            Some(rel.as_str())
        );

        let plan = store.begin_boot(&mut state).expect("boot").expect("plan");
        assert_eq!(plan.exe_path, store.slot_dir(Slot::B).join(&rel));
        let verified = store
            .verify_executable_at(plan.slot, plan.exe_rel_path.as_deref(), &plan.exe_sha256)
            .expect("nested executable verifies");
        assert_eq!(verified, store.slot_dir(Slot::B).join(&rel));

        store.mark_healthy(&mut state).expect("healthy");
        assert_eq!(state.active_exe_rel_path.as_deref(), Some(rel.as_str()));
    }

    #[cfg(unix)]
    #[test]
    fn swap_linux_appimage_replaces_in_place_and_rotates_prev_backup() {
        use std::os::unix::fs::PermissionsExt;

        let dir = root("appimage-swap").root().to_path_buf();
        let appimage = dir.join("ShareX-0.7.0-linux-x64.AppImage");
        std::fs::write(&appimage, b"v1-bytes").expect("write v1");

        // First swap: v1 moves to .prev, v2 takes its place with executable permissions.
        let prev = swap_linux_appimage(&appimage, b"v2-bytes").expect("first swap");
        assert_eq!(prev, dir.join("ShareX-0.7.0-linux-x64.AppImage.prev"));
        assert_eq!(std::fs::read(&appimage).expect("read v2"), b"v2-bytes");
        assert_eq!(std::fs::read(&prev).expect("read prev v1"), b"v1-bytes");
        assert!(!dir.join("ShareX-0.7.0-linux-x64.AppImage.new").exists());
        assert!(!dir.join("ShareX-0.7.0-linux-x64.AppImage.prev-kept").exists());
        let mode = std::fs::metadata(&appimage).expect("stat v2").permissions().mode() & 0o777;
        assert_eq!(mode, sys::EXECUTABLE_FILE);

        // Second swap: v2 rotates into .prev and replaces v1 cleanly.
        let prev2 = swap_linux_appimage(&appimage, b"v3-bytes").expect("second swap");
        assert_eq!(prev2, prev);
        assert_eq!(std::fs::read(&appimage).expect("read v3"), b"v3-bytes");
        assert_eq!(std::fs::read(&prev).expect("read prev v2"), b"v2-bytes");
        assert!(!dir.join("ShareX-0.7.0-linux-x64.AppImage.prev-kept").exists());
    }

    #[cfg(unix)]
    #[test]
    fn swap_linux_appimage_refuses_missing_target_and_preserves_existing_prev() {
        let dir = root("appimage-missing").root().to_path_buf();
        let appimage = dir.join("ShareX.AppImage");
        let prev = dir.join("ShareX.AppImage.prev");
        std::fs::write(&prev, b"existing-backup").expect("write prev");

        let err = swap_linux_appimage(&appimage, b"v2-bytes").expect_err("missing target rejected");
        assert!(matches!(err, UpdaterError::State(_)), "{err}");
        assert_eq!(std::fs::read(&prev).expect("prev untouched"), b"existing-backup");
        assert!(!dir.join("ShareX.AppImage.new").exists());
    }

    #[cfg(unix)]
    #[test]
    fn swap_linux_appimage_refuses_symlinks_and_world_writable_dirs() {
        use std::os::unix::fs::PermissionsExt;

        let dir = root("appimage-guards").root().to_path_buf();
        let real = dir.join("real.AppImage");
        let link = dir.join("ShareX.AppImage");
        std::fs::write(&real, b"v1").expect("write real");
        std::os::unix::fs::symlink(&real, &link).expect("symlink target");

        // Target itself is a symlink.
        let err = swap_linux_appimage(&link, b"v2").expect_err("symlink target rejected");
        assert!(matches!(err, UpdaterError::State(_)), "{err}");
        assert_eq!(std::fs::read(&real).expect("real untouched"), b"v1");

        // Sidecar .new / .prev / .prev-kept is a symlink.
        let target = dir.join("Owned.AppImage");
        std::fs::write(&target, b"v1").expect("write target");
        let decoy = dir.join("decoy");
        std::fs::write(&decoy, b"decoy").expect("write decoy");
        for suffix in [".new", ".prev", ".prev-kept"] {
            let sidecar = dir.join(format!("Owned.AppImage{suffix}"));
            std::os::unix::fs::symlink(&decoy, &sidecar).expect("symlink sidecar");
            let err = swap_linux_appimage(&target, b"v2").expect_err("symlink sidecar rejected");
            assert!(matches!(err, UpdaterError::State(_)), "{suffix}: {err}");
            assert_eq!(std::fs::read(&target).expect("target untouched"), b"v1");
            assert_eq!(std::fs::read(&decoy).expect("decoy untouched"), b"decoy");
            std::fs::remove_file(&sidecar).expect("remove sidecar");
        }

        // World-writable directory is refused.
        let shared = root("appimage-shared").root().to_path_buf();
        let shared_app = shared.join("ShareX.AppImage");
        std::fs::write(&shared_app, b"v1").expect("write shared app");
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let err = swap_linux_appimage(&shared_app, b"v2").expect_err("world-writable dir rejected");
        assert!(matches!(err, UpdaterError::State(_)), "{err}");
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o700)).expect("restore");
        assert_eq!(std::fs::read(&shared_app).expect("shared app untouched"), b"v1");
    }

    #[cfg(unix)]
    #[test]
    fn swap_macos_bundle_rejects_symlinked_bundles_and_world_writable_folders() {
        use std::os::unix::fs::PermissionsExt;

        let dir = root("macos-symlink").root().to_path_buf();
        let real_app = dir.join("Real.app");
        std::fs::create_dir_all(&real_app).expect("real app dir");
        let link_app = dir.join("Link.app");
        std::os::unix::fs::symlink(&real_app, &link_app).expect("symlink");

        let err1 = swap_macos_bundle(&link_app, &real_app, Some("TEAM123")).expect_err("symlinked current rejected");
        assert!(matches!(err1, UpdaterError::State(_)), "{err1}");

        let err2 = swap_macos_bundle(&real_app, &link_app, Some("TEAM123")).expect_err("symlinked staged rejected");
        assert!(matches!(err2, UpdaterError::State(_)), "{err2}");

        let world_dir = root("macos-world").root().to_path_buf();
        let current = world_dir.join("Current.app");
        let staged = world_dir.join("Staged.app");
        std::fs::create_dir_all(&current).expect("current");
        std::fs::create_dir_all(&staged).expect("staged");
        std::fs::set_permissions(&world_dir, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let err3 = swap_macos_bundle(&current, &staged, None).expect_err("world-writable dir rejected");
        assert!(matches!(err3, UpdaterError::State(_)), "{err3}");
        assert!(err3.to_string().contains("other users"), "{err3}");
        std::fs::set_permissions(&world_dir, std::fs::Permissions::from_mode(0o700)).expect("restore");
    }

    #[test]
    fn macos_signing_continuity_protects_developer_id_and_allows_adhoc() {
        // Developer ID signed bundle requires matching team and Gatekeeper notarization.
        assert!(
            require_macos_signing_continuity(Some("TEAM123"), Some("TEAM123"), Some("TEAM123"))
                .expect("matching Developer ID team")
        );
        assert!(require_macos_signing_continuity(Some("TEAM123"), Some("TEAM123"), None).is_err());
        assert!(require_macos_signing_continuity(Some("TEAM123"), Some("TEAM123"), Some("OTHER99")).is_err());
        assert!(require_macos_signing_continuity(Some("TEAM123"), Some("OTHER99"), Some("TEAM123")).is_err());
        assert!(require_macos_signing_continuity(None, Some("TEAM123"), None).is_err());
        assert!(require_macos_signing_continuity(None, Some("TEAM123"), Some("TEAM123")).is_err());
        assert!(require_macos_signing_continuity(Some("TEAM123"), None, Some("TEAM123")).is_err());
        assert!(require_macos_signing_continuity(Some("TEAM123"), None, None).is_err());

        // Ad-hoc to ad-hoc swaps without notarization (signature + release digest still verified).
        assert!(!require_macos_signing_continuity(None, None, None).expect("ad-hoc to ad-hoc"));
        assert!(
            !require_macos_signing_continuity(Some(""), None, None).expect("empty expected treated as ad-hoc")
        );
        assert!(
            !require_macos_signing_continuity(None, Some(""), None).expect("empty installed treated as ad-hoc")
        );
        assert!(
            !require_macos_signing_continuity(None, None, Some("")).expect("empty new treated as ad-hoc")
        );
        assert!(
            !require_macos_signing_continuity(Some(""), Some(""), Some(""))
                .expect("all empty strings treated as ad-hoc")
        );

        // Ad-hoc to Developer ID enforces Gatekeeper notarization on the incoming Developer ID bundle.
        assert!(
            require_macos_signing_continuity(None, None, Some("TEAM123"))
                .expect("ad-hoc to Developer ID requires notarization")
        );
        assert!(
            require_macos_signing_continuity(None, Some(""), Some("TEAM123"))
                .expect("empty installed to Developer ID requires notarization")
        );

        // Empty strings never satisfy a Developer ID team requirement.
        assert!(require_macos_signing_continuity(Some("TEAM123"), Some("TEAM123"), Some("")).is_err());
        assert!(require_macos_signing_continuity(Some("TEAM123"), Some(""), Some("TEAM123")).is_err());
    }

    #[test]
    fn an_installer_that_is_not_the_one_of_the_release_is_not_started() {
        let folder = root("installer-digest").root().join("updates");
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let path = folder.join("ShareX-0.3.0-windows-x64-setup.exe");
        std::fs::write(&path, b"the installer").expect("the installer is written");

        let error = launch_windows_installer(&path, &digest(b"something else"))
            .expect_err("the installer is not the one of the release");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        assert!(error.to_string().contains("hashes to"), "{error}");
    }
}
