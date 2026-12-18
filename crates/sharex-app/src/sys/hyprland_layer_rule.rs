//! Runtime Hyprland layer rule for Region Capture (`^sharex-region$`): disables Hyprland's `layersIn` fade-in
//! animation over `.socket.sock` at startup and whenever `configreloaded>>` arrives on `.socket2.sock`, without
//! modifying any user files under `~/.config/hypr/` and without setting `no_screen_share`.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SOCKET_TIMEOUT: Duration = Duration::from_millis(150);
const LUA_LAYER_RULE: &str = "/eval hl.layer_rule({ match = { namespace = \"^sharex-region$\" }, no_anim = true, animation = \"none\" })";
const KEYWORD_MODERN_NO_ANIM: &str = "/keyword layerrule no_anim on, match:namespace ^sharex-region$";
const KEYWORD_MODERN_ANIM_NONE: &str = "/keyword layerrule animation none, match:namespace ^sharex-region$";
const KEYWORD_LEGACY_NO_ANIM: &str = "/keyword layerrule noanim, ^sharex-region$";
const KEYWORD_LEGACY_ANIM_NONE: &str = "/keyword layerrule animation none, ^sharex-region$";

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

fn send_request(cmd_socket: &Path, command: &str) -> Option<String> {
    let mut stream = UnixStream::connect(cmd_socket).ok()?;
    let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
    stream.write_all(command.as_bytes()).ok()?;
    let mut out = String::new();
    stream.take(16 * 1024).read_to_string(&mut out).ok()?;
    Some(out)
}

fn apply_layer_rule(cmd_socket: &Path) -> bool {
    if send_request(cmd_socket, LUA_LAYER_RULE).is_some_and(|r| r.trim() == "ok") {
        log::debug!("applied Hyprland Lua layer rule for ^sharex-region$");
        return true;
    }
    if send_request(cmd_socket, KEYWORD_MODERN_NO_ANIM).is_some_and(|r| r.trim() == "ok") {
        let _ = send_request(cmd_socket, KEYWORD_MODERN_ANIM_NONE);
        log::debug!("applied Hyprland keyword layerrule (match:namespace) for ^sharex-region$");
        return true;
    }
    if send_request(cmd_socket, KEYWORD_LEGACY_NO_ANIM).is_some_and(|r| r.trim() == "ok") {
        let _ = send_request(cmd_socket, KEYWORD_LEGACY_ANIM_NONE);
        log::debug!("applied Hyprland legacy keyword layerrule for ^sharex-region$");
        return true;
    }
    false
}

fn run_worker(cmd_socket: &Path, event_socket: &Path, stopped: &AtomicBool) {
    apply_layer_rule(cmd_socket);
    if !event_socket.exists() {
        return;
    }
    let Ok(stream) = UnixStream::connect(event_socket) else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while !stopped.load(Ordering::Relaxed) {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if line.starts_with("configreloaded>>") && !stopped.load(Ordering::Relaxed) {
                    apply_layer_rule(cmd_socket);
                }
            }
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
        let path = std::env::temp_dir().join(format!("sharex-hypr-layer-lua-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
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
        let base = std::env::temp_dir().join(format!("sharex-hypr-layer-kw-{}", std::process::id()));
        let cmd_path = base.with_extension("cmd.sock");
        let evt_path = base.with_extension("evt.sock");
        let _ = std::fs::remove_file(&cmd_path);
        let _ = std::fs::remove_file(&evt_path);
        let cmd_listener = UnixListener::bind(&cmd_path).expect("mock cmd socket");
        let evt_listener = UnixListener::bind(&evt_path).expect("mock evt socket");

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
            }
            seen
        });
        let evt_server = std::thread::spawn(move || {
            let mut stream = evt_listener.incoming().next().unwrap().unwrap();
            stream.write_all(b"workspace>>2\nconfigreloaded>>\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
        });

        let stopped = Arc::new(AtomicBool::new(false));
        run_worker(&cmd_path, &evt_path, &stopped);
        UnixStream::connect(&cmd_path).unwrap().write_all(b"stop").unwrap();
        evt_server.join().unwrap();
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
}
