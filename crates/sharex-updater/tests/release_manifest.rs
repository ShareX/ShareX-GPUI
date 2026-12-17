//! The manifest of a release is the one the release workflow writes: this test builds one with the script of that
//! workflow, signs it with a key that exists nowhere else, and reads it back with the updater.
//!
//! The signature covers the exact bytes of the file, so the bytes the script wrote are the bytes that are signed and
//! the bytes that are parsed. A generator that wrote a field the reader does not know, or a file of a payload that the
//! reader would not find, is caught here and not by a user.

use chrono::{TimeZone, Utc};
use ed25519_dalek::{Signer, SigningKey};
use sharex_updater::keys::ReleaseKey;
use sharex_updater::manifest::{self, ArtifactKind, Channel, ReleaseManifest};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The id the manifest names.
const KEY_ID: &str = "sharex-release-2026-01";

/// The seed of the key of this test. It signs nothing outside this test: the key of the release lives on the machine
/// of the person who releases, and the keyring of the updater holds another one.
const TEST_SEED: [u8; 32] = [9; 32];

/// The root of the repository, which holds the script that writes the manifest.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate is in the workspace")
        .to_path_buf()
}

/// The Python that runs the generator, when this machine has one.
///
/// The launcher of Windows is tried first: `python3` on Windows is the stub of the Microsoft Store, which is not
/// a Python at all, and it answers with the invitation to install one.
fn python() -> Option<&'static str> {
    for name in ["py", "python3", "python"] {
        let mut command = Command::new(name);
        if name == "py" {
            command.arg("-3");
        }
        let runs = command
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if runs {
            return Some(name);
        }
    }
    None
}

/// A zip with the given files in it.
fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("the file is in the zip");
        zip.write_all(data).expect("the file is written");
    }
    let cursor = zip.finish().expect("the zip is done");
    fs::write(path, cursor.into_inner()).expect("the zip is written");
}

/// A gzipped tarball with the given files in it.
fn write_tar_gz(path: &Path, files: &[(&str, &[u8])]) {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, *name, *data)
            .expect("the file is in the tarball");
    }
    let encoder = builder.into_inner().expect("the tarball is done");
    fs::write(path, encoder.finish().expect("the tarball is compressed")).expect("the tarball is written");
}

/// The release directory of this test, with one artifact of every kind that the manifest names.
fn a_release(directory: &Path) {
    fs::write(directory.join("ShareX-0.3.0-setup-x64.exe"), b"an installer").expect("the installer is written");
    write_zip(
        &directory.join("ShareX-0.3.0-portable-x64.zip"),
        &[
            ("sharex.exe", b"the app"),
            ("Models/model.onnx", b"a model"),
        ],
    );
    write_tar_gz(
        &directory.join("ShareX-0.3.0-linux-x64.tar.gz"),
        &[("ShareX-0.3.0-linux-x64/app/sharex", b"the app of linux")],
    );
    write_zip(
        &directory.join("ShareX-0.3.0-macos-arm64.zip"),
        &[("ShareX.app/Contents/MacOS/sharex", b"the app of macos")],
    );
}

/// The manifest of a release, written by the script of the release workflow.
fn a_manifest(directory: &Path) -> Vec<u8> {
    let python = python().expect("no python on this machine: the generator of the manifest cannot be run");
    let out = directory.join("sharex-release.json");
    let status = Command::new(python)
        .arg(repo_root().join("scripts/build-release-manifest.py"))
        .arg("--dir")
        .arg(directory)
        .arg("--version")
        .arg("0.3.0")
        .arg("--seq")
        .arg("42")
        .arg("--channel")
        .arg("stable")
        .arg("--key-id")
        .arg(KEY_ID)
        .arg("--min-updater-version")
        .arg("0.1.0")
        .arg("--issued-at")
        .arg("2026-12-12T00:00:00Z")
        .arg("--out")
        .arg(&out)
        .status()
        .expect("the generator runs");
    assert!(status.success(), "the generator wrote the manifest");
    fs::read(&out).expect("the manifest is read")
}

/// The keyring of this test: the key of the test under the id the manifest names.
fn keyring(signing_key: &SigningKey) -> Vec<ReleaseKey> {
    vec![ReleaseKey {
        id: KEY_ID,
        key: signing_key.verifying_key().to_bytes(),
        valid_until: Some("2028-01-01"),
    }]
}

#[test]
fn the_manifest_of_the_release_workflow_is_read_by_the_updater() {
    let _python = python().expect("no python on this machine: the generator of the manifest cannot be run");

    let directory = std::env::temp_dir().join(format!("sharex-release-manifest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("the directory of the test");
    a_release(&directory);

    let bytes = a_manifest(&directory);
    assert!(!bytes.is_empty(), "the manifest was written");

    // The bytes the script wrote are the bytes the reader parses: the reader refuses a field it does not know.
    let parsed: ReleaseManifest = serde_json::from_slice(&bytes).expect("the manifest is the one the reader reads");
    assert_eq!(parsed.schema, 1);
    assert_eq!(parsed.product, "sharex-rust");
    assert_eq!(parsed.repo, "ShareX/ShareX-GPUI");
    assert_eq!(parsed.version, "0.3.0");
    assert_eq!(parsed.seq, 42);
    assert_eq!(parsed.channel, Channel::Stable);
    assert_eq!(parsed.artifacts.len(), 4);

    // The signature covers the exact bytes, so it is made over them and over nothing else.
    let signing_key = SigningKey::from_bytes(&TEST_SEED);
    let signature = signing_key.sign(&bytes).to_bytes();
    let now = Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 0).single().expect("a time");
    let verified = manifest::verify_at(&bytes, &signature, &keyring(&signing_key), now, "0.3.0")
        .expect("the manifest verifies");
    assert_eq!(verified.manifest.version, "0.3.0");
    assert_eq!(verified.manifest.seq, 42);
    assert_eq!(verified.key_id, KEY_ID);
    assert!(!verified.expired);

    // The artifact of a system is the one the manifest names for it, never the one whose file name looks right.
    let slot = manifest::select_artifact(&verified.manifest, "windows", "x86_64", ArtifactKind::Slot)
        .expect("the windows slot is there");
    assert_eq!(slot.id, "windows-x64-slot");
    assert_eq!(slot.files.len(), 2);
    assert_eq!(slot.files[0].path, "sharex.exe");
    assert_eq!(slot.files[0].sha256.to_hex(), manifest::Digest::of(b"the app").to_hex());
    assert_eq!(slot.files[0].size, 7);
    assert_eq!(slot.files[1].path, "Models/model.onnx");

    let linux = manifest::select_artifact(&verified.manifest, "linux", "x86_64", ArtifactKind::Slot)
        .expect("the linux slot is there");
    assert_eq!(linux.id, "linux-x64-slot");
    assert_eq!(linux.files[0].path, "ShareX-0.3.0-linux-x64/app/sharex");

    let macos = manifest::select_artifact(&verified.manifest, "macos", "aarch64", ArtifactKind::MacOsApp)
        .expect("the macos app is there");
    assert_eq!(macos.id, "macos-arm64-app");
    assert_eq!(macos.files[0].path, "ShareX.app/Contents/MacOS/sharex");

    let installer = manifest::select_artifact(&verified.manifest, "windows", "x86_64", ArtifactKind::Installer)
        .expect("the installer is there");
    assert_eq!(installer.id, "windows-x64-setup");
    assert!(installer.files.is_empty());

    // There is no installer of another system in this release, and the updater does not guess one.
    assert!(manifest::select_artifact(&verified.manifest, "windows", "aarch64", ArtifactKind::Installer).is_err());

    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn a_manifest_that_was_changed_after_it_was_signed_is_refused() {
    let _python = python().expect("no python on this machine: the generator of the manifest cannot be run");

    let directory = std::env::temp_dir().join(format!("sharex-release-manifest-tampered-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).expect("the directory of the test");
    a_release(&directory);

    let bytes = a_manifest(&directory);
    let signing_key = SigningKey::from_bytes(&TEST_SEED);
    let signature = signing_key.sign(&bytes).to_bytes();

    // The version is changed and the signature is not: the bytes that are signed are not the bytes that are read.
    let text = String::from_utf8(bytes.clone()).expect("the manifest is text");
    let tampered = text.replace("\"seq\": 42", "\"seq\": 43").into_bytes();
    assert_ne!(tampered, bytes);

    let now = Utc.with_ymd_and_hms(2026, 12, 12, 1, 0, 0).single().expect("a time");
    let error = manifest::verify_at(&tampered, &signature, &keyring(&signing_key), now, "0.3.0")
        .expect_err("the manifest is not signed");
    assert!(matches!(error, sharex_updater::error::UpdaterError::Signature(_)), "{error}");

    let _ = fs::remove_dir_all(&directory);
}
