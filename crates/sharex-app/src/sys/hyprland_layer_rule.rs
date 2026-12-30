//! Runtime Hyprland layer rule for ShareX's layer surfaces (Region Capture, notifications, menus): disables Hyprland's
//! `layersIn` and `layersOut` animations, as a capture reads the screen right after they close and would have one that
//! still fades out in it. The rule goes over `.socket.sock` at startup and whenever `configreloaded>>` arrives on
//! `.socket2.sock`, without modifying any user files under `~/.config/hypr/` and without setting `no_screen_share`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SOCKET_TIMEOUT: Duration = Duration::from_millis(150);
const EVENT_READ_TIMEOUT: Duration = Duration::from_millis(250);
const INITIAL_RETRY_BACKOFF: Duration = Duration::from_millis(100);
const MAX_RETRY_BACKOFF: Duration = Duration::from_secs(2);
const SHUTDOWN_POLL_SLICE: Duration = Duration::from_millis(25);
const LUA_LAYER_RULE: &str = "/eval hl.layer_rule({ match = { namespace = \"^sharex-(region|toast|menu)$\" }, no_anim = true, animation = \"none\" })";
const KEYWORD_MODERN_NO_ANIM: &str = "/keyword layerrule no_anim on, match:namespace ^sharex-(region|toast|menu)$";
const KEYWORD_MODERN_ANIM_NONE: &str = "/keyword layerrule animation none, match:namespace ^sharex-(region|toast|menu)$";
const KEYWORD_LEGACY_NO_ANIM: &str = "/keyword layerrule noanim, ^sharex-(region|toast|menu)$";
const KEYWORD_LEGACY_ANIM_NONE: &str = "/keyword layerrule animation none, ^sharex-(region|toast|menu)$";

/// Guard keeping the background Hyprland layer-rule watcher stopped on app shutdown.
pub struct WatcherHandle {
    stopped: Arc<AtomicBool>,
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// Starts the off-UI-thread Hyprland layer-rule applier and `configreloaded>>` watcher if running unsandboxed on
/// Hyprland. Returns `None` outside Hyprland or inside a sandbox.
pub fn start() -> Option<WatcherHandle> {
    if ashpd::is_sandboxed() {
        return None;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let (cmd_socket, event_socket) = socket_paths(Path::new(&runtime), &sig)?;
    if !cmd_socket.exists() {
        return None;
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let worker_stopped = stopped.clone();
    std::thread::Builder::new()
        .name("sharex-hypr-layer-rule".into())
        .spawn(move || run_worker(&cmd_socket, &event_socket, &worker_stopped))
        .ok()?;
    Some(WatcherHandle { stopped })
}

fn socket_paths(runtime_dir: &Path, signature: &str) -> Option<(PathBuf, PathBuf)> {
    if signature.trim().is_empty() || signature.contains('/') || signature == ".." || signature == "." {
        return None;
    }
    let dir = runtime_dir.join("hypr").join(signature);
    Some((dir.join(".socket.sock"), dir.join(".socket2.sock")))
}

fn connect_with_timeout(path: &Path, timeout: Duration) -> std::io::Result<UnixStream> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "socket path length out of range"));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes) {
        *dst = src as libc::c_char;
    }
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let path_offset = std::mem::offset_of!(libc::sockaddr_un, sun_path);
    let addr_len = (path_offset + bytes.len() + 1) as libc::socklen_t;
    let rc = unsafe { libc::connect(owned.as_raw_fd(), (&addr as *const libc::sockaddr_un).cast(), addr_len) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(err);
        }
        let mut pfd = libc::pollfd { fd: owned.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        let timeout_ms = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
        let poll_rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if poll_rc == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "socket connect timed out"));
        }
        if poll_rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut sock_err: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        if unsafe { libc::getsockopt(owned.as_raw_fd(), libc::SOL_SOCKET, libc::SO_ERROR, (&mut sock_err as *mut libc::c_int).cast(), &mut len) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if sock_err != 0 {
            return Err(std::io::Error::from_raw_os_error(sock_err));
        }
    }
    let flags = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(UnixStream::from(owned))
}

fn send_request(cmd_socket: &Path, command: &str) -> Option<String> {
    let mut stream = connect_with_timeout(cmd_socket, SOCKET_TIMEOUT).ok()?;
    let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
    stream.write_all(command.as_bytes()).ok()?;
    let mut out = String::new();
    stream.take(16 * 1024).read_to_string(&mut out).ok()?;
    Some(out)
}

fn apply_layer_rule(cmd_socket: &Path) -> bool {
    if send_request(cmd_socket, LUA_LAYER_RULE).is_some_and(|r| r.trim() == "ok") {
        log::debug!("applied Hyprland Lua layer rule for ^sharex-(region|toast|menu)$");
        return true;
    }
    if send_request(cmd_socket, KEYWORD_MODERN_NO_ANIM).is_some_and(|r| r.trim() == "ok") {
        let _ = send_request(cmd_socket, KEYWORD_MODERN_ANIM_NONE);
        log::debug!("applied Hyprland keyword layerrule (match:namespace) for ^sharex-(region|toast|menu)$");
        return true;
    }
    if send_request(cmd_socket, KEYWORD_LEGACY_NO_ANIM).is_some_and(|r| r.trim() == "ok") {
        let _ = send_request(cmd_socket, KEYWORD_LEGACY_ANIM_NONE);
        log::debug!("applied Hyprland legacy keyword layerrule for ^sharex-(region|toast|menu)$");
        return true;
    }
    false
}

fn sleep_until_stopped(duration: Duration, stopped: &AtomicBool) -> bool {
    let deadline = std::time::Instant::now() + duration;
    while !stopped.load(Ordering::Acquire) {
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep((deadline - now).min(SHUTDOWN_POLL_SLICE));
    }
    true
}

fn run_worker(cmd_socket: &Path, event_socket: &Path, stopped: &AtomicBool) {
    apply_layer_rule(cmd_socket);
    let mut backoff = INITIAL_RETRY_BACKOFF;
    let mut reconnecting = false;
    while !stopped.load(Ordering::Acquire) {
        let Ok(stream) = connect_with_timeout(event_socket, SOCKET_TIMEOUT) else {
            if sleep_until_stopped(backoff, stopped) {
                break;
            }
            backoff = (backoff * 2).min(MAX_RETRY_BACKOFF);
            continue;
        };
        if reconnecting {
            apply_layer_rule(cmd_socket);
        }
        reconnecting = true;
        let _ = stream.set_read_timeout(Some(EVENT_READ_TIMEOUT));
        let mut reader = BufReader::new(stream);
        // Bytes, not text: a window title in an event need not be UTF-8, and a read that times out keeps what it got.
        let mut line = Vec::new();
        let mut saw_event = false;
        while !stopped.load(Ordering::Acquire) {
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    saw_event = true;
                    backoff = INITIAL_RETRY_BACKOFF;
                    if line.starts_with(b"configreloaded>>") && !stopped.load(Ordering::Acquire) {
                        apply_layer_rule(cmd_socket);
                    }
                    line.clear();
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {
                    continue;
                }
                Err(_) => break,
            }
        }
        if stopped.load(Ordering::Acquire) {
            break;
        }
        let wait = if saw_event { INITIAL_RETRY_BACKOFF } else { backoff };
        if sleep_until_stopped(wait, stopped) {
            break;
        }
        if !saw_event {
            backoff = (backoff * 2).min(MAX_RETRY_BACKOFF);
        } else {
            backoff = INITIAL_RETRY_BACKOFF;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn socket_paths_rejects_traversal() {
        let rt = Path::new("/run/user/1000");
        assert!(socket_paths(rt, "").is_none());
        assert!(socket_paths(rt, "..").is_none());
        assert!(socket_paths(rt, "a/b").is_none());
        assert_eq!(
            socket_paths(rt, "sig_1"),
            Some((
                PathBuf::from("/run/user/1000/hypr/sig_1/.socket.sock"),
                PathBuf::from("/run/user/1000/hypr/sig_1/.socket2.sock"),
            ))
        );
    }

    #[test]
    fn applies_lua_rule_without_screen_share_exclusion() {
        let path = sharex_test_support::temp_path("hypr-layer-lua.sock");
        let listener = UnixListener::bind(&path).expect("mock cmd socket");
        let server = std::thread::spawn(move || {
            let mut stream = listener.incoming().next().unwrap().unwrap();
            let mut buf = [0u8; 512];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(b"ok").unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        assert!(apply_layer_rule(&path));
        let req = server.join().unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(req, LUA_LAYER_RULE);
        assert!(!req.contains("no_screen_share"));
    }

    #[test]
    fn falls_back_to_keyword_and_reapplies_on_config_reload() {
        let base = sharex_test_support::temp_path("hypr-layer-kw");
        let cmd_path = base.with_extension("cmd.sock");
        let evt_path = base.with_extension("evt.sock");
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&evt_path);
        let cmd_listener = UnixListener::bind(&cmd_path).expect("mock cmd socket");
        let evt_listener = UnixListener::bind(&evt_path).expect("mock evt socket");

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let cmd_server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for stream in cmd_listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 512];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req == "stop" {
                    break;
                }
                let reply = if req.starts_with("/eval") { "unknown request" } else { "ok" };
                stream.write_all(reply.as_bytes()).unwrap();
                seen.push(req);
                // Three requests when it starts and three after the reload.
                if seen.len() == 6 {
                    let _ = done_tx.send(());
                }
            }
            seen
        });
        let evt_server = std::thread::spawn(move || {
            let mut stream = evt_listener.incoming().next().unwrap().unwrap();
            stream.write_all(b"workspace>>2\nconfigreloaded>>\n").unwrap();
            // Kept open until the worker stops, so it never connects again.
            stream
        });

        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let cmd_for_worker = cmd_path.clone();
        let evt_for_worker = evt_path.clone();
        let worker = std::thread::spawn(move || run_worker(&cmd_for_worker, &evt_for_worker, &worker_stopped));
        let event_stream = evt_server.join().unwrap();
        done_rx.recv_timeout(Duration::from_secs(10)).expect("expected initial + reload applies");
        stopped.store(true, Ordering::Release);
        worker.join().unwrap();
        drop(event_stream);
        UnixStream::connect(&cmd_path).unwrap().write_all(b"stop").unwrap();
        let seen = cmd_server.join().unwrap();
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&evt_path);

        assert_eq!(
            seen,
            vec![
                LUA_LAYER_RULE,
                KEYWORD_MODERN_NO_ANIM,
                KEYWORD_MODERN_ANIM_NONE,
                LUA_LAYER_RULE,
                KEYWORD_MODERN_NO_ANIM,
                KEYWORD_MODERN_ANIM_NONE,
            ]
        );
    }

    #[test]
    fn retries_after_transient_eof_and_handles_later_reload() {
        let base = sharex_test_support::temp_path("hypr-layer-retry");
        let cmd_path = base.with_extension("cmd.sock");
        let evt_path = base.with_extension("evt.sock");
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&evt_path);
        let cmd_listener = UnixListener::bind(&cmd_path).expect("mock cmd socket");
        let evt_listener = UnixListener::bind(&evt_path).expect("mock evt socket");

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let cmd_server = std::thread::spawn(move || {
            let mut count = 0usize;
            for stream in cmd_listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 512];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req == "stop" {
                    break;
                }
                stream.write_all(b"ok").unwrap();
                count += 1;
                if count == 3 {
                    let _ = done_tx.send(());
                }
            }
            count
        });
        let evt_server = std::thread::spawn(move || {
            // First connection drops cleanly (EOF) before any reload.
            let first = evt_listener.incoming().next().unwrap().unwrap();
            drop(first);
            // Second connection delivers configreloaded>> after reconnect.
            let mut second = evt_listener.incoming().next().unwrap().unwrap();
            second.write_all(b"configreloaded>>\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
        });

        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let cmd_for_worker = cmd_path.clone();
        let evt_for_worker = evt_path.clone();
        let worker = std::thread::spawn(move || run_worker(&cmd_for_worker, &evt_for_worker, &worker_stopped));

        done_rx.recv_timeout(Duration::from_secs(3)).expect("expected initial + reconnect + reload applies");
        stopped.store(true, Ordering::Release);
        worker.join().unwrap();
        evt_server.join().unwrap();
        UnixStream::connect(&cmd_path).unwrap().write_all(b"stop").unwrap();
        let count = cmd_server.join().unwrap();
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&evt_path);
        assert!(count >= 3, "expected at least 3 layer rule applies across transient EOF, got {count}");
    }
}
