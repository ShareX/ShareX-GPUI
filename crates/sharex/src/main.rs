//! ShareX entry point.
//!
//! Usage:
//!
//! ```text
//!   sharex [-portable|-p] [-sandbox] [-silent] [-<Job>]   Start ShareX; `-RectangleRegion`, `-PrintScreen`, ... run a job.
//!   sharex -ImageEditor [FILE]                             Run the Image editor job in ShareX (the app's task settings; Upload and Pin work).
//!   sharex --image-editor [FILE]                           Open only the standalone Image Editor (`ShareX.ImageEditor.App`).
//!   sharex instance list|add|duplicate|rename|remove ...   Manage named destination instances (R008, ShareX#8868).
//!   sharex route list|set|remove|explain|migrate ...       Manage, explain, or migrate file type routes (R008 §3.10).
//!   sharex upload [--as-file] [--explain] [--instance X] F Upload a file or explain its route without uploading.
//! ```

// A GUI application on Windows; it attaches to the console of a terminal it was started from, for logs.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod cli_routes;

use sharex_ipc::{self as single_instance, sys};

use sharex_annotate::EditorOptions;
use sharex_editor::EditorConfig;
use sharex_theme::ThemeKind;
use std::io::Write as _;
use std::path::PathBuf;

enum Command {
    /// The standalone Image Editor (`ShareX.ImageEditor.App`).
    ImageEditor(Option<PathBuf>),
    App(Box<sharex_app::StartOptions>),
}

/// The arguments of the process. One that is not Unicode (a file name in another encoding on Linux) is read as well as it
/// can be: `std::env::args` panics on it.
fn process_args() -> Vec<String> {
    std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect()
}

fn parse_args() -> Command {
    parse_args_from(process_args())
}

fn parse_args_from(args: Vec<String>) -> Command {
    let (args, _) = take_restart_after(args);
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        // A switch only: a file named `image-editor`, or the parameter of `-task image-editor`, is not one.
        if !arg.starts_with(['-', '/']) {
            continue;
        }
        let name = arg.trim_start_matches(['-', '/']);
        // Only the hyphenated switch: `-ImageEditor` is ShareX's own job (`StartOptions`), as in the C# app.
        if name.eq_ignore_ascii_case("image-editor") {
            return Command::ImageEditor(iter.next().map(PathBuf::from));
        }
    }
    let args = args.into_iter().map(|a| if a == "--region" { "-RectangleRegion".to_string() } else { a }).collect();
    Command::App(Box::new(sharex_app::StartOptions::parse(args)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EarlyExit {
    Help,
    Version,
}

fn is_leading_start_option(arg: &str) -> bool {
    let Some(name) = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')).or_else(|| arg.strip_prefix('/')) else {
        return false;
    };
    name.eq_ignore_ascii_case("portable")
        || name.eq_ignore_ascii_case("p")
        || name.eq_ignore_ascii_case("sandbox")
        || name.eq_ignore_ascii_case("silent")
}

fn is_help_request(arg: &str) -> bool {
    matches!(arg, "--help" | "-help" | "-h" | "-?" | "/?" | "/h" | "/help" | "help")
}

fn is_version_request(arg: &str) -> bool {
    matches!(arg, "--version" | "-version" | "-V" | "/version")
}

fn early_exit(args: &[String]) -> Option<EarlyExit> {
    let idx = args.iter().position(|a| !is_leading_start_option(a))?;
    let rest = &args[idx..];
    let first = rest[0].as_str();
    if is_help_request(first) {
        return Some(EarlyExit::Help);
    }
    if is_version_request(first) {
        return Some(EarlyExit::Version);
    }
    if matches!(first, "instance" | "route" | "upload") && rest.get(1).is_some_and(|next| is_help_request(next)) {
        return Some(EarlyExit::Help);
    }
    None
}

/// The text of `sharex --help`. A plain multi-line literal (no `\` continuations, which would strip the indent).
const HELP_HEAD: &str = "ShareX: screen capture, file sharing and productivity tool.

Usage:
  sharex [-portable|-p] [-sandbox] [-silent] [-<Job>]
  sharex -ImageEditor [FILE]
  sharex --image-editor [FILE]
  sharex --diagnose [--export-profile]
  sharex <command> [args...]

Options:
  -portable, -p        Keep all data next to the executable
  -sandbox             Do not write settings or data files
  -silent              Start without showing the main window
  -<Job>               Run a job (for example -RectangleRegion, -PrintScreen)
  -ImageEditor [FILE]  Open the Image editor job (the start screen without FILE)
  --image-editor [FILE]  Open only the standalone Image Editor (empty image without FILE)
  --diagnose           Print the session profile and capture backend plan
  --export-profile     With --diagnose, print a desktop profile as JSON
  -h, --help, help     Print this help and exit
  -V, --version        Print the version and exit

Commands:
";

fn usage_text() -> String {
    format!("{HELP_HEAD}{}", cli_routes::usage_text())
}

/// `-restart-after <pid>`: a restarted ShareX waits for the one that started it to exit, so that it gets the single
/// instance channel instead of handing its arguments to the instance that is closing.
const RESTART_AFTER: &str = "restart-after";

fn is_restart_after(arg: &str) -> bool {
    arg.trim_start_matches(['-', '/']).eq_ignore_ascii_case(RESTART_AFTER) && (arg.starts_with('-') || arg.starts_with('/'))
}

/// The arguments without `-restart-after <pid>`, and the pid.
fn take_restart_after(args: Vec<String>) -> (Vec<String>, Option<u32>) {
    let mut out = Vec::with_capacity(args.len());
    let mut pid = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if is_restart_after(&arg) {
            pid = iter.next().and_then(|p| p.parse().ok());
        } else {
            out.push(arg);
        }
    }
    (out, pid)
}

/// The options that set this process up (data folder, sandbox, hotkeys, single instance).
fn process_setup_args(args: &[String]) -> Vec<String> {
    args.iter().filter(|a| (a.starts_with('-') || a.starts_with('/')) && sharex_app::is_process_setup_flag(a.trim_start_matches(['-', '/']))).cloned().collect()
}

/// `--crash-report <file>`: the text of the crash to show, which the crashed ShareX wrote to `file`.
const CRASH_REPORT: &str = "--crash-report";
/// `--crash-log <file>`: with `--crash-report`, the crashed ShareX's log file.
const CRASH_LOG: &str = "--crash-log";

/// What a crash report process shows: the crash's text file, the log file, and the other arguments (the crashed
/// ShareX's [`process_setup_args`], which find its data folder).
#[derive(Debug, PartialEq, Eq)]
struct CrashReport {
    file: PathBuf,
    log_file: Option<PathBuf>,
    args: Vec<String>,
}

/// The crash report this process is started to show, or `None` for a normal start.
fn take_crash_report(args: &[String]) -> Option<CrashReport> {
    let mut file = None;
    let mut log_file = None;
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            CRASH_REPORT => file = iter.next().map(PathBuf::from),
            CRASH_LOG => log_file = iter.next().map(PathBuf::from),
            _ => rest.push(arg.clone()),
        }
    }
    Some(CrashReport { file: file?, log_file, args: rest })
}

/// The file a crashed ShareX writes its crash to, for the crash report process to read.
fn crash_file(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("ShareX-crash-{pid}.txt"))
}

/// Whether `file` is one [`crash_file`] names, which the crash report removes once read: never another file passed to
/// `--crash-report`.
fn is_crash_file(file: &std::path::Path) -> bool {
    file.parent() == Some(std::env::temp_dir().as_path())
        && file.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("ShareX-crash-")?.strip_suffix(".txt")).is_some_and(|pid| pid.parse::<u32>().is_ok())
}

/// Shows the crash report window until it is closed. The crash file is removed once read.
fn show_crash_report(crash: CrashReport) {
    let details = match std::fs::read_to_string(&crash.file) {
        Ok(text) => text,
        Err(e) => return log::error!("cannot read the crash report {}: {e}", crash.file.display()),
    };
    if is_crash_file(&crash.file) {
        let _ = std::fs::remove_file(&crash.file);
    }
    let startup = sharex_core::AppPaths::detect_startup(&crash.args);
    let log_file = crash.log_file;
    sharex_ui::run(move |cx| {
        gpui::init(cx);
        sharex_app::show_crash_report(startup, details, log_file, cx);
    });
}

/// The text a crash report shows: the ShareX version and the system, then the crash.
fn crash_text(details: &str) -> String {
    format!("ShareX {} ({} {})\n\n{details}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)
}

/// Called by the panic hook when this ShareX crashes ([`sharex_core::debug_log::report_crashes`]): writes the crash to a
/// file in the temporary folder and starts ShareX again to show it, with the same data folder options (`setup_args`).
/// The crashed process can't show a window any more: it aborts once the hook returns.
fn start_crash_report(details: &str, log_file: Option<&std::path::Path>, setup_args: &[String]) {
    let Ok(exe) = std::env::current_exe() else { return };
    let file = crash_file(std::process::id());
    // A new file that only the user can read: on Linux everybody shares the temporary folder. One of that name is what an
    // earlier process with this id left.
    let _ = std::fs::remove_file(&file);
    let written = sharex_core::sys::create_owner_only_file(&file).and_then(|mut f| f.write_all(crash_text(details).as_bytes()));
    if let Err(e) = written {
        return eprintln!("cannot write the crash report {}: {e}", file.display());
    }
    let mut command = std::process::Command::new(exe);
    command.args(setup_args).arg(CRASH_REPORT).arg(&file);
    if let Some(log_file) = log_file {
        command.arg(CRASH_LOG).arg(log_file);
    }
    if let Err(e) = command.spawn() {
        eprintln!("cannot start the crash report: {e}");
        let _ = std::fs::remove_file(&file);
    }
}

/// `RestartIfRequested`: starts ShareX again with the options that set this process up (data folder, sandbox, hotkeys,
/// single instance), as administrator with `-silent` when asked, after this process exits.
fn restart(as_admin: bool, args: &[String]) {
    // The launcher when it started this program, so that it keeps track of the ShareX that runs.
    let Some(exe) = sharex_core::paths::effective_executable_path() else { return log::error!("restart: the executable path is unknown") };
    let mut next = process_setup_args(args);
    if as_admin {
        next.push("-silent".into());
    }
    next.push(format!("-{RESTART_AFTER}"));
    next.push(std::process::id().to_string());
    log::info!("ShareX restarting{}.", if as_admin { " as administrator" } else { "" });
    if let Err(e) = sys::start_process(&exe, &next, as_admin) {
        log::error!("restarting ShareX failed: {e}");
    }
}

fn main() {
    // First, before anything loads a DLL: on Windows only System32 and the executable's folder are searched.
    sharex_core::sys::restrict_dll_search_path();
    sharex_app::process_started();
    sharex_capture::profile::process_started();
    sharex_core::debug_log::log_panics();
    let (raw_args, restart_after) = take_restart_after(process_args());
    if let Some(pid) = restart_after {
        sys::wait_for_exit(pid, std::time::Duration::from_secs(10));
    }
    // The crash report of a ShareX that crashed. This process reports none of its own, so a crash here starts no other.
    if let Some(crash) = take_crash_report(&raw_args) {
        init_logger();
        show_crash_report(crash);
        return;
    }
    let setup_args = process_setup_args(&raw_args);
    sharex_core::debug_log::report_crashes(Box::new(move |details, log_file| start_crash_report(details, log_file, &setup_args)));
    if let Some(exit) = early_exit(&raw_args) {
        attach_parent_console();
        match exit {
            EarlyExit::Help => println!("{}", usage_text()),
            EarlyExit::Version => println!("sharex {}", env!("CARGO_PKG_VERSION")),
        }
        return;
    }
    attach_parent_console();
    if diagnose() {
        return;
    }
    if let Some(code) = cli_routes::try_run(&raw_args) {
        std::process::exit(code);
    }
    init_logger();
    let command = parse_args();
    // The first instance of a data folder keeps the channel a later launch forwards its arguments through.
    // `PersonalPathManager.Initialize` runs once, before the single instance check; the app shows its errors.
    let mut startup = None;
    let mut forwarded_errors = None;
    let mut _error_box_lock = None;
    let listener = match &command {
        Command::App(options) => {
            // Every launch, like the C# app's own mutex: the installer looks for it to close a running ShareX.
            sys::hold_app_mutex();
            let detected = sharex_core::AppPaths::detect_startup(&raw_args);
            let claimed = claim_single_instance(&detected.paths, options);
            match claimed {
                Some(listener) => {
                    startup = Some(detected);
                    listener
                }
                // Forwarded: the running instance has the arguments. Only start the UI when there are errors to show;
                // this is the hotkey path, so a launch without them exits as before.
                // One box at a time across launches: a launch that finds another launch's box open exits (D050).
                None => match forwarded_box(sharex_app::forwarded_launch_needs_window(&detected), || claim_error_box(&detected.paths)) {
                    Some(lock) => {
                        // Held while the boxes are open: dropped when the app returns, after the last one closed.
                        _error_box_lock = lock;
                        forwarded_errors = Some(detected);
                        None
                    }
                    None => return,
                },
            }
        }
        Command::ImageEditor(_) => None,
    };
    let _socket_cleanup = listener.as_ref().map(sys::Listener::cleanup);

    let restart_args = raw_args;
    sharex_ui::run(move |cx| {
        gpui::init(cx);
        if let Some(detected) = forwarded_errors {
            sharex_app::show_forwarded_startup_errors(detected, cx);
            return;
        }
        match command {
            Command::ImageEditor(path) => {
                sharex_ui::Theme::init(cx, ThemeKind::Dark);
                // A file that cannot be read is not the one that is edited, or Save would put the blank image over it.
                let loaded = path.and_then(|path| match sharex_imaging::load_image(&path) {
                    Ok(image) => Some((image, path)),
                    Err(e) => {
                        log::error!("{e:#}");
                        None
                    }
                });
                let (image, path) = match loaded {
                    Some((image, path)) => (image, Some(path)),
                    None => (sharex_editor::blank_image(cx), None),
                };
                // Without a file the start screen opens (`ShowStartScreen`), which can download an image by URL.
                let fetch: sharex_editor::start_screen::FetchUrl = std::sync::Arc::new(|url: &str| sharex_uploaders::http::download_bytes(&sharex_uploaders::Job::default(), url, 100 * 1024 * 1024));
                let config = EditorConfig { show_start_screen: path.is_none(), fetch_url: Some(fetch), ..Default::default() };
                let opening = sharex_editor::open_editor_window(image, path, EditorOptions::default(), config, sharex_ui::window_place::pointer_screen(cx), cx);
                sharex_ui::when_open(opening, cx, |opened, cx| {
                    if let Err(e) = opened {
                        log::error!("opening the editor failed: {e:#}");
                        cx.quit();
                    }
                });
            }
            Command::App(options) => {
                if let Some(listener) = listener {
                    single_instance::serve(listener, std::sync::Arc::new(|request: single_instance::Request| {
                        validate_forwarded(&request.args)?;
                        // The token was checked when the request was read (`parse_request`).
                        sharex_app::forward_args(request.args, request.activation_token)
                    }));
                }
                match startup {
                    Some(startup) => sharex_app::run_detected(*options, startup, cx),
                    None => sharex_app::run(*options, cx),
                }
            }
        }
    });
    log::info!("ShareX closed.");
    if let Some(as_admin) = sharex_app::take_restart_request() {
        // The channel goes with this process; the new one waits for that (`-restart-after`).
        drop(_socket_cleanup);
        restart(as_admin, &restart_args);
    }
}

/// What a running instance refuses to take from a later launch: options that decide how that instance started, and the
/// commands and early exits that never reach the app (they run in the launching process, `early_exit`, `cli_routes`).
/// The arguments are read by `StartOptions::parse`, the parser the app uses, so `-x`, `--x`, `---x` and `/x` all count.
fn validate_forwarded(args: &[String]) -> Result<(), String> {
    if early_exit(args).is_some() {
        return Err("that command runs on its own, not in a running ShareX".to_string());
    }
    let parsed = sharex_app::StartOptions::parse(args.to_vec());
    for cmd in &parsed.commands {
        let name = cmd.command.as_str();
        if cmd.is_command
            && (sharex_app::is_process_setup_flag(name)
                || ["diagnose", "export-profile", "help", "h", "?", "version"].iter().any(|n| name.eq_ignore_ascii_case(n)))
        {
            return Err(format!("-{name} cannot be sent to a running ShareX"));
        }
    }
    // `cli_routes` takes the first argument that is not an option as its verb.
    if let Some(first) = parsed.commands.iter().find(|c| !c.is_command)
        && matches!(first.command.as_str(), "instance" | "route" | "upload")
        && !parsed.commands.iter().any(|c| c.parameter.as_deref() == Some(first.command.as_str()))
    {
        return Err(format!("`{}` runs on its own, not in a running ShareX", first.command));
    }
    Ok(())
}

/// Looks for a running instance of this data folder (`SingleInstanceManager`). `Some(listener)` means this is the first
/// instance (`Some(None)`: run without the channel, as with `-multi` or when it cannot be set up); `None` means the
/// arguments went to the running instance, or it refused them, and this process has nothing left to do.
fn claim_single_instance(paths: &sharex_core::AppPaths, options: &sharex_app::StartOptions) -> Option<Option<sys::Listener>> {
    if options.commands.iter().any(|c| c.is_command && (c.check_command("multi") || c.check_command("m"))) {
        return Some(None);
    }
    let location = match instance_location(paths) {
        Ok(location) => location,
        Err(e) => {
            log::warn!("single instance is off: {e}");
            return Some(None);
        }
    };
    // The arguments as typed (`--region` is the one alias `parse_args` maps), with the files relative to this folder made
    // absolute: the running instance works in another folder.
    // The data folder flags only chose the channel; the running instance already has its folder (and refuses them).
    let args = single_instance::strip_location_flags(&options.args);
    let forwarded = match std::env::current_dir() {
        Ok(cwd) => single_instance::absolutize_paths(&args, &cwd),
        Err(_) => args,
    };
    // Wayland (#1427): a launch from a key binding or a launcher gets a token for the user's last input in
    // `XDG_ACTIVATION_TOKEN`. The running instance has no input of its own, so the token goes with the arguments and it
    // brings its main window forward with it. Read, not taken: the first instance leaves it for GPUI, which uses it for
    // its own first window and removes it.
    let activation_token = activation_token_to_forward();
    match single_instance::acquire(&location, &forwarded, activation_token.as_deref()) {
        Ok(single_instance::Outcome::First(listener)) => Some(Some(listener)),
        Ok(single_instance::Outcome::Forwarded) => {
            log::info!("ShareX is already running: the arguments went to it");
            // The token is spent, as `XDG_ACTIVATION_TOKEN` says: programs this process starts must not get it, nor
            // must GPUI's window of an error box, which would use it for itself.
            drop_activation_token_from_env();
            None
        }
        Err(single_instance::Error::Unavailable(e)) => {
            log::warn!("single instance is off: {e}");
            Some(None)
        }
        Err(single_instance::Error::Failed(e)) => {
            eprintln!("sharex: {e}");
            std::process::exit(1);
        }
    }
}

/// The name of the variable the compositor or launcher passes an activation token in (xdg-activation-v1).
const XDG_ACTIVATION_TOKEN: &str = "XDG_ACTIVATION_TOKEN";

/// The launch's activation token for the running instance: set and valid (1 to 512 bytes of printable ASCII), else `None`,
/// and the launch is forwarded as it was before the token existed. On Linux and BSD only; Windows and macOS have none.
fn activation_token_to_forward() -> Option<String> {
    if cfg!(not(all(unix, not(target_os = "macos")))) {
        return None;
    }
    single_instance::activation_token_from_env(std::env::var_os(XDG_ACTIVATION_TOKEN))
}

/// Removes the token from this process's environment once it has been sent, as GPUI does with a startup token. Called
/// from `main`'s thread before the UI starts, so GPUI's platform has not read the variable yet.
fn drop_activation_token_from_env() {
    if cfg!(all(unix, not(target_os = "macos"))) && std::env::var_os(XDG_ACTIVATION_TOKEN).is_some() {
        // SAFETY: no thread of this process reads or writes the environment now. `main` has started none and `acquire`'s
        // forwarding thread, the only other one, has sent its reply and touches no environment.
        unsafe { std::env::remove_var(XDG_ACTIVATION_TOKEN) };
    }
}

/// Where the single instance channel of this data folder lives.
fn instance_location(paths: &sharex_core::AppPaths) -> std::io::Result<single_instance::Location> {
    single_instance::location_for(&paths.personal_folder, paths.sandbox)
}

/// Takes the lock of the forwarded launches' error box for this data folder ([`single_instance::try_claim_box`]).
fn claim_error_box(paths: &sharex_core::AppPaths) -> std::io::Result<Option<std::fs::File>> {
    single_instance::try_claim_box(&single_instance::box_lock_path(&instance_location(paths)?))
}

/// What a launch that forwarded its arguments does next (D050). `None`: exit, either because there is no personal folder
/// error to show or because another launch's error box is open (`claim` found its lock taken), so repeated key presses
/// do not stack boxes. `Some(lock)`: show the boxes, holding `lock` until they close; a lock that cannot be made at all
/// (`claim` failed) shows them without one, as before the lock.
fn forwarded_box(needs_window: bool, claim: impl FnOnce() -> std::io::Result<Option<std::fs::File>>) -> Option<Option<std::fs::File>> {
    if !needs_window {
        return None;
    }
    match claim() {
        Ok(Some(lock)) => Some(Some(lock)),
        Ok(None) => {
            log::info!("another launch is showing the startup errors");
            None
        }
        Err(e) => {
            log::warn!("the startup error box lock is unavailable: {e}");
            Some(None)
        }
    }
}

/// What may be logged of a record: `None` drops it, `Some` is the text to log. The FTP library logs every control line at
/// trace, `PASS <password>` included, and a specific `RUST_LOG` directive can reach it past the module filter, so its
/// records below info are dropped here and a `PASS` or `ACCT` line is redacted wherever it comes from.
///
/// `libwayshot-xcap` (the Wayland screen grabber behind `xcap`) logs "Ignoring a wl_output with version < 4." at error
/// level for every registry global that is not a `wl_output`, so each Wayland capture added dozens of false errors
/// (thousands during one recording). That line is dropped. So is "No suitable frame format found", which it logs at
/// error level for every capture of a 10-bit output that `sharex-capture` then captures another way.
fn guard_record(target: &str, level: log::Level, message: &str) -> Option<String> {
    if target.starts_with("suppaftp") && level > log::Level::Info {
        return None;
    }
    let is_libwayshot = target == "libwayshot_xcap"
        || target.starts_with("libwayshot_xcap::")
        || target == "libwayshot"
        || target.starts_with("libwayshot::");
    if is_libwayshot
        && matches!(level, log::Level::Error | log::Level::Warn)
        && matches!(
            message,
            "Ignoring a wl_output with version < 4." | "Ignoring a wl_output with version < 4" | "No suitable frame format found"
        )
    {
        return None;
    }
    // A debug build names the ShareX code that sent GPUI a window message while the app was busy (#1039).
    if cfg!(debug_assertions) && level == log::Level::Error && is_busy_app_error(message) {
        let frames = sharex_frames(&std::backtrace::Backtrace::force_capture().to_string());
        return Some(format!("{message}\n  ShareX code on the stack (debug build):\n{frames}"));
    }
    let (prefix, line) = match message.find("OUT: ") {
        Some(i) if message[..i].trim_start_matches(|c: char| c.is_ascii_uppercase() || c == ' ').is_empty() => message.split_at(i + 5),
        _ => ("", message),
    };
    for command in ["PASS ", "ACCT "] {
        if line.trim_start().to_ascii_uppercase().starts_with(command) {
            return Some(format!("{prefix}{command}***"));
        }
    }
    Some(message.to_string())
}

/// GPUI's error for an activation change it reports to a window it has already removed ("handling active status
/// change for window WindowId(..): window not found", #1544). The system sends the change after GPUI took the window
/// out: macOS on every window close (61 lines in a few days), Windows around a drop. There is no
/// window left to tell, so nothing is lost. Only that error is dropped, on every platform; "window not found" is
/// GPUI's answer for an id it no longer has, so a live window never produces it, and any other error of the handler
/// (a failure inside an observer, say) or of another handler still shows. It must come from GPUI's `window.rs`
/// (`file`, the caller of its `log_err`: GPUI's records have no target of their own outside its own workspace), any
/// version of GPUI Fast or of the upstream GPUI it comes from, so the same text from anywhere else is not dropped.
fn is_removed_window_status_noise(file: Option<&str>, message: &str) -> bool {
    let Some(file) = file else { return false };
    let file = file.replace('\\', "/");
    (file.contains("/gpui-fast") || file.contains("/gpui-pre")) && file.ends_with("/src/window.rs")
        && message.strip_prefix("handling active status change for window ").is_some_and(|rest| rest.ends_with(": window not found"))
}

/// GPUI's error for a window event it dropped because the app was already being updated: on Windows, a native call
/// made inside an update (`ShowWindow`, `SetWindowPos`, `SetForegroundWindow`) whose window messages GPUI handles at
/// once (#416, #1039). The window procedure is still on the stack when GPUI logs it.
fn is_busy_app_error(message: &str) -> bool {
    message.contains("RefCell already borrowed") && message.contains("mutable App borrow")
}

/// The ShareX frames of a backtrace (`Backtrace`'s text), each function with its file and line, at most twelve.
fn sharex_frames(backtrace: &str) -> String {
    let mut out = Vec::new();
    let mut lines = backtrace.lines().peekable();
    while let Some(line) = lines.next() {
        // A trait method's frame is `<sharex_app::Type as Trait>::method`.
        let function = line.trim_start().split_once(": ").map_or("", |(_, f)| f).trim_start_matches('<');
        if !function.starts_with("sharex") || function.starts_with("sharex::guard_record") || function.starts_with("sharex::init_logger") {
            continue;
        }
        let at = lines.peek().map(|l| l.trim_start()).filter(|l| l.starts_with("at ")).unwrap_or("");
        out.push(format!("    {function} {at}").trim_end().to_string());
        if out.len() == 12 {
            break;
        }
    }
    if out.is_empty() { "    (none)".to_string() } else { out.join("\n") }
}

/// The log filter without a `RUST_LOG`: information and up, but only warnings and errors from the Linux desktop crates.
/// zbus logs a span at info for every D-Bus call it serves (tray icon, accessibility tree, a keyring ping every 30
/// seconds), which was nine lines in ten of the debug log; libwayshot logs its steps on every capture. `tracing` gives
/// a span without fields the target `tracing::span` in place of its crate. `RUST_LOG=info` shows them all again.
const DEFAULT_LOG_FILTER: &str = "info,zbus=warn,libwayshot_xcap=warn,tracing::span=warn";

/// Logs to the console (`RUST_LOG`, [`DEFAULT_LOG_FILTER`] by default) and to the debug log (`DebugHelper`), which the
/// Debug log window shows and the app writes to its log file.
fn init_logger() {
    struct Logger(env_logger::Logger);
    impl log::Log for Logger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            self.0.enabled(metadata)
        }
        fn log(&self, record: &log::Record) {
            if !self.0.matches(record) {
                return;
            }
            let message = record.args().to_string();
            if is_removed_window_status_noise(record.file(), &message) {
                return;
            }
            match guard_record(record.target(), record.level(), &message) {
                None => {}
                Some(text) if text == message => {
                    self.0.log(record);
                    sharex_core::debug_log::write_line(&sharex_core::debug_log::record_message(record));
                }
                Some(text) => {
                    let args = format_args!("{text}");
                    let safe = log::Record::builder().args(args).level(record.level()).target(record.target()).build();
                    self.0.log(&safe);
                    sharex_core::debug_log::write_line(&sharex_core::debug_log::record_message(&safe));
                }
            }
        }
        fn flush(&self) {
            self.0.flush();
        }
    }
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(DEFAULT_LOG_FILTER));
    // suppaftp logs every control line at trace, `PASS <password>` included: its logs never go below info, whatever
    // RUST_LOG says.
    builder.filter_module("suppaftp", log::LevelFilter::Info);
    let console = builder.build();
    log::set_max_level(console.filter());
    if let Err(e) = log::set_boxed_logger(Box::new(Logger(console))) {
        eprintln!("cannot start logging: {e}");
    }
}

/// `sharex --diagnose` prints the session profile, live read-only Linux health checks, and the backend plan;
/// `--export-profile` prints a profile file (the recorded environment, with an empty `expect`), to add a desktop
/// to `crates/sharex-session/tests/profiles/` (R003 §3.2).
fn diagnose() -> bool {
    let args: Vec<String> = process_args();
    let has = |name: &str| args.iter().any(|a| a == name);
    if !has("--diagnose") {
        return false;
    }
    if has("--export-profile") {
        let doc = serde_json::json!({ "environment": sharex_session::Environment::from_process(), "expect": {} });
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
        return true;
    }
    let mut profile = sharex_session::SessionProfile::detect();
    let linux_health = if profile.os == sharex_session::Os::Linux {
        let target = sharex_capture::health::ProbeTarget {
            is_wayland: profile.session_type == sharex_session::SessionType::Wayland,
            is_x11: profile.session_type == sharex_session::SessionType::X11,
            is_kde: profile.compositor == sharex_session::Compositor::Kde,
            is_sandboxed: matches!(profile.sandbox, sharex_session::Sandbox::Flatpak | sharex_session::Sandbox::Snap),
            desktop: profile.desktop.clone(),
        };
        let report = sharex_capture::health::probe_linux_health(&target);
        if let Some(names) = report.wayland.interface_names() {
            profile.wayland_globals = Some(names);
        }
        Some(report)
    } else {
        None
    };

    let plan = sharex_session::plan(&profile, &sharex_session::Overrides::from_process());
    let signals = linux_health.as_ref().map(capture_signals_from_health).unwrap_or_default();
    let methods = sharex_session::assess_capture_methods(&profile, &signals);
    print!("{}", format_diagnose_report(&profile, &plan, linux_health.as_ref(), &methods));
    true
}

fn capture_signals_from_health(health: &sharex_capture::health::LinuxHealthReport) -> sharex_session::CaptureMethodSignals {
    use sharex_capture::health::{
        KwinProbe, PortalInterfaceStatus, PortalServiceStatus, ScreenCastStatus, WaylandProbe, X11Probe,
    };
    use sharex_session::{
        CaptureMethodSignals, KwinSignal, PortalIfaceSignal, PortalServiceSignal, WaylandGlobalsSignal,
        X11DisplaySignal,
    };

    let wayland_globals = match &health.wayland {
        WaylandProbe::NotApplicable => WaylandGlobalsSignal::NotProbed,
        WaylandProbe::Probed(globals) => {
            let mut map = std::collections::BTreeMap::new();
            for g in globals {
                map.entry(g.interface.clone())
                    .and_modify(|v: &mut u32| *v = (*v).max(g.version))
                    .or_insert(g.version);
            }
            WaylandGlobalsSignal::Probed(map)
        }
        WaylandProbe::TimedOut => WaylandGlobalsSignal::Failed("timed out after 2s".into()),
        WaylandProbe::Failed(err) => WaylandGlobalsSignal::Failed(err.clone()),
    };

    let portal_service = match &health.portal.service {
        PortalServiceStatus::NotApplicable => PortalServiceSignal::NotChecked,
        PortalServiceStatus::Running => PortalServiceSignal::Running,
        PortalServiceStatus::NotRunningActivatable => PortalServiceSignal::NotRunningActivatable,
        PortalServiceStatus::NotInstalled => PortalServiceSignal::NotInstalled,
        PortalServiceStatus::TimedOut => PortalServiceSignal::Failed("timed out after 2s".into()),
        PortalServiceStatus::Failed(err) => PortalServiceSignal::Failed(err.clone()),
    };

    let portal_screenshot = match &health.portal.screenshot {
        PortalInterfaceStatus::NotChecked => PortalIfaceSignal::NotChecked,
        PortalInterfaceStatus::Present { version } => PortalIfaceSignal::Present(*version),
        PortalInterfaceStatus::Absent => PortalIfaceSignal::Absent,
        PortalInterfaceStatus::TimedOut => PortalIfaceSignal::Failed("timed out after 2s".into()),
        PortalInterfaceStatus::Failed(err) => PortalIfaceSignal::Failed(err.clone()),
    };

    let portal_screencast = match &health.portal.screencast {
        ScreenCastStatus::NotChecked => PortalIfaceSignal::NotChecked,
        ScreenCastStatus::Present(caps) => PortalIfaceSignal::Present(caps.version),
        ScreenCastStatus::Absent => PortalIfaceSignal::Absent,
        ScreenCastStatus::TimedOut => PortalIfaceSignal::Failed("timed out after 2s".into()),
        ScreenCastStatus::Failed(err) => PortalIfaceSignal::Failed(err.clone()),
    };

    let kwin_screenshot2 = match &health.kwin_screenshot2 {
        KwinProbe::NotApplicable => KwinSignal::NotChecked,
        KwinProbe::Sandboxed => KwinSignal::Sandboxed,
        KwinProbe::Present { version } => KwinSignal::Present(*version),
        KwinProbe::Absent(reason) => KwinSignal::Absent(reason.clone()),
        KwinProbe::TimedOut => KwinSignal::Failed("timed out after 2s".into()),
        KwinProbe::Failed(err) => KwinSignal::Failed(err.clone()),
    };

    let x11_display = match &health.x11 {
        X11Probe::NotApplicable => X11DisplaySignal::NotChecked,
        X11Probe::Connected { mit_shm } => X11DisplaySignal::Connected { mit_shm: *mit_shm },
        X11Probe::TimedOut => X11DisplaySignal::Failed("timed out after 2s".into()),
        X11Probe::Failed(err) => X11DisplaySignal::Failed(err.clone()),
    };

    CaptureMethodSignals {
        wayland_globals,
        portal_service,
        portal_screenshot,
        portal_screencast,
        kwin_screenshot2,
        x11_display,
    }
}

/// Formats the plain-text `--diagnose` output so it can be pasted directly into a bug report.
fn format_diagnose_report(
    profile: &sharex_session::SessionProfile,
    plan: &sharex_session::BackendPlan,
    linux_health: Option<&sharex_capture::health::LinuxHealthReport>,
    methods: &[sharex_session::CaptureMethodCheck],
) -> String {
    use sharex_capture::health::{
        KdeEntryProbe, PortalBackendResolution, PortalInterfaceStatus, PortalServiceStatus, ScreenCastStatus, WaylandProbe,
        WindowListSource, decode_cursor_modes, decode_source_types,
    };
    use std::fmt::Write as _;

    const KEY_WAYLAND_GLOBALS: &[&str] = &[
        "ext_image_copy_capture_manager_v1",
        "ext_output_image_capture_source_manager_v1",
        "zwlr_screencopy_manager_v1",
        "zwlr_layer_shell_v1",
        "ext_foreign_toplevel_list_v1",
        "zwlr_foreign_toplevel_manager_v1",
        "zxdg_output_manager_v1",
    ];

    let mut out = String::new();
    let _ = writeln!(out, "OS:          {:?}", profile.os);
    let _ = writeln!(out, "Session:     {:?}", profile.session_type);
    let _ = writeln!(out, "Compositor:  {} (desktop: {:?})", profile.compositor.name(), profile.desktop);
    let _ = writeln!(out, "Sandbox:     {:?}", profile.sandbox);
    let distro = format!("{} {}", profile.distro.id, profile.distro.version_id);
    let _ = writeln!(out, "Distro:      {}", distro.trim());

    match (profile.session_type, linux_health.map(|h| &h.wayland)) {
        (sharex_session::SessionType::Wayland, Some(WaylandProbe::Probed(globals))) => {
            let _ = writeln!(out, "Globals:     {} offered", globals.len());
            let key: Vec<String> = KEY_WAYLAND_GLOBALS
                .iter()
                .filter_map(|&iface| {
                    let version = globals.iter().filter(|g| g.interface == iface).map(|g| g.version).max()?;
                    Some(format!("{iface} (v{version})"))
                })
                .collect();
            if key.is_empty() {
                let _ = writeln!(out, "Key globals: none of the direct capture, overlay, or window-list protocols offered");
            } else {
                let _ = writeln!(out, "Key globals: {}", key.join(", "));
            }
        }
        (sharex_session::SessionType::Wayland, Some(WaylandProbe::TimedOut)) => {
            let _ = writeln!(out, "Globals:     could not probe (timed out after 2s; every rung stays in the plan)");
        }
        (sharex_session::SessionType::Wayland, Some(WaylandProbe::Failed(err))) => {
            let _ = writeln!(out, "Globals:     could not probe ({err}; every rung stays in the plan)");
        }
        (sharex_session::SessionType::X11, _) => {
            let _ = writeln!(out, "Globals:     not applicable (X11 session)");
        }
        _ => match &profile.wayland_globals {
            Some(g) => {
                let _ = writeln!(out, "Globals:     {} offered", g.len());
            }
            None if profile.os == sharex_session::Os::Linux => {
                let _ = writeln!(out, "Globals:     not probed yet (every rung stays in the plan until it is)");
            }
            None => {
                let _ = writeln!(out, "Globals:     not applicable");
            }
        },
    }

    if let Some(health) = linux_health {
        let kde_entry = match &health.kde_entry {
            KdeEntryProbe::NotApplicable => None,
            KdeEntryProbe::Installed => Some("installed desktop entry allows direct screenshots".to_string()),
            KdeEntryProbe::PackageEntryMissing => {
                Some("the package's desktop entry is missing or does not allow direct screenshots; reinstall the package".into())
            }
            KdeEntryProbe::NotAllowed => {
                Some("your desktop entry for this program does not allow direct screenshots; ShareX uses the portal".into())
            }
            KdeEntryProbe::Temporary => Some("none installed; ShareX writes a temporary one while it runs".into()),
            KdeEntryProbe::TimedOut => Some("could not check (timed out after 2s)".into()),
            KdeEntryProbe::Failed(err) => Some(format!("could not check ({err})")),
        };
        if let Some(text) = kde_entry {
            let _ = writeln!(out, "KDE entry:   {text}");
        }
        let window_list = match health.window_list {
            WindowListSource::Hyprland => "Hyprland",
            WindowListSource::Kde => "KDE (KWin script, needs Plasma 6)",
            WindowListSource::Sway => "Sway",
            WindowListSource::X11 if profile.session_type == sharex_session::SessionType::X11 => "X11",
            WindowListSource::X11 => "X11 apps only (ShareX cannot list this desktop's Wayland windows)",
        };
        let _ = writeln!(out, "Window list: {window_list} (not read by --diagnose)");

        let _ = writeln!(out, "\nDesktop portal:");
        let service_text = match &health.portal.service {
            PortalServiceStatus::NotApplicable => "not checked".to_string(),
            PortalServiceStatus::Running => "answering (org.freedesktop.portal.Desktop)".to_string(),
            PortalServiceStatus::NotRunningActivatable => {
                "not running (activatable on D-Bus; not started by --diagnose)".to_string()
            }
            PortalServiceStatus::NotInstalled => {
                "not available (not running and not installed on session bus)".to_string()
            }
            PortalServiceStatus::TimedOut => "could not check (timed out after 2s)".to_string(),
            PortalServiceStatus::Failed(err) => format!("could not check ({err})"),
        };
        let _ = writeln!(out, "  Service:          {service_text}");

        if health.portal.service == PortalServiceStatus::Running {
            let format_iface = |status: &PortalInterfaceStatus| -> String {
                match status {
                    PortalInterfaceStatus::Present { version: Some(v) } => format!("v{v}"),
                    PortalInterfaceStatus::Present { version: None } => "present (version unknown)".into(),
                    PortalInterfaceStatus::Absent => "not exposed".into(),
                    PortalInterfaceStatus::TimedOut => "could not check (timed out after 2s)".into(),
                    PortalInterfaceStatus::Failed(err) => format!("could not check ({err})"),
                    PortalInterfaceStatus::NotChecked => "not checked".into(),
                }
            };
            let _ = writeln!(out, "  Screenshot:       {}", format_iface(&health.portal.screenshot));
            let screencast_text = match &health.portal.screencast {
                ScreenCastStatus::Present(caps) => {
                    let ver = caps.version.map_or_else(|| "present (version unknown)".to_string(), |v| format!("v{v}"));
                    let sources = match caps.available_source_types {
                        Some(mask) => {
                            let names = decode_source_types(mask);
                            if names.is_empty() { "none".to_string() } else { names.join(", ") }
                        }
                        None => "unknown".to_string(),
                    };
                    let cursor = match caps.available_cursor_modes {
                        Some(mask) => {
                            let names = decode_cursor_modes(mask);
                            if names.is_empty() { "none".to_string() } else { names.join(", ") }
                        }
                        None => "unknown".to_string(),
                    };
                    let persist = match caps.can_remember_permission() {
                        Some(true) => "yes",
                        Some(false) => "no (needs v4+)",
                        None => "unknown",
                    };
                    format!("{ver} (sources: {sources}; cursor: {cursor}; remember permission: {persist})")
                }
                ScreenCastStatus::Absent => "not exposed".into(),
                ScreenCastStatus::TimedOut => "could not check (timed out after 2s)".into(),
                ScreenCastStatus::Failed(err) => format!("could not check ({err})"),
                ScreenCastStatus::NotChecked => "not checked".into(),
            };
            let _ = writeln!(out, "  ScreenCast:       {screencast_text}");
            let _ = writeln!(out, "  GlobalShortcuts:  {}", format_iface(&health.portal.global_shortcuts));
        }

        let cfg = &health.portal.config;
        let config_line = match &cfg.config_path {
            Some(path) if !cfg.default_backends.is_empty() => {
                format!("{path} (default: {})", cfg.default_backends.join(", "))
            }
            Some(path) => path.clone(),
            None => "none found (falls back to .portal UseIn matching)".to_string(),
        };
        let _ = writeln!(out, "  Config file:      {config_line}");

        let format_res = |res: &PortalBackendResolution| -> String {
            match res {
                PortalBackendResolution::Resolved { backend, via_legacy_use_in: false } => backend.clone(),
                PortalBackendResolution::Resolved { backend, via_legacy_use_in: true } => {
                    format!("{backend} (via UseIn)")
                }
                PortalBackendResolution::Disabled => "disabled (none)".into(),
                PortalBackendResolution::ConfiguredMissing { configured } => {
                    format!("missing (configured: {})", configured.join(", "))
                }
                PortalBackendResolution::Unresolved => "unconfigured".into(),
            }
        };
        let _ = writeln!(
            out,
            "  Backends:         Screenshot={}, ScreenCast={}, GlobalShortcuts={}",
            format_res(&cfg.screenshot_backend),
            format_res(&cfg.screencast_backend),
            format_res(&cfg.global_shortcuts_backend),
        );
        let installed = if cfg.installed_backends.is_empty() {
            "none found".to_string()
        } else {
            cfg.installed_backends.join(", ")
        };
        let _ = writeln!(out, "  Installed:        {installed}");
    }

    if !methods.is_empty() {
        let _ = writeln!(out, "\nCapture methods (presence only; no capture or prompt run):");
        for check in methods {
            let _ = writeln!(
                out,
                "  {:<24}{:<16}{}",
                check.backend.name(),
                check.availability.label(),
                check.reason,
            );
        }
    }

    let _ = writeln!(out, "\nBackend plan, first choice first:");
    for (feature, rungs) in &plan.rungs {
        let names: Vec<_> = rungs.iter().map(|b| b.name()).collect();
        let _ = writeln!(out, "  {:<14}{}", format!("{feature:?}"), names.join(" > "));
    }
    for note in &plan.notes {
        let _ = writeln!(out, "note: {note}");
    }
    out
}

#[cfg(target_os = "windows")]
fn attach_parent_console() {
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_parent_console() {}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;

    #[test]
    fn the_default_filter_drops_desktop_library_chatter_only() {
        use log::{Level, Log as _};
        let logger = env_logger::Builder::new().parse_filters(super::DEFAULT_LOG_FILTER).build();
        let enabled = |target: &str, level| logger.enabled(&log::Metadata::builder().target(target).level(level).build());
        for target in ["zbus::object_server", "zbus::connection::handshake::client", "libwayshot_xcap::screencopy", "tracing::span"] {
            assert!(!enabled(target, Level::Info), "{target}");
            assert!(enabled(target, Level::Warn), "{target}");
        }
        assert!(enabled("sharex_app::jobs", Level::Info));
        assert!(enabled("gpui::window", Level::Info));
    }

    #[test]
    fn a_crash_report_start_is_found_with_its_files_and_setup_options() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(take_crash_report(&args(&["-portable", "-RectangleRegion"])), None);
        assert_eq!(take_crash_report(&args(&["--crash-log", "log.txt"])), None, "a log without a report is a normal start");
        assert_eq!(
            take_crash_report(&args(&["-portable", "--crash-report", "c.txt", "--crash-log", "log.txt"])),
            Some(CrashReport { file: PathBuf::from("c.txt"), log_file: Some(PathBuf::from("log.txt")), args: args(&["-portable"]) })
        );
        assert_eq!(
            take_crash_report(&args(&["--crash-report", "c.txt"])),
            Some(CrashReport { file: PathBuf::from("c.txt"), log_file: None, args: Vec::new() })
        );
    }

    #[test]
    fn only_a_crash_file_is_removed_after_the_report_reads_it() {
        assert!(is_crash_file(&crash_file(1234)));
        assert!(!is_crash_file(&std::env::temp_dir().join("ShareX-crash-x.txt")));
        assert!(!is_crash_file(&std::env::temp_dir().join("notes.txt")));
        assert!(!is_crash_file(&std::env::temp_dir().join("sub").join("ShareX-crash-1234.txt")));
        assert!(!is_crash_file(std::path::Path::new("ShareX-crash-1234.txt")));
    }

    #[test]
    fn a_crash_report_names_the_version_and_the_system() {
        let text = crash_text("thread 'main' panicked at a.rs:1:2:\nboom");
        assert!(text.starts_with(&format!("ShareX {} ({} ", env!("CARGO_PKG_VERSION"), std::env::consts::OS)), "{text}");
        assert!(text.ends_with("\n\nthread 'main' panicked at a.rs:1:2:\nboom"), "{text}");
    }

    #[test]
    fn restart_after_is_taken_out_of_the_arguments() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (rest, pid) = take_restart_after(args(&["-portable", "-silent", "-restart-after", "1234", "-RectangleRegion"]));
        assert_eq!(rest, args(&["-portable", "-silent", "-RectangleRegion"]));
        assert_eq!(pid, Some(1234));
        let (rest, pid) = take_restart_after(args(&["--Restart-After", "x", "file.png"]));
        assert_eq!((rest, pid), (args(&["file.png"]), None));
        // A file named like the option is not the option.
        assert_eq!(take_restart_after(args(&["restart-after", "5"])).1, None);
    }

    const BUSY: &str = "dispatching input for window WindowId(1v1): RefCell already borrowed: attempted mutable App borrow at \
        gpui-pre-0.3.15\\src\\window.rs:2298:22; existing mutable borrow group began at gpui-pre-0.3.15\\src\\app\\async_context.rs:178:28";

    #[test]
    fn a_busy_app_error_names_the_sharex_code_on_the_stack_in_a_debug_build() {
        assert!(super::is_busy_app_error(BUSY));
        assert!(!super::is_busy_app_error("Invalid window handle. (0x80070578)"));
        let logged = guard_record("gpui::window", Level::Error, BUSY).unwrap();
        assert!(logged.starts_with(BUSY));
        assert_eq!(logged.contains("ShareX code on the stack"), cfg!(debug_assertions));
        // Below error level the message is left as it is.
        assert_eq!(guard_record("gpui::window", Level::Warn, BUSY).as_deref(), Some(BUSY));
    }

    #[test]
    fn only_the_active_status_error_for_a_removed_window_is_dropped() {
        let file = Some("/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-fast-0.1.22/src/window.rs");
        let gone = "handling active status change for window WindowId(7v1): window not found";
        assert!(super::is_removed_window_status_noise(file, gone));
        // The upstream GPUI that GPUI Fast comes from has the same handler.
        assert!(super::is_removed_window_status_noise(Some("/home/u/.cargo/registry/src/x/gpui-pre-0.3.15/src/window.rs"), gone));
        // Windows' paths, and GPUI's macOS copy of the window code, are GPUI's too.
        assert!(super::is_removed_window_status_noise(Some(r"C:\Users\a\.cargo\registry\src\x\gpui-pre-0.3.16\src\window.rs"), gone));
        assert!(super::is_removed_window_status_noise(Some("/r/gpui-pre-apple-0.3.15/vendor/gpui/src/window.rs"), gone));
        // The same handler failing for a window that still exists, another handler, or another cause still logs.
        assert!(!super::is_removed_window_status_noise(file, "handling active status change for window WindowId(7v1): RefCell already borrowed"));
        assert!(!super::is_removed_window_status_noise(file, "handling active status change for window WindowId(7v1): window not found: more"));
        assert!(!super::is_removed_window_status_noise(file, "handling visibility change for window WindowId(7v1): window not found"));
        assert!(!super::is_removed_window_status_noise(file, "handling active status change: window not found"));
        assert!(!super::is_removed_window_status_noise(file, "window not found"));
        // The same text from another source, or from none, is not GPUI's.
        assert!(!super::is_removed_window_status_noise(Some("crates/sharex-app/src/window.rs"), gone));
        assert!(!super::is_removed_window_status_noise(Some("/r/gpui-fast-0.1.22/src/app.rs"), gone));
        assert!(!super::is_removed_window_status_noise(None, gone));
    }

    #[test]
    fn sharex_frames_keeps_sharex_functions_with_their_place() {
        let backtrace = "   0: std::backtrace::Backtrace::force_capture\n             at /rustc/library/std/src/backtrace.rs:312\n   \
            1: sharex::guard_record\n             at .\\crates\\sharex\\src\\main.rs:383\n   \
            2: <sharex::init_logger::Logger as log::Log>::log\n             at .\\crates\\sharex\\src\\main.rs:420\n   \
            3: gpui_pre_windows::events::WindowsWindowInner::handle_msg\n             at C:\\registry\\events.rs:109\n   \
            4: sharex_app::platform::show_window\n             at .\\crates\\sharex-app\\src\\platform.rs:50\n   \
            5: sharex_app::main_window::show::closure$0\n   \
            6: <sharex_ui::flyout::FlyoutMenu as gpui::Render>::render\n   \
            7: gpui::app::App::update\n";
        assert_eq!(
            super::sharex_frames(backtrace),
            "    sharex_app::platform::show_window at .\\crates\\sharex-app\\src\\platform.rs:50\n    sharex_app::main_window::show::closure$0\n    \
             sharex_ui::flyout::FlyoutMenu as gpui::Render>::render"
        );
        assert_eq!(super::sharex_frames("   0: std::rt::lang_start\n"), "    (none)");
    }

    #[test]
    fn ftp_library_records_below_info_are_dropped_and_password_lines_are_redacted() {
        assert_eq!(guard_record("suppaftp::sync_ftp::control", Level::Trace, "CC OUT: PASS hunter2"), None);
        assert_eq!(guard_record("suppaftp", Level::Debug, "anything"), None);
        assert_eq!(guard_record("suppaftp", Level::Info, "welcome").as_deref(), Some("welcome"));
        // Whatever the target: a PASS or ACCT line never reaches a log with its secret.
        assert_eq!(guard_record("other", Level::Debug, "CC OUT: PASS hunter2").as_deref(), Some("CC OUT: PASS ***"));
        assert_eq!(guard_record("other", Level::Info, "PASS hunter2").as_deref(), Some("PASS ***"));
        assert_eq!(guard_record("other", Level::Info, "acct hunter2").as_deref(), Some("ACCT ***"));
        assert_eq!(guard_record("other", Level::Info, "Passing the test").as_deref(), Some("Passing the test"));
        assert_eq!(guard_record("other", Level::Info, "USER bob").as_deref(), Some("USER bob"));
        assert_eq!(guard_record("libwayshot_xcap::dispatch", Level::Error, "Ignoring a wl_output with version < 4."), None);
        assert_eq!(guard_record("libwayshot_xcap::dispatch", Level::Warn, "Ignoring a wl_output with version < 4."), None);
        assert_eq!(guard_record("libwayshot::dispatch", Level::Error, "Ignoring a wl_output with version < 4."), None);
        assert_eq!(guard_record("libwayshot_xcap", Level::Error, "No suitable frame format found"), None);
        assert_eq!(guard_record("sharex_capture", Level::Error, "No suitable frame format found").as_deref(), Some("No suitable frame format found"));
        assert_eq!(guard_record("libwayshot_xcap::dispatch", Level::Error, "real failure").as_deref(), Some("real failure"));
        assert_eq!(guard_record("libwayshot_xcap::dispatch", Level::Warn, "real warning").as_deref(), Some("real warning"));
        assert_eq!(
            guard_record("libwayshot_xcap::dispatch", Level::Error, "Ignoring a wl_output with version < 4: unexpected detail").as_deref(),
            Some("Ignoring a wl_output with version < 4: unexpected detail")
        );
        assert_eq!(
            guard_record("sharex_app::screen_recording", Level::Error, "Ignoring a wl_output with version < 4.").as_deref(),
            Some("Ignoring a wl_output with version < 4.")
        );
    }

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    #[test]
    fn a_running_instance_refuses_startup_options_and_standalone_commands() {
        for args in [
            &["-multi"][..],
            &["-m"],
            &["/multi"],
            &["-portable"],
            &["--sandbox"],
            &["---sandbox"],
            &["/sandbox"],
            &["-nohotkeys"],
            &["-p", "-RectangleRegion"],
            &["--diagnose"],
            &["--help"],
            &["-V"],
            &["instance", "list"],
            &["route", "list"],
            &["upload", "a.png"],
            &["-silent", "upload", "a.png"],
            &["-s", "upload", "a.png"],
            &["/s", "upload", "a.png"],
        ] {
            assert!(validate_forwarded(&s(args)).is_err(), "args: {args:?}");
        }
        for args in [&[][..], &["-RectangleRegion"], &["-silent"], &["-task", "My task", "a.png"], &["-task", "upload", "a.png"], &["-ImageEditor", "a.png"], &["a.png", "upload.png"], &["-PrintScreen"]] {
            assert!(validate_forwarded(&s(args)).is_ok(), "args: {args:?}");
        }
    }

    #[test]
    fn the_parameter_of_a_switch_is_not_a_command_line_verb() {
        let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(cli_routes::try_run(&s(&["-task", "upload", "a.png"])), None);
        assert_eq!(cli_routes::try_run(&s(&["-task", "route"])), None);
        // `/portable` is a switch, as for the start: the verb after it runs.
        assert_eq!(cli_routes::verb_index(&s(&["/portable", "upload", "a.png"])), Some(1));
        assert_eq!(cli_routes::verb_index(&s(&["-p", "/sandbox", "route"])), Some(2));
        assert!(matches!(parse_args_from(s(&["-task", "image-editor"])), Command::App(_)));
        assert!(matches!(parse_args_from(s(&["image-editor"])), Command::App(_)));
        assert!(matches!(parse_args_from(s(&["-image-editor", "a.png"])), Command::ImageEditor(Some(_))));
    }

    #[test]
    fn a_forwarded_launch_opens_the_ui_only_for_personal_folder_errors() {
        let paths = sharex_core::AppPaths { personal_folder: std::env::temp_dir().join("sharex-fwd-test"), portable: false, sandbox: true };
        let startup = |errors| sharex_core::paths::PersonalPathStartup { paths: paths.clone(), detection_method: None, errors };
        assert!(!sharex_app::forwarded_launch_needs_window(&startup(Vec::new())));
        // Each box `PersonalPathManager.Initialize` can show in C#: the folder that cannot be created (from portable
        // mode, the policy or `PersonalPath.cfg`) and the old config's migration (its folder, then the move).
        use sharex_core::paths::StartupError;
        let folder = StartupError::PersonalFolder {
            folder: PathBuf::from("blocked"),
            detection_method: Some("Registry".into()),
            access_blocked: false,
            error: "gone".into(),
        };
        for error in [folder, StartupError::CreateDirectory { error: "e".into() }, StartupError::Migration { error: "boom".into() }] {
            assert!(sharex_app::forwarded_launch_needs_window(&startup(vec![error])));
        }
    }

    struct TempTestDir(PathBuf);
    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_forwarded_launch_shows_the_error_box_only_when_no_other_launch_shows_it() {
        let path_dir = sharex_test_support::temp_path("fwdbox");
        let dir = TempTestDir(path_dir);
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("k.box.lock");
        // No errors: exit without even looking at the lock.
        assert!(forwarded_box(false, || panic!("no lock is taken without errors")).is_none());
        // The first launch with errors takes the lock and keeps it while its box is open.
        let first = forwarded_box(true, || single_instance::try_claim_box(&path)).expect("shows the box");
        assert!(first.is_some(), "holds the lock");
        // The next launch finds it open and exits after forwarding.
        assert!(forwarded_box(true, || single_instance::try_claim_box(&path)).is_none());
        // Once the box closed (the lock dropped, as when its process ends), the next launch shows it again.
        drop(first);
        assert!(forwarded_box(true, || single_instance::try_claim_box(&path)).is_some_and(|lock| lock.is_some()));
        // A lock that cannot be made does not hide the errors.
        let failed = forwarded_box(true, || Err(std::io::Error::other("no folder"))).expect("shows the box");
        assert!(failed.is_none());
    }

    #[test]
    fn help_requests_trigger_help() {
        for args in [
            &["--help"][..],
            &["-h"],
            &["-help"],
            &["-?"],
            &["/?"],
            &["/h"],
            &["/help"],
            &["help"],
            &["-portable", "--help"],
            &["-sandbox", "-p", "-h"],
            &["--PORTABLE", "/silent", "-help"],
            &["upload", "--help"],
            &["route", "-h"],
            &["instance", "help"],
            &["-portable", "upload", "-h"],
        ] {
            assert_eq!(early_exit(&s(args)), Some(EarlyExit::Help), "args: {args:?}");
        }
    }

    #[test]
    fn version_requests_trigger_version() {
        for args in [
            &["--version"][..],
            &["-V"],
            &["-version"],
            &["/version"],
            &["-portable", "--version"],
            &["--sandbox", "/P", "-V"],
        ] {
            assert_eq!(early_exit(&s(args)), Some(EarlyExit::Version), "args: {args:?}");
        }
    }

    #[test]
    fn non_early_exit_arguments_return_none() {
        for args in [
            &[][..],
            &["-v"],
            &["-portable"],
            &["-ImageEditor", "-h"],
            &["-ImageEditor", "/h"],
            &["-ImageEditor", "-V"],
            &["route", "explain", "/h"],
            &["instance", "rename", "x", "-h"],
            &["instance", "add", "Imgur", "-V"],
            &["-task", "upload", "--help"],
            &["upload", "help.txt"],
            &["upload", "-h.png"],
            &["route", "set", "png", "help"],
            &["-portable", "-RectangleRegion"],
            &["route", "list"],
        ] {
            assert_eq!(early_exit(&s(args)), None, "args: {args:?}");
        }
    }

    #[test]
    fn usage_text_preserves_indentation_and_reuses_cli_routes() {
        let text = usage_text();
        assert!(text.contains(&cli_routes::usage_text()));
        assert!(text.contains("next to the executable"));
        assert!(text.contains("-RectangleRegion"));
        assert!(text.contains("-PrintScreen"));

        let lines: Vec<&str> = text.lines().collect();
        let options_start = lines.iter().position(|&l| l == "Options:").expect("Options section") + 1;
        let options_end = lines[options_start..].iter().position(|&l| l.is_empty()).expect("end of Options") + options_start;
        assert!(options_end > options_start);
        for line in &lines[options_start..options_end] {
            assert!(line.starts_with("  ") && !line.starts_with("   "), "expected two-space indent on option line: {line:?}");
        }

        assert!(lines.iter().any(|l| l.starts_with("  -portable, -p")));
        assert!(lines.iter().any(|l| l.starts_with("  -sandbox")));
        assert!(lines.iter().any(|l| l.starts_with("  -silent")));
        assert!(lines.iter().any(|l| l.starts_with("  -ImageEditor [FILE]")));
        assert!(lines.iter().any(|l| l.starts_with("  --diagnose")));
        assert!(lines.iter().any(|l| l.starts_with("  --export-profile")));
        assert!(lines.iter().any(|l| l.starts_with("  sharex instance list")));
        assert!(lines.iter().any(|l| l.starts_with("  sharex route list")));
        assert!(lines.iter().any(|l| l.starts_with("  sharex upload ")));
    }

    #[test]
    fn diagnose_report_formats_wayland_portal_kwin_timeout_missing_and_old_portal() {
        use sharex_capture::health::{
            KdeEntryProbe, KwinProbe, LinuxHealthReport, PortalBackendResolution, PortalConfigInfo, PortalInterfaceStatus,
            PortalProbe, PortalServiceStatus, ScreenCastCapabilities, ScreenCastStatus, WaylandGlobal, WaylandProbe,
            WindowListSource,
        };
        use sharex_session::{Environment, Os, Overrides, SessionProfile};
        use std::collections::BTreeMap;

        // 1. Hyprland Wayland with probed globals, running portal v6, and home-shortened portals.conf.
        let env = Environment {
            variables: BTreeMap::from([
                ("XDG_SESSION_TYPE".into(), "wayland".into()),
                ("XDG_CURRENT_DESKTOP".into(), "Hyprland".into()),
                ("WAYLAND_DISPLAY".into(), "wayland-1".into()),
            ]),
            os_release: "ID=arch\n".into(),
            ..Default::default()
        };
        let health = LinuxHealthReport {
            wayland: WaylandProbe::Probed(vec![
                WaylandGlobal { interface: "ext_image_copy_capture_manager_v1".into(), version: 1 },
                WaylandGlobal { interface: "ext_output_image_capture_source_manager_v1".into(), version: 1 },
                WaylandGlobal { interface: "zwlr_screencopy_manager_v1".into(), version: 3 },
                WaylandGlobal { interface: "zwlr_layer_shell_v1".into(), version: 5 },
            ]),
            portal: PortalProbe {
                service: PortalServiceStatus::Running,
                screenshot: PortalInterfaceStatus::Present { version: Some(2) },
                screencast: ScreenCastStatus::Present(ScreenCastCapabilities {
                    version: Some(6),
                    available_source_types: Some(7),
                    available_cursor_modes: Some(3),
                }),
                global_shortcuts: PortalInterfaceStatus::Present { version: Some(1) },
                config: PortalConfigInfo {
                    config_path: Some("~/.config/xdg-desktop-portal/hyprland-portals.conf".into()),
                    default_backends: vec!["hyprland".into(), "gtk".into()],
                    installed_backends: vec!["gtk".into(), "hyprland".into()],
                    screenshot_backend: PortalBackendResolution::Resolved {
                        backend: "hyprland".into(),
                        via_legacy_use_in: false,
                    },
                    screencast_backend: PortalBackendResolution::Resolved {
                        backend: "hyprland".into(),
                        via_legacy_use_in: false,
                    },
                    global_shortcuts_backend: PortalBackendResolution::Resolved {
                        backend: "hyprland".into(),
                        via_legacy_use_in: false,
                    },
                },
            },
            ..Default::default()
        };
        let mut profile = SessionProfile::from_environment(Os::Linux, &env);
        profile.wayland_globals = health.wayland.interface_names();
        let plan = sharex_session::plan(&profile, &Overrides::default());
        let signals = capture_signals_from_health(&health);
        let methods = sharex_session::assess_capture_methods(&profile, &signals);
        let report = format_diagnose_report(&profile, &plan, Some(&health), &methods);

        assert!(report.contains("Globals:     4 offered"), "{report}");
        assert!(report.contains("ext_image_copy_capture_manager_v1 (v1)"), "{report}");
        assert!(report.contains("sources: monitor, window, virtual; cursor: hidden, embedded; remember permission: yes"), "{report}");
        assert!(report.contains("~/.config/xdg-desktop-portal/hyprland-portals.conf"), "{report}");
        assert!(report.contains("ext-image-copy-capture"), "{report}");
        assert!(report.contains("permission not tested"), "{report}");
        assert!(!report.contains("not probed yet"), "{report}");
        assert!(!report.contains("KDE entry:"), "{report}");
        assert!(report.contains("Window list: X11 apps only"), "{report}");

        // 2. KDE Plasma with KWin ScreenShot2 present and an old portal (ScreenCast v3).
        let kde_env = Environment {
            variables: BTreeMap::from([
                ("XDG_SESSION_TYPE".into(), "wayland".into()),
                ("XDG_CURRENT_DESKTOP".into(), "KDE".into()),
                ("WAYLAND_DISPLAY".into(), "wayland-0".into()),
            ]),
            os_release: "ID=debian\nVERSION_ID=\"12\"\n".into(),
            ..Default::default()
        };
        let kde_health = LinuxHealthReport {
            wayland: WaylandProbe::Probed(vec![WaylandGlobal { interface: "wl_output".into(), version: 4 }]),
            portal: PortalProbe {
                service: PortalServiceStatus::Running,
                screenshot: PortalInterfaceStatus::Present { version: Some(2) },
                screencast: ScreenCastStatus::Present(ScreenCastCapabilities {
                    version: Some(3),
                    available_source_types: Some(3),
                    available_cursor_modes: Some(1),
                }),
                global_shortcuts: PortalInterfaceStatus::Absent,
                config: PortalConfigInfo::default(),
            },
            kwin_screenshot2: KwinProbe::Present { version: Some(4) },
            kde_entry: KdeEntryProbe::Temporary,
            window_list: WindowListSource::Kde,
            ..Default::default()
        };
        let mut kde_profile = SessionProfile::from_environment(Os::Linux, &kde_env);
        kde_profile.wayland_globals = kde_health.wayland.interface_names();
        let kde_plan = sharex_session::plan(&kde_profile, &Overrides::default());
        let kde_methods = sharex_session::assess_capture_methods(&kde_profile, &capture_signals_from_health(&kde_health));
        let kde_report = format_diagnose_report(&kde_profile, &kde_plan, Some(&kde_health), &kde_methods);

        assert!(kde_report.contains("kwin-screenshot2"), "{kde_report}");
        assert!(kde_report.contains("authorization not tested"), "{kde_report}");
        assert!(kde_report.contains("KDE entry:   none installed; ShareX writes a temporary one while it runs"), "{kde_report}");
        assert!(kde_report.contains("Window list: KDE (KWin script, needs Plasma 6)"), "{kde_report}");
        assert!(kde_report.contains("remember permission: no (needs v4+)"), "{kde_report}");
        assert!(kde_report.contains("GlobalShortcuts:  not exposed"), "{kde_report}");
        // Probed globals pruned ext-image-copy-capture and wlr-screencopy from the real plan.
        assert!(kde_report.contains("Capture       kwin-screenshot2 > portal"), "{kde_report}");

        // 3. Missing portal and timed-out Wayland probe.
        let missing_health = LinuxHealthReport {
            wayland: WaylandProbe::TimedOut,
            portal: PortalProbe {
                service: PortalServiceStatus::NotInstalled,
                ..Default::default()
            },
            ..Default::default()
        };
        let profile_missing = SessionProfile::from_environment(Os::Linux, &env);
        let plan_missing = sharex_session::plan(&profile_missing, &Overrides::default());
        let methods_missing =
            sharex_session::assess_capture_methods(&profile_missing, &capture_signals_from_health(&missing_health));
        let report_missing = format_diagnose_report(&profile_missing, &plan_missing, Some(&missing_health), &methods_missing);
        assert!(report_missing.contains("timed out after 2s"), "{report_missing}");
        assert!(report_missing.contains("not available (not running and not installed on session bus)"), "{report_missing}");
        assert!(report_missing.contains("could not check"), "{report_missing}");

        // 4. Timed-out portal service.
        let timeout_health = LinuxHealthReport {
            wayland: WaylandProbe::Probed(Vec::new()),
            portal: PortalProbe {
                service: PortalServiceStatus::TimedOut,
                ..Default::default()
            },
            ..Default::default()
        };
        let methods_timeout =
            sharex_session::assess_capture_methods(&profile_missing, &capture_signals_from_health(&timeout_health));
        let report_timeout = format_diagnose_report(&profile_missing, &plan_missing, Some(&timeout_health), &methods_timeout);
        assert!(report_timeout.contains("Service:          could not check (timed out after 2s)"), "{report_timeout}");

        // 5. Windows/macOS and X11 output still works cleanly.
        let win_profile = SessionProfile::from_environment(Os::Windows, &Environment::default());
        let win_plan = sharex_session::plan(&win_profile, &Overrides::default());
        let win_methods = sharex_session::assess_capture_methods(&win_profile, &Default::default());
        let win_report = format_diagnose_report(&win_profile, &win_plan, None, &win_methods);
        assert!(win_report.contains("OS:          Windows"), "{win_report}");
        assert!(win_report.contains("Globals:     not applicable"), "{win_report}");
        assert!(!win_report.contains("Desktop portal:"), "{win_report}");
        assert!(win_report.contains("Capture       native"), "{win_report}");
    }
}

