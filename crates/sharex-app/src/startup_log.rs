//! The lines ShareX writes to the debug log as it starts (`Program.Run`), with the Rust and GPUI versions where the C#
//! app writes the .NET version (D091).

use crate::display_diagnostics::GPUI_KIT_VERSION;
use sharex_core::AppPaths;
use std::ffi::OsString;
use std::sync::OnceLock;
use std::time::Instant;

/// When the process started (`Program._startTimer`), for the `Startup time:` line.
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// Starts the startup clock. `main` calls it first, as `Program.Main` starts its stopwatch; a later call keeps the first time.
pub fn process_started() {
    let _ = PROCESS_START.set(Instant::now());
}

/// `Startup time: <ms> ms`, the C# app's line, measured from [`process_started`] (or from the first call here, when
/// `main` did not start the clock).
fn startup_time_line(elapsed: std::time::Duration) -> String {
    format!("Startup time: {} ms", elapsed.as_millis())
}

/// Writes the `Startup time:` line: the main window (or the tray, on a silent start) is up.
pub(crate) fn write_startup_time() {
    log::info!("{}", startup_time_line(PROCESS_START.get_or_init(Instant::now).elapsed()));
}

/// The Rust compiler that built this copy (`build.rs`).
pub const RUST_VERSION: &str = env!("SHAREX_RUSTC_VERSION");

/// GPUI itself, GPUI Fast: the `gpui-fast` version GPUI Fast published, which both ShareX copies below start from (the
/// test of `Cargo.lock` checks them against it).
#[cfg(test)]
pub const GPUI_VERSION: &str = "0.1.24";

/// ShareX's patched copy of GPUI Fast's core crate (`[patch.crates-io]`, #1853), on every platform: what the log
/// names as `GPUI (gpui-fast)`.
pub const GPUI_CORE_VERSION: &str = "0.1.24+sharex.2";

/// ShareX's patched copy of GPUI Fast's Linux platform (`[patch.crates-io]`), named in the log on Linux.
pub const GPUI_LINUX_VERSION: &str = "0.1.24+sharex.1";

/// What the lines say about this run.
struct Startup {
    version: String,
    build: &'static str,
    command_line: String,
    personal_path: String,
    detection_method: Option<String>,
    operating_system: String,
    elevated: bool,
}

fn lines(s: &Startup) -> Vec<String> {
    let mut lines = vec![
        "ShareX starting.".to_string(),
        format!("Version: {}", s.version),
        format!("Build: {}", s.build),
        format!("Command line: {}", s.command_line),
        format!("Personal path: {}", s.personal_path),
    ];
    if let Some(method) = &s.detection_method {
        lines.push(format!("Personal path detection method: {method}"));
    }
    lines.extend([
        format!("Operating system: {}", s.operating_system),
        format!("Rust version: {RUST_VERSION}"),
        format!("GPUI Kit: {GPUI_KIT_VERSION}"),
        format!("GPUI (gpui-fast): {GPUI_CORE_VERSION}"),
    ]);
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        lines.push(format!("GPUI Linux (ShareX copy): {GPUI_LINUX_VERSION}"));
    }
    lines.extend([
        // `bool.ToString()`.
        format!("Running as elevated process: {}", if s.elevated { "True" } else { "False" }),
    ]);
    lines
}

/// Strips URL userinfo, query strings and fragments (`?token=...`, `#...`) and escapes `\r`, `\n` and other control
/// characters so logged CLI arguments cannot leak URL secrets or inject forged log lines.
pub(crate) fn sanitize_cli_arg(arg: &str) -> String {
    let stripped = strip_urls(arg, &['"', '\'', '<', '>']);
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        match ch {
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// `text` with every URL in it cut to `scheme://host/path`: no user name, password, query string or fragment. A URL ends
/// at white space or one of `ends`; the punctuation it ends with belongs to the sentence and stays.
pub(crate) fn strip_urls(text: &str, ends: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find("://") {
        let colon = cursor + rel;
        let scheme_start = text[cursor..colon]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(cursor, |idx| cursor + idx + text[cursor + idx..].chars().next().map_or(1, char::len_utf8));
        let valid_scheme = text[scheme_start..colon].starts_with(|c: char| c.is_ascii_alphabetic())
            && !text[..scheme_start].ends_with(|c: char| c.is_ascii_alphanumeric());
        let body_start = colon + 3;
        out.push_str(&text[cursor..body_start]);
        cursor = body_start;
        if !valid_scheme {
            continue;
        }

        let body_end = text[body_start..].find(|c: char| c.is_whitespace() || ends.contains(&c)).map_or(text.len(), |end| body_start + end);
        let body = &text[body_start..body_end];
        let url = body.trim_end_matches([':', ';', ',', '.']);
        let authority = url.split(['/', '?', '#']).next().unwrap_or_default();
        if !authority.contains('@') && authority.contains(':') && url[authority.len()..].contains('@') {
            // A raw `/`, `?` or `#` in a password ends the authority early (`user:p/ss@host`): show nothing of it.
            out.push_str("[redacted]");
        } else {
            let without_query = url.split(['?', '#']).next().unwrap_or_default();
            out.push_str(authority.rsplit_once('@').map_or(authority, |(_, host)| host));
            out.push_str(&without_query[authority.len()..]);
        }
        out.push_str(&body[url.len()..]);
        cursor = body_end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// `Environment.CommandLine`: the program and its sanitized arguments, one with whitespace in it quoted.
pub(crate) fn command_line(args: impl IntoIterator<Item = OsString>) -> String {
    args.into_iter()
        .map(|a| {
            let raw = a.to_string_lossy();
            let needs_quotes = raw.is_empty() || raw.contains(char::is_whitespace);
            let clean = sanitize_cli_arg(&raw);
            if needs_quotes { format!("\"{clean}\"") } else { clean }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What `ApplicationDiagnostics.WriteStartupFlags` lists, each `true` when it applies to this run.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StartupFlags {
    /// `ApplicationInfo.Dev` ([`crate::main_window::DEV`]): every build not built with `SHAREX_DEV=false`.
    pub dev: bool,
    /// `-multi` or `-m`.
    pub multi_instance: bool,
    pub portable: bool,
    /// `-silent` or `-s` (not the Minimize to tray on start setting).
    pub silent_run: bool,
    pub sandbox: bool,
    /// `-NoHotkeys`.
    pub ignore_hotkey_warning: bool,
    pub disable_update_check: bool,
    pub disable_upload: bool,
    pub disable_logging: bool,
}

/// `WriteStartupFlags`: `Flags: Dev, Portable, ...` in that order, or nothing when none applies.
pub(crate) fn flags_line(f: StartupFlags) -> Option<String> {
    let names = [
        (f.dev, "Dev"),
        (f.multi_instance, "MultiInstance"),
        (f.portable, "Portable"),
        (f.silent_run, "SilentRun"),
        (f.sandbox, "Sandbox"),
        (f.ignore_hotkey_warning, "IgnoreHotkeyWarning"),
        (f.disable_update_check, "DisableUpdateCheck"),
        (f.disable_upload, "DisableUpload"),
        (f.disable_logging, "DisableLogging"),
    ];
    let set: Vec<&str> = names.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    (!set.is_empty()).then(|| format!("Flags: {}", set.join(", ")))
}

/// Writes the `Flags:` line for this run (`Program.Run` writes it after creating the application folders).
pub(crate) fn write_flags(options: &crate::StartOptions, paths: &AppPaths) {
    let flags = StartupFlags {
        dev: crate::main_window::DEV,
        multi_instance: options.commands.iter().any(|c| c.is_command && (c.check_command("multi") || c.check_command("m"))),
        portable: paths.portable,
        silent_run: options.silent,
        sandbox: paths.sandbox,
        ignore_hotkey_warning: options.ignore_hotkey_warning,
        disable_update_check: sharex_core::sys::disable_update_check_policy(),
        disable_upload: sharex_core::sys::disable_upload_policy(),
        disable_logging: sharex_core::sys::disable_logging_policy(),
    };
    if let Some(line) = flags_line(flags) {
        log::info!("{line}");
    }
}

/// The version string written to the startup log: the crate version from `Cargo.toml`, with `Portable` appended in
/// portable mode.
pub(crate) fn startup_version(portable: bool) -> String {
    if portable {
        format!("{} Portable", env!("CARGO_PKG_VERSION"))
    } else {
        env!("CARGO_PKG_VERSION").to_string()
    }
}

/// Writes the lines for a run that uses `paths`.
pub(crate) fn write(paths: &AppPaths, detection_method: Option<String>) {
    let startup = Startup {
        version: startup_version(paths.portable),
        build: crate::main_window::build_name(),
        command_line: command_line(std::env::args_os()),
        personal_path: format!("{}{}", paths.personal_folder.display(), if paths.sandbox { " (sandbox)" } else { "" }),
        detection_method,
        // `GetOperatingSystemProductName(true)`; every target ShareX builds for is 64-bit.
        operating_system: format!("{} ({}-bit)", crate::sys::display::os_product_name(), usize::BITS),
        elevated: crate::sys::display::is_elevated(),
    };
    for line in lines(&startup) {
        log::info!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_line_lists_what_applies_in_the_csharp_order() {
        assert_eq!(flags_line(StartupFlags::default()), None);
        let flags = StartupFlags { dev: true, portable: true, silent_run: true, disable_upload: true, disable_logging: true, ..Default::default() };
        assert_eq!(flags_line(flags).as_deref(), Some("Flags: Dev, Portable, SilentRun, DisableUpload, DisableLogging"));
        let all = StartupFlags { dev: true, multi_instance: true, portable: true, silent_run: true, sandbox: true, ignore_hotkey_warning: true, disable_update_check: true, disable_upload: true, disable_logging: true };
        assert_eq!(
            flags_line(all).as_deref(),
            Some("Flags: Dev, MultiInstance, Portable, SilentRun, Sandbox, IgnoreHotkeyWarning, DisableUpdateCheck, DisableUpload, DisableLogging")
        );
    }

    #[test]
    fn the_startup_time_line_is_the_csharp_line_in_whole_milliseconds() {
        assert_eq!(startup_time_line(std::time::Duration::from_micros(1_234_900)), "Startup time: 1234 ms");
        assert_eq!(startup_time_line(std::time::Duration::ZERO), "Startup time: 0 ms");
    }

    #[test]
    fn the_startup_version_uses_the_package_version() {
        let pkg = env!("CARGO_PKG_VERSION");
        assert_eq!(startup_version(false), pkg);
        assert_eq!(startup_version(true), format!("{pkg} Portable"));
    }

    #[test]
    fn the_startup_lines_name_the_rust_and_gpui_versions() {
        let startup = Startup {
            version: "22.4 Dev".into(),
            build: "Release",
            command_line: "sharex -silent".into(),
            personal_path: "/home/user/Documents/ShareX".into(),
            detection_method: None,
            operating_system: "Omarchy (64-bit)".into(),
            elevated: false,
        };
        let mut expected = vec![
                "ShareX starting.".to_string(),
                "Version: 22.4 Dev".into(),
                "Build: Release".into(),
                "Command line: sharex -silent".into(),
                "Personal path: /home/user/Documents/ShareX".into(),
                "Operating system: Omarchy (64-bit)".into(),
                format!("Rust version: {RUST_VERSION}"),
                format!("GPUI Kit: {GPUI_KIT_VERSION}"),
                format!("GPUI (gpui-fast): {GPUI_CORE_VERSION}"),
                "Running as elevated process: False".into(),
        ];
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            expected.insert(expected.len() - 1, format!("GPUI Linux (ShareX copy): {GPUI_LINUX_VERSION}"));
        }
        assert_eq!(lines(&startup), expected);
        assert!(RUST_VERSION.starts_with(|c: char| c.is_ascii_digit()), "{RUST_VERSION}");
    }

    #[test]
    fn the_detection_method_follows_the_personal_path() {
        let startup = Startup {
            version: "22.4 Dev Portable".into(),
            build: "Debug",
            command_line: String::new(),
            personal_path: "p".into(),
            detection_method: Some("Portable file".into()),
            operating_system: "o".into(),
            elevated: true,
        };
        let lines = lines(&startup);
        assert_eq!(lines[4..6], ["Personal path: p", "Personal path detection method: Portable file"]);
        assert_eq!(lines.last().map(String::as_str), Some("Running as elevated process: True"));
    }

    #[test]
    fn an_argument_with_a_space_is_quoted() {
        let args = ["/opt/sharex", "-task", "My task"].map(OsString::from);
        assert_eq!(command_line(args), "/opt/sharex -task \"My task\"");
    }

    #[test]
    fn cli_sanitizer_strips_url_queries_fragments_userinfo_and_escapes_newlines() {
        assert_eq!(
            sanitize_cli_arg("https://s3.example.com/bucket/shot.png?X-Amz-Signature=secret&token=abc#section"),
            "https://s3.example.com/bucket/shot.png"
        );
        assert_eq!(
            sanitize_cli_arg("https://admin:hunter2@example.com:8443/upload?api_key=123#frag"),
            "https://example.com:8443/upload"
        );
        assert_eq!(
            sanitize_cli_arg("--url=http://127.0.0.1:8080/cb?code=secret_code&state=xyz"),
            "--url=http://127.0.0.1:8080/cb"
        );
        assert_eq!(sanitize_cli_arg("/home/user/Screenshot #1.png"), "/home/user/Screenshot #1.png");
        // A password with an unescaped `/`, `?` or `#` in it, which ends the authority early.
        for url in ["https://user:pa/ss@example.com/a", "https://user:pa?ss@example.com/a", "https://user:pa#ss@example.com/a"] {
            assert_eq!(sanitize_cli_arg(url), "https://[redacted]");
        }
        let injected = sanitize_cli_arg("https://example.com/file.png?token=topsecret\n2026-12-01 INFO forged\rline");
        assert_eq!(injected, "https://example.com/file.png\\n2026-12-01 INFO forged\\rline");
        assert!(!injected.contains('\n') && !injected.contains('\r') && !injected.contains("topsecret"));

        let line = command_line(["sharex", "https://example.com/a.png?sig=secret", "arg\nwith\r\nnewlines"].map(OsString::from));
        assert_eq!(line, "sharex https://example.com/a.png \"arg\\nwith\\r\\nnewlines\"");
        assert!(!line.contains('\n') && !line.contains('\r') && !line.contains("secret"));
    }

    #[test]
    fn the_gpui_version_is_the_one_cargo_lock_pins() {
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap().replace('\r', "");
        let packages = |name: &str| -> Vec<String> {
            lock.split("\n[[package]]\n").filter(|pkg| pkg.lines().any(|l| l == format!("name = \"{name}\""))).map(str::to_string).collect()
        };
        // Both crates are ShareX's copies (`[patch.crates-io]`, one copy of each in the lock), each at the one git rev. Their
        // versions carry build metadata (`<version>+sharex.N`); the version before it is GPUI Fast's.
        let mut revs = Vec::new();
        for (name, expected, constant) in [("gpui-fast", GPUI_CORE_VERSION, "GPUI_CORE_VERSION"), ("gpui-fast-linux", GPUI_LINUX_VERSION, "GPUI_LINUX_VERSION")] {
            let pkgs = packages(name);
            assert_eq!(pkgs.len(), 1, "{name}: one copy expected in Cargo.lock, found {}", pkgs.len());
            let pkg = &pkgs[0];
            assert!(lock.contains(&format!("name = \"{name}\"\nversion = \"{expected}\"\n")), "update {constant}");
            assert!(pkg.contains(&format!("version = \"{GPUI_VERSION}+sharex.")), "{name} version mismatch in Cargo.lock:\n{pkg}");
            let source = pkg.lines().find(|l| l.starts_with("source = ")).unwrap_or_default();
            assert!(
                source.starts_with("source = \"git+https://github.com/ShareX/gpui-fast?rev="),
                "{name} lost the pinned ShareX/gpui-fast git rev (#951, #1441); check Cargo.toml [patch.crates-io]:\n{pkg}"
            );
            revs.push(source.rsplit('#').next().unwrap_or_default().trim_end_matches('"').to_string());
        }
        assert_eq!(revs[0], revs[1], "both gpui-fast crates come from the same ShareX/gpui-fast commit");
        assert_eq!(revs[0].len(), 40, "a full commit id: {}", revs[0]);

        // Three more crates are ShareX's copies from the same commit: GPUI Fast's macOS platform (#1908 popup panel level,
        // #1921 stale pointer replay during native file drags), its Windows platform (pointer leave tracking after a
        // popup; #268 is upstream in 0.1.24, and #266 in gpui-fast-wgpu is upstream in 0.1.24 too), and AccessKit's AT-SPI
        // layer, which GPUI Fast's Linux crate reaches through `accesskit_unix` (#1226: without it combo boxes and
        // submenus lose their expanded state and value on Linux). The lock may hold other versions of AccessKit's crate,
        // so only 0.21 is checked.
        for (name, version, issue) in [
            ("gpui-fast-macos", GPUI_VERSION, "#1908, #1921"),
            ("gpui-fast-windows", GPUI_VERSION, "popup pointer leave tracking"),
            ("accesskit_atspi_common", "0.21.2", "#1226"),
        ] {
            let line = version.rsplit_once('.').map_or(version, |(minor, _)| minor);
            let pkgs: Vec<String> = packages(name).into_iter().filter(|pkg| pkg.contains(&format!("version = \"{line}."))).collect();
            assert_eq!(pkgs.len(), 1, "{name} {line}: one copy expected in Cargo.lock, found {}", pkgs.len());
            let pkg = &pkgs[0];
            assert!(pkg.contains(&format!("version = \"{version}+sharex.")), "{name} lost ShareX's patch ({issue}); check Cargo.toml [patch.crates-io]:\n{pkg}");
            assert!(
                pkg.contains(&format!("source = \"git+https://github.com/ShareX/gpui-fast?rev={0}#{0}\"", revs[0])),
                "{name} comes from the same ShareX/gpui-fast commit as gpui-fast:\n{pkg}"
            );
        }
    }

    #[test]
    fn the_gpui_kit_crates_are_sharexs_copy_at_one_commit() {
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap().replace('\r', "");
        let mut sources = Vec::new();
        for name in ["gpui-kit", "gpui-component", "gpui-base", "gpui-component-macros", "gpui-kit-assets"] {
            let pkgs: Vec<&str> = lock
                .split("\n[[package]]\n")
                .filter(|pkg| pkg.lines().any(|l| l == format!("name = \"{name}\"")))
                .collect();
            assert_eq!(pkgs.len(), 1, "{name}: one copy expected in Cargo.lock, found {}", pkgs.len());
            assert!(
                pkgs[0].contains(&format!("version = \"{GPUI_KIT_VERSION}\"\n")),
                "{name}: update GPUI_KIT_VERSION:\n{}",
                pkgs[0]
            );
            let source = pkgs[0].lines().find(|l| l.starts_with("source = ")).unwrap_or_default();
            assert!(
                source.starts_with("source = \"git+https://github.com/ShareX/gpui-kit?rev="),
                "{name} lost the pinned ShareX/gpui-kit git rev (#1653, #1672); check Cargo.toml [patch.crates-io]:\n{}",
                pkgs[0]
            );
            sources.push(source.to_string());
        }
        assert!(sources.windows(2).all(|pair| pair[0] == pair[1]), "the five crates come from one commit: {sources:?}");
    }
}
