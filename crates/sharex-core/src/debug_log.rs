//! The debug log (`DebugHelper`, `Logger`): every log line of this run, kept in memory for the Debug log window
//! and appended to `Logs/ShareX-Log-yyyy-MM.txt` in the personal folder.

use chrono::{DateTime, Local};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// Called with each new line, under the log's lock: it must not log.
pub type Listener = Box<dyn Fn(&str) + Send>;

/// The text of the log, its file and the windows that show it.
#[derive(Default)]
pub struct DebugLog {
    text: String,
    file: Option<(PathBuf, File)>,
    listeners: Vec<(u64, Listener)>,
    next_id: u64,
}

impl DebugLog {
    pub const fn new() -> Self {
        Self { text: String::new(), file: None, listeners: Vec::new(), next_id: 0 }
    }

    /// `Logger.WriteLine`: `message` with the time in front (`Logger.MessageFormat`) and a line break.
    pub fn write_line(&mut self, time: DateTime<Local>, message: &str) {
        let line = format_line(time, message);
        self.text.push_str(&line);
        if let Some((path, file)) = &mut self.file
            && let Err(e) = file.write_all(line.as_bytes())
        {
            // Not `log::`: this runs inside the logger.
            eprintln!("cannot write the log file {}: {e}", path.display());
        }
        for (_, listener) in &self.listeners {
            listener(&line);
        }
    }

    /// Starts appending to `path`, with the lines written so far first, so the file holds the whole run.
    pub fn set_file(&mut self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = crate::sys::open_append_owner_only(path)?;
        file.write_all(self.text.as_bytes())?;
        self.file = Some((path.to_path_buf(), file));
        Ok(())
    }

    /// `Logger.LogFilePath`.
    pub fn file_path(&self) -> Option<&Path> {
        self.file.as_ref().map(|(path, _)| path.as_path())
    }

    /// `Logger.ToString`.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// `Logger.MessageAdded`: `listener` gets every line written after this call. Returns the text so far, taken
    /// together with the subscription so no line is missed or shown twice, and the id for [`Self::unsubscribe`].
    pub fn subscribe(&mut self, listener: Listener) -> (String, u64) {
        let id = self.next_id;
        self.next_id += 1;
        self.listeners.push((id, listener));
        (self.text.clone(), id)
    }

    pub fn unsubscribe(&mut self, id: u64) {
        self.listeners.retain(|(i, _)| *i != id);
    }
}

/// `{0:yyyy-MM-dd HH:mm:ss.fff} - {1}` and a line break.
pub fn format_line(time: DateTime<Local>, message: &str) -> String {
    format!("{} - {message}\n", time.format("%Y-%m-%d %H:%M:%S%.3f"))
}

/// A log record as a debug log message. Information messages are written as they are, like `DebugHelper.WriteLine`;
/// the other levels get the level in front so warnings and errors stand out.
pub fn record_message(record: &log::Record) -> String {
    match record.level() {
        log::Level::Info => record.args().to_string(),
        level => format!("{level}: {}", record.args()),
    }
}

/// `ShareX-Log-yyyy-MM.txt` (`AppPaths.LogsFilePath`).
pub fn file_name(time: DateTime<Local>) -> String {
    format!("ShareX-Log-{}.txt", time.format("%Y-%m"))
}

static LOG: Mutex<DebugLog> = Mutex::new(DebugLog::new());

/// The application's debug log (`DebugHelper.Logger`).
pub fn get() -> MutexGuard<'static, DebugLog> {
    LOG.lock().unwrap_or_else(|e| e.into_inner())
}

/// `DebugHelper.WriteLine`.
pub fn write_line(message: &str) {
    get().write_line(Local::now(), message);
}

/// How many panics get a full backtrace. Some code catches panics it expects (image effects, path operations), so
/// the count keeps a run that hits many of them from slowing down; later ones get one when `RUST_BACKTRACE` asks.
const PANIC_BACKTRACES: usize = 5;

/// `ApplicationDiagnostics.Initialize` (`AppDomain.UnhandledException`, `DebugHelper.WriteException`): every panic
/// is written to the debug log, with where it happened and a backtrace, so a log attached to a bug report shows it.
/// The previous hook still runs (it prints to the console). Call it once, early.
pub fn log_panics() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = if COUNT.fetch_add(1, Ordering::Relaxed) < PANIC_BACKTRACES {
            std::backtrace::Backtrace::force_capture()
        } else {
            std::backtrace::Backtrace::capture()
        };
        let thread = std::thread::current();
        let details = panic_details(thread.name(), info.payload_as_str().unwrap_or("Box<dyn Any>"), info.location(), &backtrace.to_string());
        let text = format!("{UNHANDLED_EXCEPTION}{details}");
        // Another thread may hold the log for a moment (a file write, the Debug log window's listener), so the lock is
        // tried for up to 100 ms. A panic while this thread holds it (inside a listener or the file write) never gets
        // it, and goes to the console after that instead of waiting for ever.
        let mut written = false;
        let mut log_file = None;
        for _ in 0..50 {
            let mut log = match LOG.try_lock() {
                Ok(log) => log,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                }
            };
            log.write_line(Local::now(), &text);
            log_file = log.file_path().map(Path::to_path_buf);
            written = true;
            break;
        }
        if !written {
            eprintln!("{text}");
        }
        if is_crash(thread.name(), sharex_panic::is_catching())
            && let Some(reporter) = CRASH_REPORTER.get()
            && !CRASH_REPORTED.swap(true, Ordering::Relaxed)
        {
            reporter(&details, log_file.as_deref());
        }
        previous(info);
    }));
}

/// Gets the text of a crash (the thread, the message, where it happened and the backtrace) and the log file, when the
/// log has one.
pub type CrashReporter = Box<dyn Fn(&str, Option<&Path>) + Send + Sync>;

static CRASH_REPORTER: std::sync::OnceLock<CrashReporter> = std::sync::OnceLock::new();
static CRASH_REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// With [`log_panics`]: `reporter` gets the app's crash, the first panic on the main thread that no
/// `sharex_panic::catch_unwind` catches, after it is logged. GPUI does not recover from such a panic (the process
/// aborts), so this is where the user can still be told. A panic on another thread ends only that thread and is
/// logged. Set once; later calls do nothing.
pub fn report_crashes(reporter: CrashReporter) {
    let _ = CRASH_REPORTER.set(reporter);
}

/// Whether a panic on `thread` is the app's crash: on the main thread (the UI's), where nothing catches it.
fn is_crash(thread: Option<&str>, catching: bool) -> bool {
    thread == Some("main") && !catching
}

/// What a panic's log message starts with, as an error that reaches `DebugHelper.WriteException` is written.
const UNHANDLED_EXCEPTION: &str = "ERROR: Unhandled exception:\n";

/// The log message for a panic: `ERROR: Unhandled exception:`, then [`panic_details`].
#[cfg(test)]
fn panic_message(thread: Option<&str>, message: &str, location: Option<&std::panic::Location>, backtrace: &str) -> String {
    format!("{UNHANDLED_EXCEPTION}{}", panic_details(thread, message, location, backtrace))
}

/// What a panic is: the thread, the message, where it happened and the backtrace when there is one.
fn panic_details(thread: Option<&str>, message: &str, location: Option<&std::panic::Location>, backtrace: &str) -> String {
    let mut text = format!("thread '{}' panicked", thread.unwrap_or("<unnamed>"));
    if let Some(l) = location {
        text.push_str(&format!(" at {}:{}:{}", l.file(), l.line(), l.column()));
    }
    text.push_str(&format!(":\n{message}"));
    let backtrace = skip_panic_frames(backtrace.trim_end());
    if !backtrace.is_empty() && backtrace != "disabled backtrace" && backtrace != "unsupported backtrace" {
        text.push_str(&format!("\n{backtrace}"));
    }
    text
}

/// The backtrace from the frame that panicked on: the frames of the capture, of this hook and of the panic machinery
/// (`std::panicking`, `core::panicking`) above it are left out. A backtrace without names (a release build without
/// debug information) is kept whole.
fn skip_panic_frames(backtrace: &str) -> &str {
    const MACHINERY: [&str; 4] = ["std::panicking::", "core::panicking::", "std::sys::backtrace::__rust_end_short_backtrace", "rust_begin_unwind"];
    let mut in_machinery = false;
    let mut offset = 0;
    for line in backtrace.split_inclusive('\n') {
        // A frame is `  12: function`; the `at file:line` lines under it are not.
        let function = line.trim_start().split_once(": ").filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map(|(_, f)| f.trim());
        if let Some(function) = function {
            if MACHINERY.iter().any(|m| function.starts_with(m) || function.starts_with(&format!("__rustc::{m}"))) {
                in_machinery = true;
            } else if in_machinery {
                return &backtrace[offset..];
            }
        }
        offset += line.len();
    }
    backtrace
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::Arc;

    fn time() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 23, 9, 5, 7).unwrap() + chrono::Duration::milliseconds(42)
    }

    #[test]
    fn a_panic_is_written_as_an_unhandled_exception() {
        let location = std::panic::Location::caller();
        let text = panic_message(Some("main"), "index out of bounds", Some(location), "disabled backtrace");
        assert_eq!(text, format!("ERROR: Unhandled exception:\nthread 'main' panicked at {}:{}:{}:\nindex out of bounds", location.file(), location.line(), location.column()));
        let text = panic_message(None, "boom", None, "   0: sharex::main\n");
        assert_eq!(text, "ERROR: Unhandled exception:\nthread '<unnamed>' panicked:\nboom\n   0: sharex::main");
    }

    #[test]
    fn a_panic_on_another_thread_reaches_the_log() {
        log_panics();
        let _ = std::thread::Builder::new().name("panic-log-test".into()).spawn(|| panic!("panic-log-test marker")).unwrap().join();
        let text = get().text().to_string();
        assert!(text.contains("thread 'panic-log-test' panicked at "), "{text}");
        assert!(text.contains("panic-log-test marker"), "{text}");
    }

    #[test]
    fn the_backtrace_starts_at_the_code_that_panicked() {
        let backtrace = "   0: std::backtrace::Backtrace::force_capture\n             at /rustc/library/std/src/backtrace.rs:312\n   \
            1: sharex_core::debug_log::log_panics::closure$0\n             at .\\crates\\sharex-core\\src\\debug_log.rs:121\n   \
            2: std::panicking::panic_with_hook\n   \
            3: std::sys::backtrace::__rust_end_short_backtrace<std::panicking::panic_handler::closure_env$0,never$>\n   \
            4: core::panicking::panic_bounds_check\n   \
            5: sharex::main::closure$0\n             at .\\crates\\sharex\\src\\main.rs:324\n   \
            6: std::panicking::catch_unwind::do_call\n   \
            7: sharex::main";
        let kept = skip_panic_frames(backtrace);
        assert!(kept.starts_with("   5: sharex::main::closure$0\n"), "{kept}");
        // The machinery further down (`catch_unwind`'s frames) stays.
        assert!(kept.ends_with("7: sharex::main"), "{kept}");
        // Without names nothing is known to be machinery.
        let unnamed = "   0: 0x7ff6a1b2c3d4 - <unknown>\n   1: 0x7ff6a1b2c3e5 - <unknown>";
        assert_eq!(skip_panic_frames(unnamed), unnamed);
        assert_eq!(skip_panic_frames("disabled backtrace"), "disabled backtrace");
    }

    #[test]
    fn only_an_uncaught_panic_on_the_main_thread_is_a_crash() {
        assert!(is_crash(Some("main"), false));
        assert!(!is_crash(Some("main"), true), "a sharex_panic::catch_unwind catches it");
        assert!(!is_crash(Some("worker"), false), "it ends only its own thread");
        assert!(!is_crash(None, false));
    }

    #[test]
    fn lines_have_the_time_in_front() {
        assert_eq!(format_line(time(), "Hello"), "2026-11-23 09:05:07.042 - Hello\n");
        assert_eq!(file_name(time()), "ShareX-Log-2026-11.txt");
    }

    #[test]
    fn records_show_the_level_unless_information() {
        let info = log::Record::builder().level(log::Level::Info).args(format_args!("started")).build();
        let error = log::Record::builder().level(log::Level::Error).args(format_args!("failed")).build();
        assert_eq!(record_message(&info), "started");
        assert_eq!(record_message(&error), "ERROR: failed");
    }

    #[test]
    fn subscribers_get_only_the_lines_after_the_text_they_were_given() {
        let mut log = DebugLog::new();
        log.write_line(time(), "one");
        let seen = Arc::new(Mutex::new(String::new()));
        let sink = seen.clone();
        let (text, id) = log.subscribe(Box::new(move |line| sink.lock().unwrap().push_str(line)));
        log.write_line(time(), "two");
        log.unsubscribe(id);
        log.write_line(time(), "three");
        assert_eq!(text, format_line(time(), "one"));
        assert_eq!(*seen.lock().unwrap(), format_line(time(), "two"));
        assert_eq!(log.text().lines().count(), 3);
    }

    #[test]
    fn the_file_gets_the_earlier_lines_and_the_new_ones() {
        let dir = crate::test_support::temp_dir("debug-log");
        let path = dir.join("Logs").join("ShareX-Log-test.txt");
        let mut log = DebugLog::new();
        log.write_line(time(), "before");
        assert_eq!(log.file_path(), None);
        log.set_file(&path).unwrap();
        log.write_line(time(), "after");
        assert_eq!(log.file_path(), Some(path.as_path()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), log.text());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
