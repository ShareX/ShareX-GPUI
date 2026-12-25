//! Putting a new version in place: the slot swap, the Windows installer and the macOS bundle.
//!
//! There are three ways to install a release, and the same rules hold for all of them:
//!
//! - The bytes are checked against the manifest before anything is written.
//! - The new files are written next to the old ones and put in place with a rename, so that a crash never
//!   leaves half of a version behind.
//! - The old files are kept until the new ones are proved to work: the slot that is left over is taken away at
//!   the next start, and the bundle of macOS is exchanged in one step.
//!
//! Nothing here starts a program except the installer of Windows, which the user asked for.

use crate::error::{Result, UpdaterError};
use crate::extract::{self, ArchiveFormat, Budget};
use crate::manifest::{Artifact, Digest, ReleaseManifest};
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
/// The payload is checked against the manifest, unpacked into a folder that was just made inside the slot
/// root, and that folder is renamed over the slot that is not running. The state file then says that the new
/// payload waits to be tried, with the digest of its program, so that the launcher starts it and rolls back
/// when it fails twice.
///
/// The slot that is running is never touched: a program that is running cannot be replaced on Windows.
pub fn stage_into_inactive_slot(
    store: &SlotStore,
    manifest: &ReleaseManifest,
    artifact: &Artifact,
    archive_bytes: &[u8],
) -> Result<StagedSlot> {
    // The bytes are what the manifest says they are, before anything is unpacked.
    extract::verify_download(archive_bytes, artifact.size, &artifact.sha256)?;
    let format = ArchiveFormat::from_file_name(&artifact.file).ok_or_else(|| {
        UpdaterError::Archive(format!("{} is not an archive this build can unpack", artifact.file))
    })?;

    // The program of the slot is either at the top of the payload (`sharex` / `sharex.exe`) or inside the
    // Linux tarball layout (`ShareX-*-linux-*/app/sharex`).
    let program = find_slot_program(&artifact.files).ok_or_else(|| {
        UpdaterError::Archive(format!(
            "the payload does not hold {}",
            sys::slot_executable_name()
        ))
    })?;

    // Loading the state checks the root (not a link, not writable by others, the user's own) before anything is
    // written into it.
    let mut state = store.load()?;

    let budget = Budget::for_files(&artifact.files);
    let (staging, _extracted) = extract::extract_into_staging(
        archive_bytes,
        format,
        &artifact.files,
        store.root(),
        &budget,
    )?;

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
        &manifest.version,
        manifest.seq,
        program.sha256,
        exe_rel_path,
    )?;
    let exe_path = store.executable_path(slot, exe_rel_path)?;

    Ok(StagedSlot {
        slot,
        version: manifest.version.clone(),
        exe_path,
        exe_sha256: program.sha256,
    })
}

/// Finds the executable entry in a slot payload: either directly at the top of the slot or inside
/// `<dir>/app/<exe>` (the Linux release tarball layout).
fn find_slot_program(files: &[crate::manifest::ManifestFile]) -> Option<&crate::manifest::ManifestFile> {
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
/// The installer is a file the user may run, so it is checked against the manifest first: the digest and the
/// size it has are the ones the manifest says. It is written to a file of its own in the same folder
/// and renamed over the old one, so that the folder never holds half of an installer.
///
/// The folder is the updates folder in the local data of the user: the user may write there, and the
/// installer asks for the rights it needs when it runs.
pub fn prepare_windows_installer(
    updates_dir: &Path,
    manifest: &ReleaseManifest,
    artifact: &Artifact,
    exe_bytes: &[u8],
) -> Result<PathBuf> {
    extract::verify_download(exe_bytes, artifact.size, &artifact.sha256)?;
    sys::create_dir_all_with_mode(updates_dir, sys::PRIVATE_DIR)?;

    let path = updates_dir.join(installer_file_name(&manifest.version, &artifact.arch)?);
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
            .is_some_and(|name| name.starts_with("ShareX-") && name.contains("-windows-") && name.ends_with("-setup.exe"));
        if is_installer && path != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// `ShareX-<version>-windows-<arch>-setup.exe`, from the parsed version (which drops build metadata) and an architecture of
/// letters, digits and `_` only: nothing the manifest says can name a file outside the updates folder.
fn installer_file_name(version: &str, arch: &str) -> Result<String> {
    let version = crate::version::Version::parse(version).ok_or_else(|| UpdaterError::Manifest(format!("not a version: {version:?}")))?;
    let arch = arch.trim();
    if arch.is_empty() || !arch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(UpdaterError::Manifest(format!("not an architecture: {arch:?}")));
    }
    Ok(format!("ShareX-{version}-windows-{arch}-setup.exe"))
}

/// Starts the installer of a release.
///
/// The switches make the installer silent, close the ShareX that is running and start it again when it is
/// done. The path of the installer is absolute, so that the installer of another program in the folder of the
/// programs is never the one that runs.
///
/// The file is hashed again right before it is started, and on Windows its Authenticode signer must match the
/// running program's signer (unsigned dev builds are allowed): the file that is in the folder is the one that runs,
/// and it may have been changed since the manifest was checked. The hash, signer check, and start happen while the
/// handle stays locked against writes and deletes until the installer has started.
pub fn launch_windows_installer(path: &Path, expected_sha256: &Digest) -> Result<()> {
    sys::launch_installer(path, expected_sha256)
}

/// Puts a new bundle of macOS in the place of the old one.
///
/// Four things have to hold before a bundle is replaced:
///
/// - the installed bundle verifies with codesign --verify --strict --deep;
/// - it is signed with Developer ID and its team is the team of this build;
/// - the new bundle verifies the same way and has the same team;
/// - the new bundle is notarized: `spctl --assess` says so.
///
/// A bundle that is signed ad hoc has no team, and is never replaced. The two bundles are exchanged in one
/// step with renameatx_np, so that there is no moment in which one of them is missing.
pub fn swap_macos_bundle(current_app: &Path, staged_app: &Path, expected_team_id: &str) -> Result<()> {
    if sys::symlink_metadata(current_app)?.file_type().is_symlink() {
        return Err(UpdaterError::State(format!(
            "{} is a link and is not replaced",
            current_app.display()
        )));
    }
    if sys::symlink_metadata(staged_app)?.file_type().is_symlink() {
        return Err(UpdaterError::State(format!(
            "{} is a link and is not swapped in",
            staged_app.display()
        )));
    }
    sys::macos_verify_signature(current_app)?;
    let installed_team = sys::macos_team_id_of(current_app)?;
    if installed_team.as_deref() != Some(expected_team_id) {
        return Err(UpdaterError::State(match installed_team {
            Some(team) => format!("the installed bundle is signed by {team}, not by {expected_team_id}"),
            None => "the installed bundle is not signed with Developer ID, so it is not replaced".to_string(),
        }));
    }

    sys::macos_verify_signature(staged_app)?;
    let new_team = sys::macos_team_id_of(staged_app)?;
    if new_team.as_deref() != Some(expected_team_id) {
        return Err(UpdaterError::State(match new_team {
            Some(team) => format!("the new bundle is signed by {team}, not by {expected_team_id}"),
            None => "the new bundle is not signed with Developer ID".to_string(),
        }));
    }
    sys::macos_verify_notarization(staged_app)?;

    sys::rename_swap(current_app, staged_app)?;
    if let Some(folder) = current_app.parent() {
        sys::sync_dir(folder)?;
    }
    Ok(())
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
    use crate::manifest::ManifestFile;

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

    /// A manifest with one slot artifact.
    fn manifest_with(files: Vec<ManifestFile>, archive: &[u8]) -> (ReleaseManifest, Artifact) {
        let artifact = Artifact {
            id: "slot".to_string(),
            kind: crate::manifest::ArtifactKind::Slot,
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            file: "payload.tar.gz".to_string(),
            size: archive.len() as u64,
            sha256: digest(archive),
            files,
        };
        let manifest = ReleaseManifest {
            schema: crate::manifest::SCHEMA,
            product: crate::manifest::PRODUCT.to_string(),
            repo: crate::manifest::REPO.to_string(),
            seq: 17,
            version: "0.3.0".to_string(),
            channel: crate::manifest::Channel::Stable,
            issued_at: "2026-12-11T00:00:00Z".to_string(),
            expires_at: None,
            min_updater_version: None,
            artifacts: vec![artifact.clone()],
        };
        (manifest, artifact)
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

    /// The file the manifest lists for the program of the slot.
    fn program_file(bytes: &[u8]) -> ManifestFile {
        ManifestFile {
            path: sys::slot_executable_name().to_string(),
            sha256: digest(bytes),
            size: bytes.len() as u64,
        }
    }

    #[test]
    fn a_payload_is_put_in_the_slot_that_is_not_running() {
        let store = root("stage");
        let program = b"the new program";
        let archive = tarball(&[(sys::slot_executable_name(), program)]);
        let (manifest, artifact) = manifest_with(vec![program_file(program)], &archive);

        let staged = stage_into_inactive_slot(&store, &manifest, &artifact, &archive).expect("the payload is staged");
        assert_eq!(staged.slot, Slot::B, "the slot that is not running takes it");
        assert_eq!(staged.version, "0.3.0");
        assert_eq!(staged.exe_sha256, digest(program));

        // The program is in the slot, with the bytes the manifest says.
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
        let (manifest, artifact) = manifest_with(vec![program_file(program)], &archive);

        let error = stage_into_inactive_slot(&store, &manifest, &artifact, &archive)
            .expect_err("the folder is not ours");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
        assert_eq!(std::fs::read(&theirs).expect("still there"), b"mine");
    }

    #[test]
    fn a_payload_that_is_not_the_one_the_manifest_says_is_refused() {
        let store = root("stage-bad");
        let program = b"the new program";
        let archive = tarball(&[(sys::slot_executable_name(), program)]);
        let (manifest, artifact) = manifest_with(vec![program_file(program)], &archive);

        let mut other = artifact;
        other.sha256 = digest(b"something else");
        let error = stage_into_inactive_slot(&store, &manifest, &other, &archive)
            .expect_err("the payload is not the one the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        assert!(!store.slot_dir(Slot::B).exists(), "nothing was written");
    }

    #[test]
    fn a_payload_without_a_program_is_refused() {
        let store = root("stage-no-program");
        let archive = tarball(&[("readme.txt", b"hello")]);
        let (manifest, artifact) = manifest_with(
            vec![ManifestFile {
                path: "readme.txt".to_string(),
                sha256: digest(b"hello"),
                size: 5,
            }],
            &archive,
        );
        let error = stage_into_inactive_slot(&store, &manifest, &artifact, &archive)
            .expect_err("the payload holds no program");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn the_installer_of_windows_is_written_with_its_name() {
        let folder = root("installer").root().join("updates");
        let installer = b"the installer";
        let artifact = Artifact {
            id: "setup".to_string(),
            kind: crate::manifest::ArtifactKind::Installer,
            os: "windows".to_string(),
            arch: "x64".to_string(),
            file: "ShareX-0.3.0-windows-x64-setup.exe".to_string(),
            size: installer.len() as u64,
            sha256: digest(installer),
            files: Vec::new(),
        };
        let manifest = ReleaseManifest {
            schema: crate::manifest::SCHEMA,
            product: crate::manifest::PRODUCT.to_string(),
            repo: crate::manifest::REPO.to_string(),
            seq: 17,
            version: "0.3.0".to_string(),
            channel: crate::manifest::Channel::Stable,
            issued_at: "2026-12-11T00:00:00Z".to_string(),
            expires_at: None,
            min_updater_version: None,
            artifacts: Vec::new(),
        };

        std::fs::create_dir_all(&folder).expect("the folder is made");
        let (earlier, other) = (folder.join("ShareX-0.2.0-windows-x64-setup.exe"), folder.join("notes.txt"));
        std::fs::write(&earlier, b"an earlier installer").expect("an earlier installer is there");
        std::fs::write(&other, b"something else").expect("another file is there");

        let path = prepare_windows_installer(&folder, &manifest, &artifact, installer)
            .expect("the installer is written");
        assert!(!earlier.exists() && other.exists(), "only the earlier installer goes");
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("ShareX-0.3.0-windows-x64-setup.exe")
        );
        assert_eq!(std::fs::read(&path).expect("the installer is read"), installer);

        // An installer that is not the one the manifest says is not written.
        let mut other = artifact;
        other.sha256 = digest(b"something else");
        let error = prepare_windows_installer(&folder, &manifest, &other, installer)
            .expect_err("the installer is not the one the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    /// Build metadata and the architecture come from the manifest; neither can lead the installer out of its folder.
    #[test]
    fn the_installer_name_cannot_leave_the_updates_folder() {
        assert_eq!(installer_file_name("0.5.0+build.7", "x64").unwrap(), "ShareX-0.5.0-windows-x64-setup.exe");
        assert_eq!(installer_file_name("v1.2.0-rc.1", " arm64 ").unwrap(), "ShareX-1.2.0-rc.1-windows-arm64-setup.exe");
        assert_eq!(installer_file_name("0.5.0+/../../Startup/x", "x64").unwrap(), "ShareX-0.5.0-windows-x64-setup.exe");
        assert!(installer_file_name("0.5.0", "../x64").is_err());
        assert!(installer_file_name("not a version", "x64").is_err());
    }

    /// A payload whose program is in a folder of the archive records the path of the program inside the slot.
    #[test]
    fn a_nested_linux_tarball_layout_records_exe_rel_path() {
        let store = root("stage-nested");
        let program = b"the nested program";
        let rel = format!("ShareX-0.3.0-linux-x64/app/{}", sys::slot_executable_name());
        let archive = tarball(&[(&rel, program)]);
        let (manifest, artifact) = manifest_with(
            vec![ManifestFile {
                path: rel.clone(),
                sha256: digest(program),
                size: program.len() as u64,
            }],
            &archive,
        );

        let staged = stage_into_inactive_slot(&store, &manifest, &artifact, &archive)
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
    fn swap_macos_bundle_rejects_symlinked_bundles() {
        let dir = root("macos-symlink").root().to_path_buf();
        let real_app = dir.join("Real.app");
        std::fs::create_dir_all(&real_app).expect("real app dir");
        let link_app = dir.join("Link.app");
        std::os::unix::fs::symlink(&real_app, &link_app).expect("symlink");

        let err1 = swap_macos_bundle(&link_app, &real_app, "TEAM123").expect_err("symlinked current rejected");
        assert!(matches!(err1, UpdaterError::State(_)), "{err1}");

        let err2 = swap_macos_bundle(&real_app, &link_app, "TEAM123").expect_err("symlinked staged rejected");
        assert!(matches!(err2, UpdaterError::State(_)), "{err2}");
    }

    #[test]
    fn an_installer_that_is_not_the_one_the_manifest_says_is_not_started() {
        let folder = root("installer-digest").root().join("updates");
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let path = folder.join("ShareX-0.3.0-windows-x64-setup.exe");
        std::fs::write(&path, b"the installer").expect("the installer is written");

        let error = launch_windows_installer(&path, &digest(b"something else"))
            .expect_err("the installer is not the one the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        assert!(error.to_string().contains("hashes to"), "{error}");
    }
}
