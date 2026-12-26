//! The A/B slots: two folders, one of them running, and the state that says which one.
//!
//! There are two slots and one state file. The state file says which slot is the good one, which version is in it,
//! which slot is being tried and how many times it has been tried, and which versions have failed so badly that they
//! must not be offered again.
//!
//! The rules:
//!
//! - The launcher writes the state file, and the app when it stages an update or marks its slot healthy. It is
//!   written whole: a temporary file in the same folder, flushed,
//!   renamed over the old one, and the folder flushed again. A crash leaves the old state or the new one.
//! - The state file is a pointer to what is run, so it is never a link and never a file of another user, and the
//!   folder it lives in is private to the user and is not a link either.
//! - A version that fails twice goes on the skiplist and is never offered again.
//! - The old slot is only taken away after the new one started well, and even then at the next start, because a
//!   running program cannot be deleted on Windows.
//! - The program of a slot is hashed again right before it is started. The state file says what it should hash to,
//!   but the file on the disk is what is run.

use crate::error::{Result, UpdaterError};
use crate::release::Digest;
use crate::sys;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The name of the state file inside the slot root.
pub const STATE_FILE: &str = "slots.json";
/// How the names of the folders of an update that is being put in place start: the one it is unpacked into
/// ([`crate::extract::create_staging_dir`]) and the slot it replaces.
const LEFTOVER_FOLDERS: [&str; 2] = [".staging-", ".old-"];
/// How many times a version may be tried before it goes on the skiplist.
pub const MAX_ATTEMPTS: u32 = 2;

/// The two slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Slot {
    /// The first slot.
    A,
    /// The second slot.
    B,
}

impl Slot {
    /// The other slot: the one the payload of an update goes into.
    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    /// The name of the folder of the slot.
    pub fn directory(self) -> &'static str {
        match self {
            Slot::A => "slot_a",
            Slot::B => "slot_b",
        }
    }
}

/// The slot that is being tried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingSlot {
    /// The slot the new payload is in.
    pub slot: Slot,
    /// The version of the new payload.
    pub version: String,
    /// Not used: the number of the manifest the payload came from, which 0.4.1 and earlier took releases by. They
    /// refuse a state file without it, and one of them may read this file after a rollback.
    #[serde(default)]
    pub seq: u64,
    /// How many times it has been started already.
    pub attempts: u32,
    /// How many times it may be started before it goes on the skiplist.
    pub max_attempts: u32,
    /// What the program of the slot must hash to.
    pub exe_sha256: Digest,
    /// Relative path of the executable inside the slot (for example `ShareX-0.3.0-linux-x64/app/sharex`).
    /// Defaults to `sys::slot_executable_name()` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_rel_path: Option<String>,
}

/// The state of the slots: what is written in the state file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotState {
    /// The slot that is known to work.
    pub active: Slot,
    /// The version in the active slot.
    pub active_version: String,
    /// What the program of the active slot must hash to.
    ///
    /// It is the digest of the payload the updater staged, carried over when that slot was promoted, so that
    /// every start hashes the program of the slot again and not only the one that was just unpacked. A root
    /// that the updater never wrote has none: the launcher takes the digest of the program that is there and
    /// checks it from then on.
    #[serde(default)]
    pub active_sha256: Option<Digest>,
    /// Relative path of the executable inside the active slot, when it is not at the top of the slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_exe_rel_path: Option<String>,
    /// The number of the last manifest that was taken, kept for 0.4.1 and earlier like [`PendingSlot::seq`].
    #[serde(default)]
    pub last_seq: u64,
    /// The slot that is being tried, when there is one.
    #[serde(default)]
    pub pending: Option<PendingSlot>,
    /// The versions that failed twice and must not be offered again.
    #[serde(default)]
    pub failed_versions: Vec<String>,
}

impl Default for SlotState {
    fn default() -> SlotState {
        SlotState {
            active: Slot::A,
            active_version: "0.0.0".to_string(),
            active_sha256: None,
            active_exe_rel_path: None,
            last_seq: 0,
            pending: None,
            failed_versions: Vec::new(),
        }
    }
}

impl SlotState {
    /// Whether a version is on the skiplist.
    pub fn is_failed_version(&self, version: &str) -> bool {
        self.failed_versions.iter().any(|failed| failed == version)
    }
}

/// What the launcher has to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootPlan {
    /// The slot to start.
    pub slot: Slot,
    /// The version in it.
    pub version: String,
    /// The program to start.
    pub exe_path: PathBuf,
    /// Relative path of the program inside the slot, when it is not at the top of the slot.
    pub exe_rel_path: Option<String>,
    /// What that program must hash to.
    pub exe_sha256: Digest,
}

/// The slots of one root, and the state that says what is in them.
#[derive(Debug, Clone)]
pub struct SlotStore {
    root: PathBuf,
}

impl SlotStore {
    /// The slots in that root.
    pub fn new(root: PathBuf) -> SlotStore {
        SlotStore { root }
    }

    /// The root of the slots.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of a slot.
    pub fn slot_dir(&self, slot: Slot) -> PathBuf {
        self.root.join(slot.directory())
    }

    /// The program of a slot at the default top-level path.
    pub fn executable_of(&self, slot: Slot) -> PathBuf {
        self.slot_dir(slot).join(sys::slot_executable_name())
    }

    /// The program of a slot at `exe_rel_path`, or the default top-level path when `None`.
    pub fn executable_path(&self, slot: Slot, exe_rel_path: Option<&str>) -> Result<PathBuf> {
        let rel = match exe_rel_path {
            Some(rel) => validate_exe_rel_path(rel)?,
            None => PathBuf::from(sys::slot_executable_name()),
        };
        Ok(self.slot_dir(slot).join(rel))
    }

    /// Finds the program of a slot when `exe_rel_path` may not be recorded yet (e.g. a first-run Linux tarball
    /// unpacked as `<slot>/ShareX-*-linux-*/app/sharex`).
    pub fn resolve_executable(&self, slot: Slot, exe_rel_path: Option<&str>) -> Result<PathBuf> {
        if let Some(rel) = exe_rel_path {
            return self.executable_path(slot, Some(rel));
        }
        let direct = self.executable_of(slot);
        if sys::symlink_metadata_or_none(&direct)?.is_some() {
            return Ok(direct);
        }
        let slot_dir = self.slot_dir(slot);
        if let Ok(entries) = std::fs::read_dir(&slot_dir) {
            for entry in entries.filter_map(std::result::Result::ok) {
                let candidate = entry.path().join("app").join(sys::slot_executable_name());
                // A file among the entries has nothing below it, which is not an error of the slot.
                if std::fs::symlink_metadata(&candidate).is_ok_and(|m| m.is_file()) {
                    return Ok(candidate);
                }
            }
        }
        Ok(direct)
    }

    /// Checks that the root may be used for slots.
    ///
    /// The root is a real folder of the user: not a link, not a folder anybody else may write into, and owned by the
    /// user that runs the updater. A root that is any of those things is somebody else's.
    pub fn check_root(&self) -> Result<()> {
        sys::assert_no_symlink_components(&self.root)?;
        let metadata = sys::symlink_metadata(&self.root)?;
        if !metadata.is_dir() {
            return Err(UpdaterError::State(format!("{} is not a folder", self.root.display())));
        }
        if sys::is_world_writable(&self.root)? {
            return Err(UpdaterError::State(format!("{} may be written by anybody", self.root.display())));
        }
        if !sys::is_owned_by_user(&self.root)? {
            return Err(UpdaterError::State(format!("{} belongs to another user", self.root.display())));
        }
        Ok(())
    }

    /// Reads the state. A root without a state file is a root that was never used.
    pub fn load(&self) -> Result<SlotState> {
        self.check_root()?;
        let path = self.root.join(STATE_FILE);
        // The kind of the error is asked about and not the words of its message: Windows does not say "No such file".
        let Some(metadata) = sys::symlink_metadata_or_none(&path)? else {
            return Ok(SlotState::default());
        };
        if metadata.file_type().is_symlink() {
            return Err(UpdaterError::State(format!("{path:?} is a link")));
        }
        if !metadata.is_file() {
            return Err(UpdaterError::State(format!("{path:?} is not a file")));
        }
        // The state file is a pointer to what is started, so it has to be the file of the user that runs the updater.
        if !sys::is_owned_by_user(&path)? {
            return Err(UpdaterError::State(format!("{path:?} belongs to another user")));
        }
        let bytes = std::fs::read(&path)
            .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
        serde_json::from_slice(&bytes)
            .map_err(|error| UpdaterError::State(format!("the state file is not readable: {error}")))
    }

    /// Writes the state, whole.
    ///
    /// The new state is written to a temporary file in the same folder, flushed, renamed over the old one and the
    /// folder flushed again. A crash leaves either the old state or the new one.
    pub fn save(&self, state: &SlotState) -> Result<()> {
        self.check_root()?;
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|error| UpdaterError::State(format!("the state cannot be written: {error}")))?;
        let path = self.root.join(STATE_FILE);
        let temp = self.root.join(format!(".{STATE_FILE}.new-{}", sys::unique_suffix()));

        let result = (|| -> Result<()> {
            let mut file = sys::create_file(&temp)?;
            file.write_all(&bytes)
                .map_err(|error| UpdaterError::Io(format!("writing {}: {error}", temp.display())))?;
            file.sync_all()
                .map_err(|error| UpdaterError::Io(format!("flushing {}: {error}", temp.display())))?;
            drop(file);
            sys::rename(&temp, &path)?;
            sys::sync_dir(&self.root)
        })();

        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }

    /// [`Self::stage_complete_with_path`] with the program at the top of the slot.
    #[cfg(test)]
    fn stage_complete(
        &self,
        state: &mut SlotState,
        slot: Slot,
        version: &str,
        exe_sha256: Digest,
    ) -> Result<()> {
        self.stage_complete_with_path(state, slot, version, exe_sha256, None)
    }

    /// The payload of a new version is in place: the slot is now the one that is being tried.
    ///
    /// The new payload goes into the slot that is not the active one, so the running program is never touched.
    /// `exe_rel_path` is where the program is in the slot when the payload unpacks it beneath a subdirectory
    /// (such as `ShareX-*-linux-*/app/sharex`).
    pub fn stage_complete_with_path(
        &self,
        state: &mut SlotState,
        slot: Slot,
        version: &str,
        exe_sha256: Digest,
        exe_rel_path: Option<&str>,
    ) -> Result<()> {
        if slot == state.active {
            return Err(UpdaterError::State(format!(
                "the active slot {slot:?} may not hold the new payload"
            )));
        }
        let exe_rel_path = match exe_rel_path {
            Some(rel) => {
                validate_exe_rel_path(rel)?;
                Some(rel.to_string())
            }
            None => None,
        };
        state.pending = Some(PendingSlot {
            slot,
            version: version.to_string(),
            seq: state.last_seq,
            attempts: 0,
            max_attempts: MAX_ATTEMPTS,
            exe_sha256,
            exe_rel_path,
        });
        self.save(state)
    }

    /// The launcher is about to start something.
    ///
    /// When a new payload waits, it is tried: the number of tries goes up and the state is written, so that a crash
    /// is counted even when the launcher dies with it. When the payload has been tried twice, it goes on the
    /// skiplist and the old slot is started instead.
    pub fn begin_boot(&self, state: &mut SlotState) -> Result<Option<BootPlan>> {
        let Some(pending) = state.pending.clone() else {
            return Ok(None);
        };
        if pending.attempts >= pending.max_attempts {
            // The new version failed twice: it is not offered again, and the old slot is started.
            if !state.is_failed_version(&pending.version) {
                state.failed_versions.push(pending.version);
            }
            state.pending = None;
            self.save(state)?;
            return Ok(None);
        }
        let exe_path = self.executable_path(pending.slot, pending.exe_rel_path.as_deref())?;
        if let Some(current) = state.pending.as_mut() {
            current.attempts += 1;
        }
        let pending = state.pending.clone().expect("the pending slot is there");
        self.save(state)?;
        Ok(Some(BootPlan {
            slot: pending.slot,
            version: pending.version,
            exe_path,
            exe_rel_path: pending.exe_rel_path,
            exe_sha256: pending.exe_sha256,
        }))
    }

    /// The program started and told the launcher that it is well.
    ///
    /// The pending slot becomes the active one, and the slot that is left over is returned: it is taken away at the
    /// next start, when the program that may still be running from it is gone.
    pub fn mark_healthy(&self, state: &mut SlotState) -> Result<Option<Slot>> {
        let Some(pending) = state.pending.take() else {
            return Ok(None);
        };
        let old = state.active;
        state.active = pending.slot;
        state.active_version = pending.version;
        // The digest of the new slot comes with it, so that the next start hashes the program of the active
        // slot again and refuses it when it is not the one that was unpacked.
        state.active_sha256 = Some(pending.exe_sha256);
        state.active_exe_rel_path = pending.exe_rel_path;
        state.last_seq = state.last_seq.max(pending.seq);
        self.save(state)?;
        Ok(Some(old))
    }

    /// Remembers what the program of the active slot hashes to.
    ///
    /// This is only for a root that the updater never wrote: the digest of the program that is there is taken
    /// as it is, and every start after that one is checked against it. A slot that the updater staged always
    /// has the digest of what was unpacked, and this is never called for it.
    pub fn remember_active_digest(&self, state: &mut SlotState, digest: Digest) -> Result<()> {
        state.active_sha256 = Some(digest);
        self.save(state)
    }

    /// Checks that the program of a slot is the one the state says, and gives its path.
    ///
    /// This is done right before the program is started and not when the payload was unpacked: between the two lies
    /// the window somebody of the same user waits in.
    #[cfg(test)]
    fn verify_executable(&self, slot: Slot, expected: &Digest) -> Result<PathBuf> {
        self.verify_executable_at(slot, None, expected)
    }

    /// Checks that the program of a slot (at `exe_rel_path` or default) has no symlink/junction components
    /// inside `self.root` and hashes to `expected`.
    pub fn verify_executable_at(
        &self,
        slot: Slot,
        exe_rel_path: Option<&str>,
        expected: &Digest,
    ) -> Result<PathBuf> {
        let path = self.resolve_executable(slot, exe_rel_path)?;
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| UpdaterError::State(format!("{path:?} is outside {}", self.root.display())))?;
        sys::assert_no_symlink_under(&self.root, relative)?;
        let metadata = sys::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(UpdaterError::State(format!("{path:?} is a link")));
        }
        if !metadata.is_file() {
            return Err(UpdaterError::State(format!("{path:?} is not a file")));
        }
        let digest = digest_of_file(&path)?;
        if &digest != expected {
            return Err(UpdaterError::Digest(format!(
                "{path:?} hashes to {digest}, the state says {expected}"
            )));
        }
        Ok(path)
    }

    /// Whether the folder of a slot may be taken away or written over: it is not there, it is empty, or it holds
    /// ShareX. A portable ShareX may sit in a folder with other things, and a `slot_a` of somebody else is theirs.
    pub fn slot_is_free(&self, slot: Slot) -> Result<bool> {
        let path = self.slot_dir(slot);
        let Some(metadata) = sys::symlink_metadata_or_none(&path)? else {
            return Ok(true);
        };
        if !metadata.is_dir() {
            return Ok(false);
        }
        let mut entries = std::fs::read_dir(&path)
            .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
        if entries.next().is_none() {
            return Ok(true);
        }
        // Where ShareX puts its program in a slot: at the top or in the Linux tarball folder, and in `app` for the
        // Windows portable zip.
        for program in [self.resolve_executable(slot, None)?, path.join("app").join(sys::slot_executable_name())] {
            // Anything that cannot be read is not known to be ShareX's.
            if std::fs::symlink_metadata(&program).is_ok_and(|metadata| metadata.is_file()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Takes a slot away. A folder that is not ShareX's stays, see [`Self::slot_is_free`].
    ///
    /// This is done at the next start, not right after the new slot came up: on Windows a running program cannot be
    /// deleted, and a failure here is not a reason to fail the update.
    pub fn collect_slot(&self, slot: Slot) -> Result<bool> {
        let path = self.slot_dir(slot);
        if !path.exists() || !self.slot_is_free(slot)? {
            return Ok(false);
        }
        // Moved out of the way first, so that a removal that is cut short leaves no half of a slot behind: without
        // its program the slot would no longer be known as ShareX's. [`Self::collect_leftovers`] takes it later.
        let old = self.root.join(format!(".old-{}", sys::unique_suffix()));
        sys::rename(&path, &old)?;
        sys::remove_dir_all(&old)?;
        Ok(true)
    }

    /// Takes away what an update that was cut short (a crash, a computer turned off) left in the root: the folder it
    /// was unpacked into, the slot it replaced and a state that was not renamed yet.
    ///
    /// Like [`Self::collect_slot`] this is done at the next start, by the launcher that no ShareX runs beside.
    pub fn collect_leftovers(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let path = entry.path();
            // The type of the entry itself: a link is not a folder here, and is left alone.
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_dir && LEFTOVER_FOLDERS.iter().any(|prefix| name.starts_with(prefix)) {
                let _ = sys::remove_dir_all(&path);
            } else if name.starts_with(&format!(".{STATE_FILE}.new-")) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Validates that `rel` is a safe relative path with normal components only.
fn validate_exe_rel_path(rel: &str) -> Result<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || Path::new(rel).is_absolute() {
        return Err(UpdaterError::State(format!("invalid executable path {rel:?}")));
    }
    let mut clean = PathBuf::new();
    for component in Path::new(rel).components() {
        match component {
            std::path::Component::Normal(part) => clean.push(part),
            _ => return Err(UpdaterError::State(format!("invalid executable path {rel:?}"))),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(UpdaterError::State(format!("invalid executable path {rel:?}")));
    }
    Ok(clean)
}

/// The digest of the bytes of a file, read in pieces rather than whole into memory.
pub fn digest_of_file(path: &Path) -> Result<Digest> {
    let read_error = |error: std::io::Error| UpdaterError::Io(format!("reading {}: {error}", path.display()));
    let mut file = std::fs::File::open(path).map_err(read_error)?;
    crate::sys::digest_of_reader(&mut file).map_err(read_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest as _;

    /// A root of the tests, made fresh.
    ///
    /// Canonicalises the path so macOS's `/var -> /private/var` system symlink is resolved before
    /// `check_root` inspects every path component for links.
    fn root(name: &str) -> SlotStore {
        let path = sharex_test_support::temp_dir(format!("updater-slots-{name}"));
        let path = path.canonicalize().unwrap_or(path);
        crate::test_support::make_private(&path);
        SlotStore::new(path)
    }

    /// The digest of some bytes.
    fn digest(bytes: &[u8]) -> Digest {
        Digest::from_bytes(sha2::Sha256::digest(bytes).into())
    }

    /// Whether the link was made. `false` when Windows doesn't let this user make links, which takes an
    /// administrator or Developer Mode (`ERROR_PRIVILEGE_NOT_HELD`): the test is then skipped, and says so.
    fn link_made(result: std::io::Result<()>) -> bool {
        match result {
            Ok(()) => true,
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(1314) => {
                eprintln!("skipped: this user may not make links ({error})");
                false
            }
            Err(error) => panic!("the link is made: {error}"),
        }
    }

    /// Takes a link to a folder away.
    ///
    /// On Windows a link to a folder is taken away with `remove_dir` and not with `remove_file`: a link that is left
    /// behind makes the next run of the test fail with "AlreadyExists".
    fn remove_directory_link(path: &Path) {
        #[cfg(windows)]
        let _ = std::fs::remove_dir(path);
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(path);
    }

    /// A slot with a program in it that hashes to what the state says.
    fn slot_with_program(store: &SlotStore, slot: Slot, bytes: &[u8]) -> Digest {
        let directory = store.slot_dir(slot);
        std::fs::create_dir_all(&directory).expect("the slot is made");
        std::fs::write(store.executable_of(slot), bytes).expect("the program is written");
        digest(bytes)
    }

    #[test]
    fn a_fresh_root_has_no_state_and_gets_one() {
        let store = root("fresh");
        let state = store.load().expect("the state is read");
        assert_eq!(state.active, Slot::A);
        assert!(state.pending.is_none());

        let mut state = state;
        state.active_version = "0.2.0".to_string();
        state.last_seq = 3;
        store.save(&state).expect("the state is written");

        let read = store.load().expect("the state is read back");
        assert_eq!(read.active_version, "0.2.0");
        assert_eq!(read.last_seq, 3);
        // The temporary file of the write is gone.
        let leftovers: Vec<_> = std::fs::read_dir(store.root())
            .expect("the root is read")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains("new-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn a_stale_temporary_file_of_a_killed_write_does_not_stop_the_next_write() {
        let store = root("stale-temp");
        // A write that was killed left its temporary file behind, and the system handed the number of that process
        // to this one: the write of the state may not fail because of it.
        let stale = store.root().join(format!(".{STATE_FILE}.new-{}", std::process::id()));
        std::fs::write(&stale, b"half a state").expect("the stale file is written");

        let mut state = store.load().expect("the state is read");
        state.active_version = "0.2.0".to_string();
        store.save(&state).expect("the state is written");

        let read = store.load().expect("the state is read back");
        assert_eq!(read.active_version, "0.2.0");
    }

    #[test]
    fn a_state_file_that_is_a_link_is_refused() {
        let store = root("link");
        let target = store.root().join("elsewhere.json");
        std::fs::write(&target, b"{}").expect("the file is written");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, store.root().join(STATE_FILE));
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&target, store.root().join(STATE_FILE));
        if !link_made(made) {
            return;
        }

        let error = store.load().expect_err("the state file is a link");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
    }

    #[test]
    fn a_root_that_is_a_link_is_refused() {
        let real = sharex_test_support::temp_dir("updater-slots-real");
        let link = sharex_test_support::temp_path("updater-slots-rootlink");
        // The link itself is taken away, not what it points at: it is a link, not a folder.
        remove_directory_link(&link);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&real, &link);
        if !link_made(made) {
            let _ = std::fs::remove_dir_all(&real);
            return;
        }

        let store = SlotStore::new(link.clone());
        let error = store.load().expect_err("the root is a link");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
        remove_directory_link(&link);
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_anybody_may_write_into_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let store = root("world-writable");
        std::fs::set_permissions(store.root(), std::fs::Permissions::from_mode(0o777)).expect("the mode is set");
        let error = store.load().expect_err("the root may be written by anybody");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
    }

    #[test]
    fn the_state_holds_what_it_should() {
        let store = root("state");
        let state = store.load().expect("the state is read");
        let path = store.root().join(STATE_FILE);
        store.save(&state).expect("the state is written");
        let bytes = std::fs::read(&path).expect("the file is read");
        let text = String::from_utf8(bytes).expect("the file is text");
        assert!(text.contains("\"active\": \"A\""), "{text}");
        assert!(text.contains("\"max_attempts\": 2") || !text.contains("max_attempts"), "{text}");
    }

    #[test]
    fn a_new_payload_waits_in_the_other_slot_and_is_tried() {
        let store = root("staged");
        let mut state = store.load().expect("the state is read");
        let exe = slot_with_program(&store, Slot::B, b"the new program");

        store
            .stage_complete(&mut state, Slot::B, "0.3.0", exe)
            .expect("the payload is staged");
        assert!(state.pending.is_some());
        assert_eq!(state.active, Slot::A);

        let plan = store.begin_boot(&mut state).expect("the boot begins").expect("the new slot is tried");
        assert_eq!(plan.slot, Slot::B);
        assert_eq!(plan.version, "0.3.0");
        assert_eq!(plan.exe_sha256, exe);
        assert_eq!(plan.exe_path, store.executable_of(Slot::B));
        assert_eq!(state.pending.as_ref().expect("the pending slot").attempts, 1);

        // The state was written, so the try is counted even when the launcher dies with it.
        let read = store.load().expect("the state is read");
        assert_eq!(read.pending.as_ref().expect("the pending slot").attempts, 1);
    }

    #[test]
    fn a_healthy_start_promotes_the_slot_and_leaves_the_old_one() {
        let store = root("healthy");
        let mut state = store.load().expect("the state is read");
        let exe = slot_with_program(&store, Slot::B, b"the new program");
        store
            .stage_complete(&mut state, Slot::B, "0.3.0", exe)
            .expect("the payload is staged");
        store.begin_boot(&mut state).expect("the boot begins");

        let old = store.mark_healthy(&mut state).expect("the slot is healthy").expect("the old slot is left");
        assert_eq!(old, Slot::A);
        assert_eq!(state.active, Slot::B);
        assert_eq!(state.active_version, "0.3.0");
        assert!(state.pending.is_none());

        let read = store.load().expect("the state is read");
        assert_eq!(read.active, Slot::B);
        assert_eq!(read.active_version, "0.3.0");
    }

    #[test]
    fn a_version_that_fails_twice_goes_on_the_skiplist_and_the_old_slot_starts() {
        let store = root("rollback");
        let mut state = store.load().expect("the state is read");
        let exe = slot_with_program(&store, Slot::B, b"the broken program");
        store
            .stage_complete(&mut state, Slot::B, "0.3.0", exe)
            .expect("the payload is staged");

        // The first try: the program crashes.
        let plan = store.begin_boot(&mut state).expect("the boot begins").expect("the new slot is tried");
        assert_eq!(plan.slot, Slot::B);
        // The second try: the program crashes again.
        let plan = store.begin_boot(&mut state).expect("the boot begins").expect("the new slot is tried");
        assert_eq!(plan.slot, Slot::B);
        assert_eq!(state.pending.as_ref().expect("the pending slot").attempts, 2);

        // The third start: the version is on the skiplist and the old slot runs.
        let plan = store.begin_boot(&mut state).expect("the boot begins");
        assert!(plan.is_none(), "the old slot starts instead");
        assert!(state.pending.is_none());
        assert!(state.is_failed_version("0.3.0"), "the version is on the skiplist");

        let read = store.load().expect("the state is read");
        assert!(read.is_failed_version("0.3.0"));
        assert_eq!(read.active, Slot::A);
    }

    #[test]
    fn a_failed_version_is_never_offered_again() {
        let store = root("skiplist");
        let mut state = store.load().expect("the state is read");
        state.failed_versions.push("0.3.0".to_string());
        store.save(&state).expect("the state is written");
        let read = store.load().expect("the state is read");
        assert!(read.is_failed_version("0.3.0"));
        assert!(!read.is_failed_version("0.4.0"));
    }

    #[test]
    fn a_plain_file_in_a_slot_does_not_hide_the_program_below_it() {
        let store = root("plain-file");
        let slot = store.slot_dir(Slot::A);
        let app = slot.join("ShareX-0.3.0-linux-x64").join("app");
        std::fs::create_dir_all(&app).expect("the folders are made");
        // Looking below a file is `ENOTDIR` on Unix. The folder is read in no particular order, so several
        // files make it all but sure that one is looked at before the program is found.
        for index in 0..16 {
            std::fs::write(slot.join(format!("readme-{index}.txt")), b"notes").expect("the file is written");
        }
        let program = app.join(sys::slot_executable_name());
        std::fs::write(&program, b"the program").expect("the program is written");
        assert_eq!(store.resolve_executable(Slot::A, None).expect("the program is found"), program);

        // With no program at all the answer is the default path, not an error.
        std::fs::remove_file(&program).expect("removed");
        assert_eq!(store.resolve_executable(Slot::A, None).expect("no error"), store.executable_of(Slot::A));
    }

    #[test]
    fn the_program_of_a_slot_is_hashed_again_before_it_starts() {
        let store = root("verify");
        let exe = slot_with_program(&store, Slot::B, b"the new program");
        let path = store.verify_executable(Slot::B, &exe).expect("the program is the one the state says");
        assert_eq!(path, store.executable_of(Slot::B));

        let error = store
            .verify_executable(Slot::B, &digest(b"something else"))
            .expect_err("the program is not the one the state says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn the_old_slot_is_taken_away_when_it_is_time() {
        let store = root("collect");
        slot_with_program(&store, Slot::A, b"the old program");
        assert!(store.collect_slot(Slot::A).expect("the slot is taken away"));
        assert!(!store.slot_dir(Slot::A).exists());
        // A slot that is not there is not an error.
        assert!(!store.collect_slot(Slot::A).expect("the slot is not there"));
    }

    #[test]
    fn a_folder_that_is_not_sharexs_is_not_taken_away() {
        let store = root("foreign");
        let folder = store.slot_dir(Slot::A);
        std::fs::create_dir_all(&folder).expect("the folder is made");
        std::fs::write(folder.join("notes.txt"), b"mine").expect("the file is written");

        assert!(!store.slot_is_free(Slot::A).expect("read"));
        assert!(!store.collect_slot(Slot::A).expect("left alone"));
        assert_eq!(std::fs::read(folder.join("notes.txt")).expect("still there"), b"mine");

        // An empty folder holds nothing to lose.
        std::fs::remove_file(folder.join("notes.txt")).expect("removed");
        assert!(store.collect_slot(Slot::A).expect("the empty folder is taken away"));
    }

    #[test]
    fn what_an_update_cut_short_left_is_taken_away() {
        let store = root("leftovers");
        slot_with_program(&store, Slot::A, b"the program");
        store.save(&SlotState::default()).expect("the state is written");
        let staging = crate::extract::create_staging_dir(store.root()).expect("the staging folder is made");
        std::fs::write(staging.join("sharex"), b"half").expect("a file is unpacked");
        std::fs::create_dir(store.root().join(".old-1-2")).expect("the old slot is there");
        let state = store.root().join(format!(".{STATE_FILE}.new-{}", sys::unique_suffix()));
        std::fs::write(&state, b"{").expect("a state is half written");
        std::fs::write(store.root().join("notes.txt"), b"mine").expect("another file is there");

        store.collect_leftovers();
        assert!(!staging.exists() && !store.root().join(".old-1-2").exists() && !state.exists());
        assert!(store.executable_of(Slot::A).exists() && store.root().join(STATE_FILE).exists());
        assert!(store.root().join("notes.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_ancestor_symlink_above_the_root_is_allowed() {
        let base = sharex_test_support::temp_path("updater-ancestor");
        let real_parent = base.join("real_parent");
        let real_root = real_parent.join("updater");
        std::fs::create_dir_all(&real_root).expect("the root is made");
        let link_parent = base.join("link_parent");
        std::os::unix::fs::symlink(&real_parent, &link_parent).expect("the ancestor link is made");

        let store = SlotStore::new(link_parent.join("updater"));
        let state = store.load().expect("ancestor symlink above root is allowed");
        assert_eq!(state.active, Slot::A);
    }

    /// 0.4.1 refuses a state without the numbers of the manifests, and a release whose number is not above the last.
    #[test]
    fn the_state_can_be_read_by_a_version_that_counts_manifests() {
        let store = root("old-reader");
        let mut state = store.load().expect("the state is read");
        state.last_seq = 11;
        store.stage_complete(&mut state, Slot::B, "0.5.0", digest(b"x")).expect("the payload is staged");
        let text = std::fs::read_to_string(store.root().join(STATE_FILE)).expect("the state is there");
        assert!(text.contains("\"seq\": 11") && text.contains("\"last_seq\": 11"), "{text}");
        store.mark_healthy(&mut state).expect("the slot is healthy");
        assert_eq!(state.last_seq, 11, "the number does not grow past the releases");
    }

    #[test]
    fn a_payload_may_not_go_into_the_running_slot() {
        let store = root("same-slot");
        let mut state = store.load().expect("the state is read");
        let error = store
            .stage_complete(&mut state, Slot::A, "0.3.0", digest(b"x"))
            .expect_err("the running slot may not be touched");
        assert!(matches!(error, UpdaterError::State(_)), "{error}");
    }
}
