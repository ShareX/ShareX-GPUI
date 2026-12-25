//! The launcher from the outside: it starts the program of a slot, it tries a new version, it goes back to the
//! old one when the new one fails twice, and it refuses a program that was changed after it was unpacked.
//!
//! The tests drive the program of the launcher, not the library, so that the whole path is covered: the state
//! of the slots, the digest of the program and the start of the child.
//!
//! The tests point the launcher at a root of their own with the environment, which only a debug build reads.

#![cfg(all(unix, debug_assertions))]

use sharex_launcher::sys::default_slot_root;
use sharex_updater::manifest::{Artifact, ArtifactKind, Channel, Digest, ManifestFile, ReleaseManifest};
use sharex_updater::slots::{Slot, SlotStore};
use sharex_updater::swap::stage_into_inactive_slot;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The program of the launcher, as the tests run it.
const LAUNCHER: &str = env!("CARGO_BIN_EXE_sharex-launcher");

/// The script of the program of a slot.
///
/// It writes down what it was told, so that the test can see the environment and the folder of the child.
const SCRIPT: &str = r#"#!/bin/sh
{
  echo "launcher=$SHAREX_LAUNCHER_PATH"
  echo "root=$SHAREX_SLOT_ROOT"
  echo "slot=$SHAREX_ACTIVE_SLOT"
  echo "cwd=$(pwd)"
  echo "arg=$1"
} > "$SHAREX_TEST_OUTPUT"
"#;

/// Lets the tests that write a program and start it take turns.
///
/// A child that another test starts holds a copy of every open file until it runs its own program. While that is
/// a program that is still being written, Linux refuses to start it ("Text file busy").
fn take_turns() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A root of the tests, made fresh.
///
/// The temporary folder is canonicalised first, so that the link macOS puts in the way of it is resolved before
/// the launcher looks at every part of the path.
fn root(name: &str) -> PathBuf {
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
    let path = base.join(format!("sharex-launcher-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the root is made");
    path
}

/// A program that writes what it knows and ends with the given code.
fn program(body: &str) -> Vec<u8> {
    let mut script = String::from(SCRIPT);
    script.push_str(body);
    script.push('\n');
    script.into_bytes()
}

/// A slot with a program in it.
fn slot_with_program(store: &SlotStore, slot: Slot, bytes: &[u8]) {
    let folder = store.slot_dir(slot);
    std::fs::create_dir_all(&folder).expect("the slot is made");
    let path = store.executable_of(slot);
    std::fs::write(&path, bytes).expect("the program is written");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("the program may be run");
}

/// A gzipped tarball with the program of a slot in it.
fn tarball(program: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(program.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    builder
        .append_data(&mut header, sharex_updater::sys::slot_executable_name(), program)
        .expect("the program is added to the tarball");
    let archive = builder.into_inner().expect("the tarball is made");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&archive).expect("the tarball is compressed");
    encoder.finish().expect("the compression is finished")
}

/// A manifest and the artifact of a slot payload.
fn manifest_for(program: &[u8], archive: &[u8]) -> (ReleaseManifest, Artifact) {
    let artifact = Artifact {
        id: "slot".to_string(),
        kind: ArtifactKind::Slot,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        file: "payload.tar.gz".to_string(),
        size: archive.len() as u64,
        sha256: Digest::of(archive),
        files: vec![ManifestFile {
            path: sharex_updater::sys::slot_executable_name().to_string(),
            sha256: Digest::of(program),
            size: program.len() as u64,
        }],
    };
    let manifest = ReleaseManifest {
        schema: sharex_updater::manifest::SCHEMA,
        product: sharex_updater::manifest::PRODUCT.to_string(),
        repo: sharex_updater::manifest::REPO.to_string(),
        seq: 17,
        version: "0.3.0".to_string(),
        channel: Channel::Stable,
        issued_at: "2026-12-11T00:00:00Z".to_string(),
        expires_at: None,
        min_updater_version: None,
        artifacts: vec![artifact.clone()],
    };
    (manifest, artifact)
}

/// Runs the launcher and gives what it said and what it ended with.
fn run_launcher(root: &Path, arguments: &[&str], output: &Path) -> Output {
    let mut command = Command::new(LAUNCHER);
    command.env("SHAREX_SLOT_ROOT", root);
    command.env("SHAREX_TEST_OUTPUT", output);
    command.args(arguments);
    command.output().expect("the launcher runs")
}

#[test]
fn the_launcher_starts_the_program_of_the_active_slot() {
    let _turn = take_turns();
    let root = root("start");
    let store = SlotStore::new(root.clone());
    slot_with_program(&store, Slot::A, &program("exit 0"));

    let output = root.join("out.txt");
    let result = run_launcher(&root, &["hello"], &output);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));

    let text = std::fs::read_to_string(&output).expect("the program wrote what it knows");
    assert!(text.contains(&format!("slot={}", Slot::A.directory())), "{text}");
    assert!(text.contains("arg=hello"), "{text}");
    assert!(text.contains(&format!("root={}", root.display())), "{text}");
    assert!(text.contains("launcher="), "{text}");
    // The program runs in the folder of its slot.
    assert!(text.contains(&format!("cwd={}", store.slot_dir(Slot::A).display())), "{text}");

    // The digest of the program is remembered, so that every start after this one is checked against it.
    let state = store.load().expect("the state is read");
    assert_eq!(state.active, Slot::A);
    assert!(state.active_sha256.is_some(), "the digest of the program is remembered");
}

#[test]
fn a_new_version_is_tried_and_promoted() {
    let _turn = take_turns();
    let root = root("promote");
    let store = SlotStore::new(root.clone());
    slot_with_program(&store, Slot::A, &program("exit 0"));

    let new = program("exit 0");
    let archive = tarball(&new);
    let (manifest, artifact) = manifest_for(&new, &archive);
    let staged = stage_into_inactive_slot(&store, &manifest, &artifact, &archive).expect("the payload is staged");
    assert_eq!(staged.slot, Slot::B);

    let output = root.join("out.txt");
    let result = run_launcher(&root, &[], &output);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));

    // The new slot ran.
    let text = std::fs::read_to_string(&output).expect("the program wrote what it knows");
    assert!(text.contains(&format!("slot={}", Slot::B.directory())), "{text}");

    // It ended well, so it is the active one now, and the old slot is left for the next start.
    let state = store.load().expect("the state is read");
    assert_eq!(state.active, Slot::B);
    assert_eq!(state.active_version, "0.3.0");
    assert!(state.pending.is_none(), "the payload does not wait any more");
    assert_eq!(state.active_sha256, Some(Digest::of(&new)));
}

#[test]
fn a_version_that_fails_twice_goes_back_to_the_old_one() {
    let _turn = take_turns();
    let root = root("rollback");
    let store = SlotStore::new(root.clone());
    slot_with_program(&store, Slot::A, &program("exit 0"));

    let broken = program("exit 1");
    let archive = tarball(&broken);
    let (manifest, artifact) = manifest_for(&broken, &archive);
    stage_into_inactive_slot(&store, &manifest, &artifact, &archive).expect("the payload is staged");

    let output = root.join("out.txt");

    // The first start: the new version is tried and fails.
    let first = run_launcher(&root, &[], &output);
    assert_eq!(first.status.code(), Some(1));
    let text = std::fs::read_to_string(&output).expect("the program wrote what it knows");
    assert!(text.contains(&format!("slot={}", Slot::B.directory())), "{text}");

    // The second start: it is tried again and fails again.
    let second = run_launcher(&root, &[], &output);
    assert_eq!(second.status.code(), Some(1));

    // The third start: the version is on the skiplist and the old slot runs.
    let third = run_launcher(&root, &[], &output);
    assert!(third.status.success(), "{}", String::from_utf8_lossy(&third.stderr));
    let text = std::fs::read_to_string(&output).expect("the program wrote what it knows");
    assert!(text.contains(&format!("slot={}", Slot::A.directory())), "{text}");

    let state = store.load().expect("the state is read");
    assert_eq!(state.active, Slot::A, "the slot that worked is the active one");
    assert!(state.is_failed_version("0.3.0"), "the version is on the skiplist");
    assert!(state.pending.is_none());
}

#[test]
fn a_program_that_was_changed_is_not_run() {
    let _turn = take_turns();
    let root = root("tampered");
    let store = SlotStore::new(root.clone());

    let new = program("exit 0");
    let archive = tarball(&new);
    let (manifest, artifact) = manifest_for(&new, &archive);
    stage_into_inactive_slot(&store, &manifest, &artifact, &archive).expect("the payload is staged");

    // Somebody changes the program of the slot after it was unpacked.
    std::fs::write(store.executable_of(Slot::B), b"#!/bin/sh\nexit 0\n").expect("the program is changed");

    let output = root.join("out.txt");
    let result = run_launcher(&root, &[], &output);
    assert!(!result.status.success(), "the launcher refused the program");
    assert!(!output.exists(), "the program did not run");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("hashes to"), "{stderr}");
}

#[test]
fn a_clean_exit_does_not_overwrite_a_newer_update_staged_while_running() {
    let _turn = take_turns();
    let root = root("staged-during-run");
    let store = SlotStore::new(root.clone());
    // Slot A writes a freshly staged pending Slot B into slots.json while running, then exits 0.
    let future_digest = Digest::of(b"future");
    let state_json = format!(
        r#"{{"active":"A","active_version":"0.2.0","last_seq":10,"pending":{{"slot":"B","version":"0.4.0","seq":20,"attempts":0,"max_attempts":2,"exe_sha256":"{future_digest}"}},"failed_versions":[]}}"#
    );
    let state_path = root.join(sharex_updater::slots::STATE_FILE);
    let body = format!(
        "cat <<'EOF' > '{}'\n{state_json}\nEOF\nexit 0",
        state_path.display()
    );
    slot_with_program(&store, Slot::A, &program(&body));

    let output = root.join("out.txt");
    let result = run_launcher(&root, &[], &output);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));

    // The newly staged pending Slot B must still be pending and not overwritten or prematurely promoted.
    let state = store.load().expect("the state is read");
    assert_eq!(state.active, Slot::A);
    let pending = state.pending.expect("newly staged update is preserved");
    assert_eq!(pending.slot, Slot::B);
    assert_eq!(pending.version, "0.4.0");
    assert_eq!(pending.attempts, 0);
}

/// A command (a hotkey's `sharex -RectangleRegion`) given while ShareX runs must not try the waiting version, and
/// the restart that follows must.
#[test]
fn a_command_beside_a_running_sharex_leaves_the_slots_alone() {
    let _turn = take_turns();
    let root = root("beside");
    let store = SlotStore::new(root.clone());
    let started = root.join("started");
    let release = root.join("release");
    // With no argument the program stays until it is released; with one it is a command and ends at once.
    let body = format!(
        "if [ $# -eq 0 ]; then touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done; fi\nexit 0",
        started.display(),
        release.display()
    );
    slot_with_program(&store, Slot::A, &program(&body));
    let mut running = Command::new(LAUNCHER)
        .env("SHAREX_SLOT_ROOT", &root)
        .env("SHAREX_TEST_OUTPUT", root.join("running.txt"))
        .spawn()
        .expect("the launcher runs");
    for _ in 0..200 {
        if started.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(started.exists(), "the program of slot A runs");

    let new = program("exit 0");
    let archive = tarball(&new);
    let (manifest, artifact) = manifest_for(&new, &archive);
    stage_into_inactive_slot(&store, &manifest, &artifact, &archive).expect("the payload is staged");

    let output = root.join("command.txt");
    let result = run_launcher(&root, &["-RectangleRegion"], &output);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).expect("the command ran");
    assert!(text.contains(&format!("slot={}", Slot::A.directory())), "{text}");
    let state = store.load().expect("the state is read");
    assert_eq!(state.active, Slot::A);
    assert_eq!(state.pending.expect("the version still waits").attempts, 0);

    // The restart is started while the old ShareX is still there, waits for it and then tries the new version.
    let output = root.join("restart.txt");
    let mut restart = Command::new(LAUNCHER)
        .env("SHAREX_SLOT_ROOT", &root)
        .env("SHAREX_TEST_OUTPUT", &output)
        .args(["-restart-after", "1"])
        .spawn()
        .expect("the launcher runs");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!output.exists(), "the restart waits for the running ShareX");
    std::fs::write(&release, "").expect("the running program is released");
    assert!(running.wait().expect("the first launcher ends").success());
    assert!(restart.wait().expect("the restart ends").success());
    let text = std::fs::read_to_string(&output).expect("the new version ran");
    assert!(text.contains(&format!("slot={}", Slot::B.directory())), "{text}");
    assert_eq!(store.load().expect("the state is read").active, Slot::B);
}

/// The installer writes where the slots are; the launcher follows that over its own rule.
#[test]
#[cfg(unix)]
fn the_slot_root_written_by_the_installer_is_used() {
    let _turn = take_turns();
    let root = root("written");
    let app = root.join("app");
    std::fs::create_dir_all(&app).expect("the app folder is made");
    let launcher = app.join("sharex-launcher");
    std::fs::copy(LAUNCHER, &launcher).expect("the launcher is copied");
    let slots = root.join("slots");
    std::fs::write(app.join("slot-root"), format!("{}\n", slots.display())).expect("the root is written");
    let store = SlotStore::new(slots.clone());
    slot_with_program(&store, Slot::A, &program("exit 0"));

    let output = root.join("out.txt");
    let result = Command::new(&launcher)
        .env_remove("SHAREX_SLOT_ROOT")
        .env("SHAREX_TEST_OUTPUT", &output)
        .output()
        .expect("the launcher runs");
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let text = std::fs::read_to_string(&output).expect("the program ran");
    assert!(text.contains(&format!("root={}", slots.display())), "{text}");
}

#[test]
#[cfg(target_os = "linux")]
fn an_install_under_the_local_folder_keeps_the_slots_in_the_data_folder() {
    let home = PathBuf::from(std::env::var_os("HOME").expect("the home folder of the user"));
    let launcher = home.join(".local/lib/sharex/launcher/sharex");
    let root = default_slot_root(&launcher).expect("the slots are in the data folder of the user");
    let data = match std::env::var_os("XDG_DATA_HOME") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => home.join(".local/share"),
    };
    assert_eq!(root, data.join("sharex").join("updater"));
}

#[test]
#[cfg(not(target_os = "linux"))]
fn the_slots_are_not_in_the_data_folder_on_this_system() {
    // Only Linux keeps the slots in the data folder of the user: the other systems keep them next to the
    // launcher, so that an install under the local folder has no say in it.
    let home = PathBuf::from(std::env::var_os("HOME").expect("the home folder of the user"));
    let launcher = home.join(".local/lib/sharex/launcher/sharex");
    assert!(default_slot_root(&launcher).is_none());
}

#[test]
fn the_slots_are_next_to_the_launcher_when_it_is_not_in_the_local_folder() {
    assert_eq!(default_slot_root(Path::new("/opt/sharex/sharex-launcher")), None);
}
