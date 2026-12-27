//! Single-instance transport and trigger IPC (`SingleInstanceManager`, `SingleInstanceCommandRouter`): the first
//! ShareX of a data folder listens on a small local channel; a later launch or trigger client sends its command line to
//! it and exits, so `sharex -RectangleRegion` or `sharex-trigger -RectangleRegion` runs in the running instance.
//!
//! Protocol: one line of JSON per message. Request `{"args":["-RectangleRegion"]}` (the arguments as typed, with paths that
//! exist relative to the caller's folder made absolute), reply `{"ok":true}` or `{"error":"..."}`, two seconds for the
//! whole exchange, five for a later launch, as the first may still be starting. A request may also carry
//! `"activation_token"`, the xdg-activation token the second launch got from the compositor (`XDG_ACTIVATION_TOKEN`,
//! Wayland, #1427), so the running instance can bring its window forward with it. The field is optional in both directions
//! (an old client sends none, an old server ignores it), and the server takes only a plausible one
//! ([`is_valid_activation_token`]); anything else is dropped, never refused and never logged. The channel is private to the
//! user (socket 0600 in a 0700 directory, a pipe with a DACL for the user's SID) and named after the user, the app
//! ([`APP_ID`]) and the personal folder, so a portable install and a normal install run side by side, and so do two ShareX
//! apps that share a personal folder.

pub mod sys;

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Which ShareX app this is, part of [`instance_key`]. ShareX apps may share a personal folder; each has its own channel.
/// Changing it cuts off triggers and launches of other versions from a running instance.
pub const APP_ID: &str = "sharex-gpui";
/// How long the whole exchange may take, for either side.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// How long a later launch waits for a running instance to take its arguments (`SingleInstanceManager.ConnectTimeout`):
/// it may only be starting itself, which takes a while on a computer that has just started.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum wait for transient `WouldBlock` when connecting as a client-only trigger.
const TRIGGER_WOULDBLOCK_RETRY: Duration = Duration::from_millis(100);
/// A message larger than this is refused. A command line can hold hundreds of paths: Windows takes 32,767 characters, which
/// JSON makes up to six times as many bytes, and Linux 2 MB.
const MAX_MESSAGE: usize = 4 * 1024 * 1024;
/// The longest xdg-activation token a request may carry, in bytes. Compositors make tokens of a few dozen characters.
pub const MAX_ACTIVATION_TOKEN: usize = 512;
/// Requests handled at the same time; further connections are closed at once, and what they were for is lost. Explorer
/// starts ShareX once for each of up to 15 selected files.
const MAX_HANDLERS: usize = 32;

/// Where the channel of one instance lives.
#[derive(Clone, Debug)]
pub struct Location {
    /// The private directory of the socket and lock (Unix); not used on Windows.
    pub dir: PathBuf,
    /// [`instance_key`].
    pub key: String,
}

impl Location {
    fn describe(&self) -> String {
        if self.dir.as_os_str().is_empty() { format!("pipe ShareX-{}", self.key) } else { format!("{}/{}", self.dir.display(), self.key) }
    }
}

/// Derives the single-instance channel location for a personal folder and sandbox mode.
pub fn location_for(personal_folder: &Path, sandbox: bool) -> std::io::Result<Location> {
    let dir = sys::default_dir()?;
    Ok(Location { dir, key: instance_key(&sys::user_id(), APP_ID, personal_folder, sandbox) })
}

/// Names the channel after the user, the app and the data folder, so another user, another ShareX app on the same folder, a
/// portable install and a sandboxed run each get their own. `user` is [`sys::user_id`] (the effective uid, the token's SID).
/// FNV-1a 64 bit: stable across Rust versions, short enough for a socket path.
pub fn instance_key(user: &str, app_id: &str, personal_folder: &Path, sandbox: bool) -> String {
    let folder = personal_folder.to_string_lossy();
    // Windows paths do not differ by case.
    let folder = if cfg!(windows) { folder.to_lowercase() } else { folder.into_owned() };
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in user.bytes().chain([0]).chain(app_id.bytes()).chain([0]).chain(folder.bytes()).chain([0, sandbox as u8]) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Drops the flags that choose the data folder (`-portable`, `-p`, `-sandbox`, with any `-` or `/` prefix, as
/// `AppPaths::detect` reads them). They pick the channel; the running instance already has its folder and refuses them.
pub fn strip_location_flags(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| {
            let name = a.trim_start_matches(['-', '/']);
            !(name.len() < a.len() && ["portable", "p", "sandbox"].iter().any(|n| name.eq_ignore_ascii_case(n)))
        })
        .cloned()
        .collect()
}

/// Makes the arguments that name an existing file or folder relative to `cwd` absolute, so the running instance, which has
/// another working folder, reads the same file. Options, URLs, names that are no path here and the value of `-task` and
/// `-workflow` (a name, even when a file of that name exists) stay as typed. A Windows drive-relative path (`C:shot.png`)
/// is resolved with this process's folder on that drive.
pub fn absolutize_paths(args: &[String], cwd: &Path) -> Vec<String> {
    let mut name_follows = false;
    args.iter()
        .map(|arg| {
            let is_name = std::mem::take(&mut name_follows);
            let option = arg.starts_with('-');
            // `-task` or `/task`, as the command line reads them (`CLIManager`, `sharex-trigger`).
            let flag = arg.trim_start_matches(['-', '/']);
            if flag.len() < arg.len() {
                name_follows = flag.eq_ignore_ascii_case("task") || flag.eq_ignore_ascii_case("workflow");
            }
            let path = Path::new(arg);
            if is_name || option || arg.is_empty() || arg.contains("://") || path.is_absolute() {
                return arg.clone();
            }
            let drive_relative = matches!(path.components().next(), Some(std::path::Component::Prefix(_)));
            let resolved = if drive_relative { std::path::absolute(path).ok() } else { Some(cwd.join(path)) };
            // A `%VAR%` name that is no file here stays as typed, for the running instance to expand.
            match resolved {
                Some(full) if full.exists() => full.to_string_lossy().into_owned(),
                _ => arg.clone(),
            }
        })
        .collect()
}

/// A request to the running instance: the arguments of the later launch and, on Wayland, its activation token.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub args: Vec<String>,
    /// An xdg-activation token, already checked ([`is_valid_activation_token`]); `None` when there was none or it was
    /// dropped. It is a secret of the compositor's: never log it.
    pub activation_token: Option<String>,
}

/// `Debug` prints the arguments and only whether there is a token, never its value, so a `{request:?}` in a log or a failed
/// assertion cannot leak it.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token = if self.activation_token.is_some() { "Some(<redacted>)" } else { "None" };
        f.debug_struct("Request").field("args", &self.args).field("activation_token", &format_args!("{token}")).finish()
    }
}

/// Whether `token` can be an xdg-activation token: at least 1 and at most [`MAX_ACTIVATION_TOKEN`] bytes of printable
/// ASCII (no space, no control character).
pub fn is_valid_activation_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= MAX_ACTIVATION_TOKEN && token.bytes().all(|b| b.is_ascii_graphic())
}

/// The token the compositor gave this process for its launch (`XDG_ACTIVATION_TOKEN`), when it is a valid one. An unset,
/// empty, non-UTF-8, long or odd value gives `None`, and the second launch then sends none (today's behaviour).
pub fn activation_token_from_env(value: Option<std::ffi::OsString>) -> Option<String> {
    value.and_then(|v| v.into_string().ok()).filter(|t| is_valid_activation_token(t))
}

/// The request line for these arguments and activation token, with its newline. A token that is not valid is left out.
pub fn encode_request(args: &[String], activation_token: Option<&str>) -> String {
    let mut request = serde_json::json!({ "args": args });
    if let Some(token) = activation_token.filter(|t| is_valid_activation_token(t)) {
        request["activation_token"] = serde_json::Value::from(token);
    }
    let mut line = request.to_string();
    line.push('\n');
    line
}

/// Reads a request line. A missing activation token is fine (an old client), and one that is not a string or not valid is
/// dropped: the arguments still run, and the window comes forward as it did before the field existed.
pub fn parse_request(line: &str) -> Result<Request, String> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| format!("bad request: {e}"))?;
    let list = value.get("args").and_then(|a| a.as_array()).ok_or("bad request: no \"args\" list")?;
    let args = list
        .iter()
        .map(|a| a.as_str().map(str::to_string).ok_or_else(|| "bad request: an argument is not a string".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let activation_token = match value.get("activation_token") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(token)) if is_valid_activation_token(token) => Some(token.clone()),
        Some(_) => {
            // Never the value: it is the compositor's secret.
            log::debug!("single instance: dropped an activation token that is not valid");
            None
        }
    };
    Ok(Request { args, activation_token })
}

pub fn encode_reply(result: &Result<(), String>) -> String {
    let mut line = match result {
        Ok(()) => serde_json::json!({ "ok": true }),
        Err(message) => serde_json::json!({ "error": message }),
    }
    .to_string();
    line.push('\n');
    line
}

pub fn parse_reply(line: &str) -> Result<(), String> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).map_err(|e| format!("unrecognized reply from the running ShareX: {e}"))?;
    if let Some(message) = value.get("error").and_then(|e| e.as_str()) {
        return Err(message.to_string());
    }
    if value.get("ok").and_then(|o| o.as_bool()) == Some(true) {
        return Ok(());
    }
    Err("unrecognized reply from the running ShareX".to_string())
}

/// What a launch does after looking for a running instance.
pub enum Outcome {
    /// This is the first instance: start the app and [`serve`] the listener.
    First(sys::Listener),
    /// The running instance took the arguments: exit 0.
    Forwarded,
}

pub enum Error {
    /// The channel cannot be used here (no usable directory, one that belongs to somebody else): run without single instance.
    Unavailable(String),
    /// An instance is running but did not take the arguments: exit 1 with this on stderr.
    Failed(String),
}

/// Failure modes for the client-only [`send`] path used by `sharex-trigger`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    NotRunning(String),
    PermissionDenied(String),
    Failed(String),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning(msg) | Self::PermissionDenied(msg) | Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SendError {}

/// Takes the instance lock, or sends `args` to the instance that holds it. Gives a starting first instance (lock taken, not
/// listening yet, or its socket not closed to others yet) up to five seconds to come up and answer.
///
/// `activation_token` is the second launch's xdg-activation token, if it has one: it goes with the arguments, for the
/// running instance to bring its window forward with.
pub fn acquire(loc: &Location, args: &[String], activation_token: Option<&str>) -> Result<Outcome, Error> {
    use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied, WouldBlock};
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    loop {
        match sys::Listener::bind(loc) {
            Ok(Some(listener)) => return Ok(Outcome::First(listener)),
            Ok(None) => {}
            Err(e) => return Err(Error::Unavailable(e.to_string())),
        }
        match sys::connect(loc) {
            Ok(stream) => return forward(stream, args, activation_token, deadline).map(|()| Outcome::Forwarded).map_err(Error::Failed),
            Err(e) if matches!(e.kind(), NotFound | ConnectionRefused | WouldBlock) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == PermissionDenied => return Err(Error::Unavailable(format!("the channel at {} is not ours: {e}", loc.describe()))),
            Err(e) => return Err(Error::Failed(format!("the running ShareX is not answering ({}): {e}", loc.describe()))),
        }
    }
}

/// Client-only send path for trigger binaries: never acquires the instance lock or starts a listener.
pub fn send(loc: &Location, args: &[String]) -> Result<(), SendError> {
    use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied, WouldBlock};
    if encode_request(args, None).len() > MAX_MESSAGE {
        return Err(SendError::Failed("the command line is too long to forward".to_string()));
    }
    let deadline = Instant::now() + TRIGGER_WOULDBLOCK_RETRY;
    loop {
        match sys::connect(loc) {
            Ok(stream) => return forward(stream, args, None, Instant::now() + TIMEOUT).map_err(SendError::Failed),
            Err(e) if e.kind() == WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) if matches!(e.kind(), NotFound | ConnectionRefused) => {
                return Err(SendError::NotRunning(format!("ShareX is not running ({}): {e}", loc.describe())));
            }
            // Still not ready after the retries: ShareX is running but busy (every pipe instance serving someone) or
            // still starting (its socket not private yet), which is not "not running".
            Err(e) if e.kind() == WouldBlock => {
                return Err(SendError::Failed(format!("ShareX is busy, try again ({}): {e}", loc.describe())));
            }
            Err(e) if e.kind() == PermissionDenied => {
                return Err(SendError::PermissionDenied(format!("the channel at {} is not ours: {e}", loc.describe())));
            }
            Err(e) => {
                return Err(SendError::Failed(format!("cannot reach ShareX ({}): {e}", loc.describe())));
            }
        }
    }
}

/// The lock file a forwarded launch holds while it shows the personal folder error boxes (D050): next to the instance
/// lock on Unix, in the user's temp folder on Windows (the channel there is a pipe, with no folder of its own).
pub fn box_lock_path(loc: &Location) -> PathBuf {
    let name = format!("{}.box.lock", loc.key);
    if loc.dir.as_os_str().is_empty() { std::env::temp_dir().join(format!("ShareX-{name}")) } else { loc.dir.join(name) }
}

/// Takes the error box lock at `path` without waiting: `Ok(Some)` holds it until the file is dropped (or the process
/// dies, the kernel drops an advisory lock with its last handle), `Ok(None)` when another launch's box holds it.
pub fn try_claim_box(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Reads one line, within `deadline` as a whole and at most [`MAX_MESSAGE`] bytes.
fn read_line(stream: &mut sys::Stream, deadline: Instant) -> Result<String, String> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out".to_string());
        }
        let _ = stream.set_timeout(left);
        let read = match stream.read(&mut chunk) {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        if read == 0 {
            break;
        }
        let before = data.len();
        data.extend_from_slice(&chunk[..read]);
        if let Some(end) = chunk[..read].iter().position(|&b| b == b'\n') {
            data.truncate(before + end);
            return String::from_utf8(data).map_err(|_| "not UTF-8".to_string());
        }
        if data.len() > MAX_MESSAGE {
            return Err("message too large".to_string());
        }
    }
    if data.is_empty() { Err("closed without a message".to_string()) } else { String::from_utf8(data).map_err(|_| "not UTF-8".to_string()) }
}

/// Sends the request and waits for the reply, until `deadline`.
fn forward(mut stream: sys::Stream, args: &[String], activation_token: Option<&str>, deadline: Instant) -> Result<(), String> {
    let mut line = encode_request(args, activation_token);
    if line.len() > MAX_MESSAGE && activation_token.is_some() {
        // The token is only a help for bringing the window forward: a command line that fits without it still goes.
        line = encode_request(args, None);
    }
    if line.len() > MAX_MESSAGE {
        return Err("the command line is too long to forward".to_string());
    }
    let left = deadline.saturating_duration_since(Instant::now());
    let (done, result) = mpsc::channel();
    // A thread, so the limit holds whatever the transport does.
    std::thread::spawn(move || {
        let _ = stream.set_timeout(left);
        let outcome = stream
            .write_all(line.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|e| format!("cannot send to the running ShareX: {e}"))
            .and_then(|()| read_line(&mut stream, deadline).map_err(|e| format!("the running ShareX did not answer: {e}")))
            .and_then(|reply| parse_reply(&reply));
        // The client closes as soon as it has the reply; the server waits for that before it closes its end.
        drop(stream);
        let _ = done.send(outcome);
    });
    result
        .recv_timeout(left + Duration::from_millis(200))
        .unwrap_or_else(|_| Err("the running ShareX did not answer in time".to_string()))
}

/// What the first instance does with the request of a later launch.
pub type Handler = Arc<dyn Fn(Request) -> Result<(), String> + Send + Sync>;

/// Answers launches on a background thread for the life of the process. A listener that keeps failing is given up with one
/// message, and ShareX goes on without forwarding.
pub fn serve(mut listener: sys::Listener, handler: Handler) {
    let active = Arc::new(AtomicUsize::new(0));
    let spawned = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
        let mut failures = 0u32;
        loop {
            match listener.accept() {
                Ok(stream) => {
                    failures = 0;
                    if active.fetch_add(1, Ordering::SeqCst) >= MAX_HANDLERS {
                        active.fetch_sub(1, Ordering::SeqCst);
                        log::warn!("single instance: too many requests at once, one was dropped");
                        continue;
                    }
                    let (handler, active) = (handler.clone(), active.clone());
                    std::thread::spawn(move || {
                        answer(stream, &handler);
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(e) => {
                    failures += 1;
                    if failures >= 10 {
                        log::error!("single instance: giving up listening after {failures} failures, the last: {e}");
                        return;
                    }
                    if failures == 1 {
                        log::warn!("single instance: accept failed: {e}");
                    }
                    std::thread::sleep(Duration::from_millis(100 << failures.min(5)));
                }
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("single instance: cannot start the listener thread: {e}");
    }
}

fn answer(mut stream: sys::Stream, handler: &Handler) {
    let result = match read_line(&mut stream, Instant::now() + TIMEOUT) {
        Ok(line) => parse_request(&line).and_then(|request| handler(request)),
        Err(e) => Err(format!("cannot read the request: {e}")),
    };
    if let Err(e) = &result {
        log::warn!("single instance: {e}");
    }
    let _ = stream.write_all(encode_reply(&result).as_bytes());
    let _ = stream.flush();
    stream.finish();
}

/// A temporary directory for a test, removed when dropped.
#[cfg(test)]
pub(crate) struct TestDir(PathBuf);

#[cfg(test)]
impl TestDir {
    pub(crate) fn path(&self) -> PathBuf {
        self.0.clone()
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> TestDir {
    use std::sync::atomic::AtomicU32;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // The name is short and leaves `name` out: a socket path holds 103 bytes on macOS, whose temp folder alone is 49.
    let _ = name;
    let dir = std::env::temp_dir().join(format!("sxi-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    TestDir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::sync::Mutex;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    /// A channel in a temp directory (kept alive by the guard) with a key unique to the test.
    fn loc(name: &str) -> (Location, TestDir) {
        let dir = test_dir(name);
        let key = instance_key("tester", APP_ID, &PathBuf::from(format!("/tmp/{name}-{}", std::process::id())), false);
        (Location { dir: dir.path().join("sharex"), key }, dir)
    }

    fn recording() -> (Handler, Arc<Mutex<Vec<Vec<String>>>>) {
        let received: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let sink = received.clone();
        (
            Arc::new(move |request: Request| {
                sink.lock().unwrap().push(request.args);
                Ok(())
            }),
            received,
        )
    }

    /// A handler that keeps whole requests, activation token included.
    fn recording_requests() -> (Handler, Arc<Mutex<Vec<Request>>>) {
        let received: Arc<Mutex<Vec<Request>>> = Arc::default();
        let sink = received.clone();
        (
            Arc::new(move |request: Request| {
                sink.lock().unwrap().push(request);
                Ok(())
            }),
            received,
        )
    }

    #[test]
    fn key_depends_on_user_app_folder_and_sandbox_and_is_stable() {
        let a = instance_key("1000", APP_ID, Path::new("/home/mike/.config/ShareX"), false);
        assert_eq!(a.len(), 16);
        assert_eq!(a, instance_key("1000", APP_ID, Path::new("/home/mike/.config/ShareX"), false));
        assert_ne!(a, instance_key("1000", APP_ID, Path::new("/opt/ShareX/ShareX"), false), "portable differs");
        assert_ne!(a, instance_key("1001", APP_ID, Path::new("/home/mike/.config/ShareX"), false));
        assert_ne!(a, instance_key("1000", APP_ID, Path::new("/home/mike/.config/ShareX"), true));
        // Another ShareX app on the same folder runs next to this one (#60).
        assert_ne!(a, instance_key("1000", "sharex-canary", Path::new("/home/mike/.config/ShareX"), false));
        // Pinned (FNV-1a of "\0\0\0\0" for empty inputs), so the name does not change between releases by accident. The inputs
        // are the effective uid (Unix) or the token's SID (Windows), not $USER, so a renamed or spoofed name changes nothing.
        assert_eq!(instance_key("", "", Path::new(""), false), "4d25767f9dce13f5");
    }

    #[test]
    fn request_round_trips_the_arguments_as_typed() {
        let typed = args(&["-RectangleRegion", "-task", "My \"quoted\" task", "C:\\a b\\c.png", ""]);
        let line = encode_request(&typed, None);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert_eq!(line, "{\"args\":[\"-RectangleRegion\",\"-task\",\"My \\\"quoted\\\" task\",\"C:\\\\a b\\\\c.png\",\"\"]}\n");
        assert_eq!(parse_request(&line).unwrap(), Request { args: typed, activation_token: None });
        assert_eq!(parse_request("{\"args\":[]}").unwrap(), Request::default());
    }

    #[test]
    fn bad_requests_are_rejected() {
        for bad in ["", "not json", "{}", "{\"args\":\"-x\"}", "{\"args\":[1]}", "[\"-x\"]"] {
            assert!(parse_request(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn replies_have_the_documented_shape() {
        assert_eq!(encode_reply(&Ok(())), "{\"ok\":true}\n");
        assert_eq!(encode_reply(&Err("busy".into())), "{\"error\":\"busy\"}\n");
        assert_eq!(parse_reply("{\"ok\":true}\n"), Ok(()));
        assert_eq!(parse_reply("{\"error\":\"busy\"}"), Err("busy".to_string()));
        assert!(parse_reply("{\"ok\":false}").is_err());
        assert!(parse_reply("{}").is_err());
        assert!(parse_reply("garbage").is_err());
    }

    #[test]
    fn relative_paths_become_absolute_and_everything_else_stays() {
        let dir = test_dir("cwd");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join("shot.png"), b"x").unwrap();
        std::fs::write(dir.path().join("My task"), b"x").unwrap();
        let cwd = dir.path();
        let shot = cwd.join("shot.png").to_string_lossy().into_owned();
        std::fs::write(dir.path().join("100%.png"), b"x").unwrap();
        let percent = cwd.join("100%.png").to_string_lossy().into_owned();
        let typed = args(&["-RectangleRegion", "shot.png", "missing.png", "https://example.com/shot.png", "-task", "My task", "-silent", "/abs/shot.png", "%USERPROFILE%/shot.png", "100%.png"]);
        let sent = absolutize_paths(&typed, &cwd);
        assert_eq!(sent, vec!["-RectangleRegion", &shot, "missing.png", "https://example.com/shot.png", "-task", "My task", "-silent", "/abs/shot.png", "%USERPROFILE%/shot.png", &percent]);
        // A parameter of a job is a path too (`-NativeMessagingInput file.json` deletes the file it reads).
        let sent = absolutize_paths(&args(&["-NativeMessagingInput", "shot.png"]), &cwd);
        assert_eq!(sent[1], shot);
        // `/task` names a task as `-task` does, even when a file of that name is here.
        let sent = absolutize_paths(&args(&["/task", "My task", "/WORKFLOW", "My task", "shot.png"]), &cwd);
        assert_eq!(sent, vec!["/task", "My task", "/WORKFLOW", "My task", &shot]);
    }

    /// `C:shot.png` is relative to the folder this process has on drive C:, which `std::path::absolute` knows.
    #[cfg(windows)]
    #[test]
    fn a_drive_relative_path_is_resolved_on_its_drive() {
        let dir = test_dir("drive");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join("shot.png"), b"x").unwrap();
        let before = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir.path()).unwrap();
        let drive = dir.path().to_string_lossy()[..2].to_string();
        let typed = format!("{drive}shot.png");
        let sent = absolutize_paths(&[typed], Path::new("Z:\\elsewhere"));
        std::env::set_current_dir(before).unwrap();
        assert_eq!(Path::new(&sent[0]), dir.path().join("shot.png"));
    }

    #[test]
    fn the_error_box_lock_is_taken_once_and_released_on_drop() {
        let dir = test_dir("boxlock");
        std::fs::create_dir_all(dir.path()).unwrap();
        let loc = Location { dir: dir.path(), key: "k".into() };
        let path = box_lock_path(&loc);
        assert_eq!(path, dir.path().join("k.box.lock"));
        let held = try_claim_box(&path).unwrap().expect("the first launch takes the lock");
        // Another open of the file is another lock holder, as another process would be.
        assert!(try_claim_box(&path).unwrap().is_none(), "a second launch finds the box open");
        drop(held);
        assert!(try_claim_box(&path).unwrap().is_some(), "the lock goes with its file");
    }

    #[test]
    fn without_a_channel_folder_the_error_box_lock_is_in_the_temp_folder() {
        let path = box_lock_path(&Location { dir: PathBuf::new(), key: "abc".into() });
        assert_eq!(path, std::env::temp_dir().join("ShareX-abc.box.lock"));
    }

    #[test]
    fn location_flags_are_not_forwarded() {
        assert_eq!(strip_location_flags(&args(&["-portable"])), Vec::<String>::new(), "a bare `sharex -portable` shows the main window");
        assert_eq!(strip_location_flags(&args(&["--sandbox", "/p", "-P", "/portable", "-RectangleRegion", "p", "portable.png"])), args(&["-RectangleRegion", "p", "portable.png"]));
        assert_eq!(strip_location_flags(&args(&["-silent", "-task", "x"])), args(&["-silent", "-task", "x"]));
    }

    #[test]
    fn second_launch_forwards_to_the_first() {
        let (loc, _guard) = loc("forward");
        let Ok(Outcome::First(listener)) = acquire(&loc, &args(&["-silent"]), None) else { panic!("the first launch must become the first instance") };
        let (handler, received) = recording();
        serve(listener, handler);

        let started = Instant::now();
        match acquire(&loc, &args(&["-RectangleRegion"]), None) {
            Ok(Outcome::Forwarded) => {}
            _ => panic!("the second launch must forward"),
        }
        assert!(started.elapsed() < TIMEOUT);
        // An empty list means "show the main window".
        assert!(matches!(acquire(&loc, &[], None), Ok(Outcome::Forwarded)));
        assert_eq!(*received.lock().unwrap(), vec![args(&["-RectangleRegion"]), Vec::<String>::new()]);
    }

    #[test]
    fn activation_tokens_are_short_printable_ascii() {
        assert!(is_valid_activation_token("a1B2-c3_d4.e5"));
        assert!(is_valid_activation_token(&"t".repeat(MAX_ACTIVATION_TOKEN)));
        assert!(!is_valid_activation_token(&"t".repeat(MAX_ACTIVATION_TOKEN + 1)));
        for bad in ["", " ", "a b", "a\tb", "a\nb", "a\rb", "a\0b", "caf\u{e9}", "\u{7f}", "token\u{200b}"] {
            assert!(!is_valid_activation_token(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_environment_token_is_used_only_when_valid() {
        use std::ffi::OsString;
        assert_eq!(activation_token_from_env(Some(OsString::from("abc123"))), Some("abc123".to_string()));
        assert_eq!(activation_token_from_env(None), None);
        assert_eq!(activation_token_from_env(Some(OsString::new())), None);
        assert_eq!(activation_token_from_env(Some(OsString::from("a b"))), None);
        assert_eq!(activation_token_from_env(Some(OsString::from("t".repeat(MAX_ACTIVATION_TOKEN + 1)))), None);
        #[cfg(unix)]
        assert_eq!(activation_token_from_env(Some(std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, 0xfe]))), None, "not UTF-8");
    }

    #[test]
    fn a_request_carries_the_activation_token_only_when_there_is_a_valid_one() {
        let typed = args(&["-silent"]);
        assert_eq!(encode_request(&typed, None), "{\"args\":[\"-silent\"]}\n", "the old format when there is no token");
        // The order of the keys depends on serde_json's features (another crate may turn on `preserve_order`).
        let with_token: serde_json::Value = serde_json::from_str(&encode_request(&typed, Some("tok-1"))).unwrap();
        assert_eq!(with_token, serde_json::json!({ "args": ["-silent"], "activation_token": "tok-1" }));
        assert!(encode_request(&typed, Some("tok-1")).ends_with("}\n"));
        // A token that is not valid is never sent.
        assert_eq!(encode_request(&typed, Some("not valid")), encode_request(&typed, None));
        assert_eq!(encode_request(&typed, Some("")), encode_request(&typed, None));
        let sent = parse_request(&encode_request(&typed, Some("tok-1"))).unwrap();
        assert_eq!(sent, Request { args: typed, activation_token: Some("tok-1".to_string()) });
    }

    #[test]
    fn an_old_request_without_the_field_still_parses() {
        assert_eq!(parse_request("{\"args\":[\"-RectangleRegion\"]}\n").unwrap(), Request { args: args(&["-RectangleRegion"]), activation_token: None });
        assert_eq!(parse_request("{\"args\":[],\"activation_token\":null}").unwrap(), Request::default());
    }

    #[test]
    fn an_activation_token_that_is_not_valid_is_dropped_and_the_arguments_stay() {
        let long = "t".repeat(MAX_ACTIVATION_TOKEN + 1);
        let bad = [
            "\"\"".to_string(),
            "\"with space\"".to_string(),
            "\"line\\nbreak\"".to_string(),
            "\"nul\\u0000byte\"".to_string(),
            "\"caf\u{e9}\"".to_string(),
            format!("\"{long}\""),
            "5".to_string(),
            "true".to_string(),
            "[\"tok\"]".to_string(),
            "{\"a\":1}".to_string(),
        ];
        for token in bad {
            let line = format!("{{\"args\":[\"-silent\"],\"activation_token\":{token}}}");
            let request = parse_request(&line).unwrap_or_else(|e| panic!("{token}: {e}"));
            assert_eq!(request, Request { args: args(&["-silent"]), activation_token: None }, "{token}");
        }
        // The arguments are still checked as before.
        assert!(parse_request("{\"args\":[1],\"activation_token\":\"tok\"}").is_err());
        assert!(parse_request("{\"activation_token\":\"tok\"}").is_err());
    }

    #[test]
    fn debug_never_prints_the_activation_token() {
        let with_token = Request { args: args(&["-silent"]), activation_token: Some("super-secret-token".to_string()) };
        let text = format!("{with_token:?}");
        assert!(!text.contains("super-secret-token"), "{text}");
        assert!(text.contains("Some(<redacted>)") && text.contains("-silent"), "{text}");
        assert!(!format!("{with_token:#?}").contains("super-secret-token"));
        let without = format!("{:?}", Request { args: vec![], activation_token: None });
        assert!(without.contains("None") && !without.contains("redacted"), "{without}");
    }

    #[test]
    fn a_command_line_that_fits_only_without_the_token_is_forwarded_without_it() {
        let (loc, _guard) = loc("bigtoken");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording_requests();
        serve(listener, handler);

        // One argument sized so that the line fits in MAX_MESSAGE alone but not with a 512-byte token.
        let token = "t".repeat(MAX_ACTIVATION_TOKEN);
        let mut big = args(&["a"]);
        let overhead = encode_request(&big, None).len() - 1;
        big[0] = "a".repeat(MAX_MESSAGE - 10 - overhead);
        assert_eq!(encode_request(&big, None).len(), MAX_MESSAGE - 10);
        assert!(encode_request(&big, Some(&token)).len() > MAX_MESSAGE);
        assert!(matches!(acquire(&loc, &big, Some(&token)), Ok(Outcome::Forwarded)));
        // Without the token it is the same line as before the field existed.
        assert!(matches!(acquire(&loc, &big, None), Ok(Outcome::Forwarded)));
        // A short command line keeps its token.
        assert!(matches!(acquire(&loc, &args(&["-x"]), Some(&token)), Ok(Outcome::Forwarded)));
        // Still over the cap without the token: refused as before.
        let huge = args(&[&"a".repeat(MAX_MESSAGE)]);
        assert!(matches!(acquire(&loc, &huge, Some(&token)), Err(Error::Failed(m)) if m.contains("too long")));

        let received = received.lock().unwrap();
        let got: Vec<_> = received.iter().map(|r| (r.args.clone(), r.activation_token.clone())).collect();
        assert_eq!(got, vec![(big.clone(), None), (big, None), (args(&["-x"]), Some(token))]);
    }

    #[test]
    fn the_activation_token_reaches_the_first_instance() {
        let (loc, _guard) = loc("token");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording_requests();
        serve(listener, handler);

        assert!(matches!(acquire(&loc, &[], Some("tok-valid_1")), Ok(Outcome::Forwarded)));
        assert!(matches!(acquire(&loc, &args(&["-silent"]), None), Ok(Outcome::Forwarded)));
        // A client that checks nothing: the server still drops what is not valid and takes the arguments.
        let exchange = |line: &str| {
            let mut stream = sys::connect(&loc).unwrap();
            stream.set_timeout(TIMEOUT).unwrap();
            stream.write_all(line.as_bytes()).unwrap();
            let mut reply = String::new();
            std::io::BufReader::new(&mut stream).read_line(&mut reply).unwrap();
            parse_reply(&reply)
        };
        let long = "t".repeat(MAX_ACTIVATION_TOKEN + 1);
        assert_eq!(exchange(&format!("{{\"args\":[\"-x\"],\"activation_token\":\"{long}\"}}\n")), Ok(()));
        assert_eq!(exchange("{\"args\":[\"-y\"],\"activation_token\":\"caf\u{e9}\"}\n"), Ok(()));
        assert_eq!(exchange("{\"args\":[\"-z\"]}\n"), Ok(()), "the format of a client from before the field");
        let received = received.lock().unwrap();
        let got: Vec<_> = received.iter().map(|r| (r.args.clone(), r.activation_token.clone())).collect();
        assert_eq!(
            got,
            vec![
                (vec![], Some("tok-valid_1".to_string())),
                (args(&["-silent"]), None),
                (args(&["-x"]), None),
                (args(&["-y"]), None),
                (args(&["-z"]), None),
            ]
        );
    }

    #[test]
    fn a_rejection_by_the_first_instance_is_reported() {
        let (loc, _guard) = loc("reject");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        serve(listener, Arc::new(|_| Err("ShareX is busy".to_string())));
        match acquire(&loc, &args(&["-PrintScreen"]), None) {
            Err(Error::Failed(message)) => assert_eq!(message, "ShareX is busy"),
            _ => panic!("the rejection must come back"),
        }
    }

    #[test]
    fn garbage_from_a_client_gets_an_error_reply_and_oversized_ones_are_refused() {
        let (loc, _guard) = loc("garbage");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        serve(listener, handler);
        let exchange = |bytes: &[u8]| {
            let mut stream = sys::connect(&loc).unwrap();
            stream.set_timeout(TIMEOUT).unwrap();
            let _ = stream.write_all(bytes);
            let mut reply = String::new();
            std::io::BufReader::new(&mut stream).read_line(&mut reply).unwrap();
            reply
        };
        assert!(parse_reply(&exchange(b"not json\n")).unwrap_err().starts_with("bad request"));
        let mut big = vec![b'a'; MAX_MESSAGE + 4096];
        big.push(b'\n');
        assert!(parse_reply(&exchange(&big)).unwrap_err().contains("too large"));
        assert!(received.lock().unwrap().is_empty());
    }

    #[test]
    fn a_launch_waits_for_a_first_instance_that_is_still_starting() {
        let (loc, _guard) = loc("starting");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        std::thread::scope(|scope| {
            let launches = ["a.png", "b.png"].map(|file| scope.spawn(|| acquire(&loc, &args(&[file]), None)));
            std::thread::sleep(TIMEOUT + Duration::from_millis(500));
            serve(listener, handler);
            assert!(launches.into_iter().all(|l| matches!(l.join().unwrap(), Ok(Outcome::Forwarded))));
        });
        assert_eq!(received.lock().unwrap().len(), 2);
    }

    /// Explorer starts ShareX once for each of up to 15 selected files.
    #[test]
    fn launches_for_many_files_at_once_all_arrive() {
        const FILES: usize = 15;
        let (loc, _guard) = loc("many");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        serve(listener, handler);
        for round in 0..20 {
            let start = std::sync::Barrier::new(FILES);
            std::thread::scope(|scope| {
                for n in 0..FILES {
                    let (loc, start) = (&loc, &start);
                    scope.spawn(move || {
                        start.wait();
                        match acquire(loc, &args(&[&format!("{n}.png")]), None) {
                            Ok(Outcome::Forwarded) => {}
                            Ok(Outcome::First(_)) => panic!("round {round}: a second first instance"),
                            Err(Error::Failed(e) | Error::Unavailable(e)) => panic!("round {round}, file {n}: {e}"),
                        }
                    });
                }
            });
            assert_eq!(std::mem::take(&mut *received.lock().unwrap()).len(), FILES);
        }
    }

    #[test]
    fn no_more_requests_than_the_limit_are_handled_at_once() {
        let (loc, _guard) = loc("cap");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        serve(listener, handler);
        // MAX_HANDLERS connections that say nothing hold every slot; the next one is closed at once.
        // On Windows only one pipe instance listens at a time, so a connect that lands before the server has made the next
        // one gets "busy" (WouldBlock), as `acquire` retries it: do the same here.
        let silent: Vec<_> = (0..MAX_HANDLERS)
            .map(|_| {
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    match sys::connect(&loc) {
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::ConnectionRefused) && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                        other => break other.unwrap(),
                    }
                }
            })
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        assert!(matches!(acquire(&loc, &args(&["-x"]), None), Err(Error::Failed(_))));
        assert!(started.elapsed() < TIMEOUT / 2, "refused at once, took {:?}", started.elapsed());
        assert!(received.lock().unwrap().is_empty());
        drop(silent);
        std::thread::sleep(Duration::from_millis(300));
        assert!(matches!(acquire(&loc, &args(&["-x"]), None), Ok(Outcome::Forwarded)));
    }

    /// A crash leaves the socket file with nobody listening; the next launch replaces it and becomes the first instance.
    #[cfg(unix)]
    #[test]
    fn a_dead_listener_is_replaced() {
        let (loc, _guard) = loc("dead");
        let Ok(Outcome::First(first)) = acquire(&loc, &[], None) else { panic!("first") };
        let socket = loc.dir.join(format!("{}.sock", loc.key));
        // The process dies: its lock goes, the socket file stays. (Dropping the listener removes the file, so put one back.)
        drop(first);
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        assert!(socket.exists());
        let Ok(Outcome::First(second)) = acquire(&loc, &args(&["-x"]), None) else { panic!("the dead listener must be replaced, not forwarded to") };
        let (handler, received) = recording();
        serve(second, handler);
        assert!(matches!(acquire(&loc, &args(&["-RectangleRegion"]), None), Ok(Outcome::Forwarded)));
        assert_eq!(*received.lock().unwrap(), vec![args(&["-RectangleRegion"])]);
    }

    /// A socket that is not closed to others yet is waited for, not treated as an error.
    #[cfg(unix)]
    #[test]
    fn a_socket_that_is_not_ready_yet_is_retried() {
        use std::os::unix::fs::PermissionsExt;
        let (loc, _guard) = loc("notready");
        let Ok(Outcome::First(listener)) = acquire(&loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        serve(listener, handler);
        let socket = loc.dir.join(format!("{}.sock", loc.key));
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).unwrap();
        let fixer = std::thread::spawn({
            let socket = socket.clone();
            move || {
                std::thread::sleep(Duration::from_millis(300));
                std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        });
        let started = Instant::now();
        assert!(matches!(acquire(&loc, &args(&["-RectangleRegion"]), None), Ok(Outcome::Forwarded)));
        assert!(started.elapsed() >= Duration::from_millis(250), "it waited for the permissions");
        fixer.join().unwrap();
        assert_eq!(*received.lock().unwrap(), vec![args(&["-RectangleRegion"])]);

        // Never fixed: gives up at the deadline with an error.
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(matches!(acquire(&loc, &args(&["-x"]), None), Err(Error::Failed(_))));
    }

    #[test]
    fn trigger_send_forwards_when_running_and_fails_when_not_running_or_rejected_or_oversized() {
        let (send_loc, _guard) = loc("trigger_send");

        // No listener running -> NotRunning without acquiring lock.
        let started = Instant::now();
        assert!(matches!(send(&send_loc, &args(&["-RectangleRegion"])), Err(SendError::NotRunning(_))));
        assert!(started.elapsed() < TIMEOUT / 2, "not waited for, took {:?}", started.elapsed());
        assert!(!send_loc.dir.join(format!("{}.lock", send_loc.key)).exists());

        // Oversized message refused cleanly.
        let huge = vec!["a".repeat(MAX_MESSAGE + 128)];
        assert!(matches!(send(&send_loc, &huge), Err(SendError::Failed(_))));

        // Server running -> succeeds.
        let Ok(Outcome::First(listener)) = acquire(&send_loc, &[], None) else { panic!("first") };
        let (handler, received) = recording();
        serve(listener, handler);
        assert_eq!(send(&send_loc, &args(&["-RectangleRegion"])), Ok(()));
        assert_eq!(*received.lock().unwrap(), vec![args(&["-RectangleRegion"])]);

        // Server rejects command -> SendError::Failed with message.
        let (reject_loc, _reject_guard) = loc("trigger_reject");
        let Ok(Outcome::First(reject_listener)) = acquire(&reject_loc, &[], None) else { panic!("first") };
        serve(reject_listener, Arc::new(|_| Err("invalid job".to_string())));
        assert_eq!(send(&reject_loc, &args(&["-BadJob"])), Err(SendError::Failed("invalid job".to_string())));
    }

    #[test]
    fn location_for_matches_instance_key_rules() {
        let normal = location_for(Path::new("/tmp/sharex-a"), false).unwrap();
        let portable = location_for(Path::new("/tmp/sharex-b"), false).unwrap();
        let sandboxed = location_for(Path::new("/tmp/sharex-a"), true).unwrap();
        assert_ne!(normal.key, portable.key);
        assert_ne!(normal.key, sandboxed.key);
    }
}
