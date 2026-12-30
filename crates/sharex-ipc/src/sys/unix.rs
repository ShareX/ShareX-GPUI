//! Linux and macOS: a Unix domain socket `<dir>/<key>.sock` (mode 0600) in a private directory (mode 0700, owned by the
//! user), and `<dir>/<key>.lock`, an advisory lock held for the life of the first instance. The kernel drops the lock when
//! the process dies, so a socket a crash left behind is recognised as stale and replaced.

use crate::Location;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments and cannot fail.
    unsafe { geteuid() }
}

/// Who the channel belongs to: the effective user id.
pub fn user_id() -> String {
    euid().to_string()
}

/// The directory of the socket: `$XDG_RUNTIME_DIR/sharex` when that runtime folder is ours and closed to others; else a
/// private cache folder, which the system does not purge like a temporary one (`~/Library/Caches/sharex` on macOS,
/// `$XDG_CACHE_HOME/sharex` or `~/.cache/sharex`), in a cache folder that is ours.
pub fn default_dir() -> io::Result<PathBuf> {
    let uid = euid();
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let owned = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.uid() == uid);
    if let Some(runtime) = absolute("XDG_RUNTIME_DIR")
        && std::fs::symlink_metadata(&runtime).is_ok_and(|m| m.is_dir() && check_private(m.uid(), m.mode(), uid, "").is_ok())
    {
        return Ok(runtime.join("sharex"));
    }
    let home = absolute("HOME").filter(|h| owned(h));
    let caches = if cfg!(target_os = "macos") {
        vec![home.map(|h| h.join("Library").join("Caches"))]
    } else {
        vec![absolute("XDG_CACHE_HOME"), home.map(|h| h.join(".cache"))]
    };
    for cache in caches.into_iter().flatten() {
        // A cache folder that does not exist yet is created inside the home folder, which is ours.
        if owned(&cache) || !cache.exists() {
            return Ok(cache.join("sharex"));
        }
    }
    Ok(std::env::temp_dir().join(format!("sharex-{uid}")))
}

/// Why a directory or socket may not be used: it must belong to this user and nobody else may reach it.
pub(crate) fn check_private(owner: u32, mode: u32, expected_owner: u32, what: &str) -> Result<(), String> {
    if owner != expected_owner {
        return Err(format!("{what} belongs to another user (uid {owner})"));
    }
    if mode & 0o077 != 0 {
        return Err(format!("{what} is accessible to other users (mode {:o})", mode & 0o7777));
    }
    Ok(())
}

fn denied(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// The owner of a file, as the system reports it; tests replace it to play another user.
pub(crate) type OwnerOf<'a> = &'a dyn Fn(&Path, &std::fs::Metadata) -> u32;

fn real_owner(_: &Path, meta: &std::fs::Metadata) -> u32 {
    meta.uid()
}

/// Creates the directory with mode 0700 when it is missing, and accepts it only when it is a real directory (no symlink)
/// owned by `uid`, closed to others, and holds no lock or socket of this key that belongs to somebody else. An existing
/// directory is never loosened or tightened: one that is not as expected is not ours to reuse.
pub(crate) fn check_dir(dir: &Path, uid: u32, key: &str, owner_of: OwnerOf) -> io::Result<()> {
    match std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(denied(format!("{} is not a directory", dir.display())));
    }
    check_private(owner_of(dir, &meta), meta.mode(), uid, &dir.display().to_string()).map_err(denied)?;
    for extension in ["lock", "sock"] {
        let path = dir.join(format!("{key}.{extension}"));
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            let owner = owner_of(&path, &meta);
            if owner != uid {
                return Err(denied(format!("{} belongs to another user (uid {owner})", path.display())));
            }
        }
    }
    Ok(())
}

/// The directory to use: the wanted one, else a per-user sibling (`<name>-<uid>`) when the wanted one is taken by another
/// user or open to others, but only when the folder that holds both is ours. Launches of the same user always pick the
/// same one.
pub(crate) fn usable_dir(loc: &Location, uid: u32, owner_of: OwnerOf) -> io::Result<PathBuf> {
    let first = check_dir(&loc.dir, uid, &loc.key, owner_of);
    let Err(first) = first else { return Ok(loc.dir.clone()) };
    log::debug!("single instance: not using {}: {first}", loc.dir.display());
    let (Some(parent), Some(name)) = (loc.dir.parent(), loc.dir.file_name()) else { return Err(first) };
    let parent_ours = std::fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir() && owner_of(parent, &m) == uid);
    if !parent_ours {
        return Err(first);
    }
    let sibling = parent.join(format!("{}-{uid}", name.to_string_lossy()));
    check_dir(&sibling, uid, &loc.key, owner_of)?;
    Ok(sibling)
}

pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
    /// Holds the lock; closing it (also when the process dies) releases it.
    _lock: File,
}

impl Listener {
    /// Becomes the first instance: takes the lock, removes a stale socket and listens. `Ok(None)` when another instance
    /// holds the lock.
    pub fn bind(loc: &Location) -> io::Result<Option<Listener>> {
        let dir = usable_dir(loc, euid(), &real_owner)?;
        let lock = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(format!("{}.lock", loc.key)))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let path = dir.join(format!("{}.sock", loc.key));
        // The lock is ours, so whatever socket is here belongs to an instance that is gone.
        match std::fs::remove_file(&path) {
            Ok(()) => log::info!("removed the stale socket {}", path.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        // Bind under another name, close it to others, then move it into place: a launch that looks at the real name
        // never sees a socket with the umask's permissions.
        let staging = dir.join(format!("{}.{}.tmp", loc.key, std::process::id()));
        let _ = std::fs::remove_file(&staging);
        let listener = UnixListener::bind(&staging)?;
        let placed = std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600)).and_then(|()| std::fs::rename(&staging, &path));
        if let Err(e) = placed {
            let _ = std::fs::remove_file(&staging);
            return Err(e);
        }
        Ok(Some(Listener { listener, path, _lock: lock }))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.listener.accept().map(|(s, _)| Stream(s))
    }

    /// Removes the socket when dropped: the listener lives on its thread until the process ends, so `main` holds this to
    /// leave no socket behind after a clean exit.
    pub fn cleanup(&self) -> Cleanup {
        Cleanup(self.path.clone())
    }
}

pub struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Connects to the running instance, after checking that the socket is ours and private. A socket that is not closed to
/// others yet is reported as `WouldBlock` (not ready), which the caller retries.
pub fn connect(loc: &Location) -> io::Result<Stream> {
    let path = usable_dir(loc, euid(), &real_owner)?.join(format!("{}.sock", loc.key));
    let meta = std::fs::symlink_metadata(&path)?;
    if !meta.file_type().is_socket() {
        return Err(denied(format!("{} is not a socket", path.display())));
    }
    match check_private(meta.uid(), meta.mode(), euid(), &path.display().to_string()) {
        Ok(()) => {}
        Err(message) if meta.uid() == euid() => return Err(io::Error::new(io::ErrorKind::WouldBlock, message)),
        Err(message) => return Err(denied(message)),
    }
    UnixStream::connect(&path).map(Stream)
}

pub struct Stream(UnixStream);

impl Stream {
    /// Limits how long one read or write may block.
    pub fn set_timeout(&self, timeout: Duration) -> io::Result<()> {
        self.0.set_read_timeout(Some(timeout))?;
        self.0.set_write_timeout(Some(timeout))
    }

    /// The server's end of an exchange; the reply is already in the socket.
    pub fn finish(self) {}
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Starts `exe` with `args`. There is no elevation prompt here: ShareX runs as the user, and `as_admin` starts it the same.
pub fn start_process(exe: &Path, args: &[String], _as_admin: bool) -> io::Result<()> {
    std::process::Command::new(exe).args(args).spawn().map(|_| ())
}

/// Waits up to `timeout` for process `pid` to exit (`-restart-after`): `/proc/<pid>` on Linux, `kill -0` elsewhere.
pub fn wait_for_exit(pid: u32, timeout: Duration) {
    let alive = || {
        if cfg!(target_os = "linux") {
            Path::new(&format!("/proc/{pid}")).exists()
        } else {
            std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success())
        }
    };
    let end = std::time::Instant::now() + timeout;
    while alive() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The installer's app mutex is a Windows object; there is nothing to hold here.
pub fn hold_app_mutex() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    fn sock(loc: &Location) -> PathBuf {
        loc.dir.join(format!("{}.sock", loc.key))
    }

    fn mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn private_check_rejects_foreign_owner_and_loose_mode() {
        assert!(check_private(1000, 0o140600, 1000, "s").is_ok());
        assert!(check_private(1000, 0o140700, 1000, "s").is_ok());
        let foreign = check_private(0, 0o140600, 1000, "s").unwrap_err();
        assert!(foreign.contains("another user"), "{foreign}");
        for loose in [0o140660, 0o140606, 0o140666, 0o140644] {
            let e = check_private(1000, loose, 1000, "s").unwrap_err();
            assert!(e.contains("accessible to other users"), "{e}");
        }
    }

    #[test]
    fn a_new_dir_is_0700_and_an_existing_loose_or_foreign_one_is_refused_untouched() {
        let base = test_dir();
        let dir = base.path().join("a").join("sharex");
        check_dir(&dir, euid(), "k", &real_owner).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        mode(&dir, 0o755);
        assert!(check_dir(&dir, euid(), "k", &real_owner).is_err());
        assert_eq!(std::fs::metadata(&dir).unwrap().mode() & 0o777, 0o755, "not loosened or tightened behind our back");
        mode(&dir, 0o700);
        assert!(check_dir(&dir, euid().wrapping_add(1), "k", &real_owner).is_err(), "another user's directory");
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(check_dir(&link, euid(), "k", &real_owner).is_err(), "a symlink");
    }

    #[test]
    fn a_loose_directory_falls_back_to_a_per_user_sibling() {
        let base = test_dir();
        let wanted = base.path().join("sharex");
        std::fs::create_dir_all(&wanted).unwrap();
        mode(&wanted, 0o755);
        let loc = Location { dir: wanted.clone(), key: "k".into() };
        let used = usable_dir(&loc, euid(), &real_owner).unwrap();
        assert_eq!(used, base.path().join(format!("sharex-{}", euid())));
        // The same answer every time, so the client finds the first instance's socket.
        assert_eq!(usable_dir(&loc, euid(), &real_owner).unwrap(), used);
        let first = Listener::bind(&loc).unwrap().unwrap();
        assert!(connect(&loc).is_ok());
        drop(first);
        // With nothing usable at all, there is an error instead of a guess.
        assert!(usable_dir(&loc, euid().wrapping_add(1), &real_owner).is_err());
    }

    #[test]
    fn a_foreign_lock_file_is_not_reused() {
        let base = test_dir();
        let loc = Location { dir: base.path().join("sharex"), key: "k".into() };
        drop(Listener::bind(&loc).unwrap().unwrap());
        let lock = loc.dir.join("k.lock");
        assert!(lock.exists());
        // Everything is ours except that lock file, which another user is said to own.
        let other = euid().wrapping_add(1);
        let owner_of = |path: &Path, meta: &std::fs::Metadata| if path == lock { other } else { meta.uid() };
        let e = check_dir(&loc.dir, euid(), "k", &owner_of).unwrap_err();
        assert!(e.to_string().contains("k.lock") && e.to_string().contains("another user"), "{e}");
        // So the launch goes to the per-user sibling instead of failing.
        assert_eq!(usable_dir(&loc, euid(), &owner_of).unwrap(), base.path().join(format!("sharex-{}", euid())));
        // A sibling is only made inside a folder that is ours.
        let parent = base.path();
        let parent_foreign = |path: &Path, meta: &std::fs::Metadata| if path == lock || path == parent { other } else { meta.uid() };
        assert!(usable_dir(&loc, euid(), &parent_foreign).is_err());
    }

    #[test]
    fn connect_refuses_a_non_socket_and_waits_for_a_loose_one() {
        let base = test_dir();
        let loc = Location { dir: base.path().join("sharex"), key: "k".into() };
        let first = Listener::bind(&loc).unwrap().unwrap();
        mode(&sock(&loc), 0o666);
        assert_eq!(connect(&loc).err().expect("loose").kind(), io::ErrorKind::WouldBlock);
        mode(&sock(&loc), 0o600);
        assert!(connect(&loc).is_ok());
        drop(first);

        std::fs::write(sock(&loc), b"x").unwrap();
        assert_eq!(connect(&loc).err().unwrap().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn the_socket_is_never_visible_with_loose_permissions() {
        let base = test_dir();
        let loc = Location { dir: base.path().join("sharex"), key: "k".into() };
        let first = Listener::bind(&loc).unwrap().unwrap();
        assert_eq!(std::fs::metadata(sock(&loc)).unwrap().mode() & 0o777, 0o600);
        let leftovers: Vec<_> = std::fs::read_dir(&loc.dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(leftovers.is_empty());
        drop(first);
    }

    #[test]
    fn a_second_bind_finds_the_lock_taken_and_a_stale_socket_is_replaced() {
        let base = test_dir();
        let loc = Location { dir: base.path().join("sharex"), key: "k".into() };
        let first = Listener::bind(&loc).unwrap().expect("first instance");
        assert!(Listener::bind(&loc).unwrap().is_none(), "the lock is held");
        drop(first);
        assert!(!sock(&loc).exists(), "a clean exit removes the socket");

        // A crash leaves the socket behind with nobody listening and nobody holding the lock.
        drop(UnixListener::bind(sock(&loc)).unwrap());
        mode(&sock(&loc), 0o600);
        assert!(sock(&loc).exists());
        assert_eq!(connect(&loc).err().unwrap().kind(), io::ErrorKind::ConnectionRefused);
        let again = Listener::bind(&loc).unwrap().expect("the stale socket is replaced");
        assert!(connect(&loc).is_ok());
        drop(again);
    }
}
