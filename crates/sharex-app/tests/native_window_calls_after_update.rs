//! A native call that shows, hides, moves or activates a window makes Windows send that window messages GPUI handles at
//! once, and those update the app. Made inside an app update (a job, an event handler, an `open_window` builder) they
//! fail with "RefCell already borrowed": GPUI drops the frame, the key state, the new size or the move, and a move
//! onto another monitor aborts ShareX (#416, #1039). So the app and its UI crate make those calls only in the helpers
//! below, which wait for the update to finish (or provably send nothing GPUI acts on), and everything else goes
//! through them (`platform::set_window_visible`, `platform::show_window`, `sys::show_later`, `sys::place_popup`,
//! `native::set_window_rect`).

use std::path::{Path, PathBuf};

/// Where the calls may be made: the file (relative to `crates/`), the function, and why that is safe.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("sharex-app/src/sys/windows.rs", "show_later", "runs in a task after the update"),
    ("sharex-app/src/sys/windows.rs", "place_popup", "runs in a task after the update"),
    ("sharex-app/src/sys/windows.rs", "show_popup_at", "called from tasks, outside updates"),
    ("sharex-app/src/sys/windows.rs", "set_foreground", "called from tasks, outside updates"),
    ("sharex-app/src/platform.rs", "hide_window_now", "SetWindowPos hide of a window that is going: no size or move"),
    ("sharex-ui/src/sys/native.rs", "set_topmost", "z-order only (no move, size or activation)"),
    ("sharex-ui/src/sys/native.rs", "attach", "z-order only (no move, size or activation)"),
    ("sharex-ui/src/sys/native.rs", "set_window_rect", "runs in a task after the update"),
    ("sharex-ui/src/sys/native.rs", "set_normal_window_rect", "runs in a task after the update"),
    ("sharex-ui/src/sys/native.rs", "force_foreground", "runs in a task on the foreground executor, outside the update"),
    ("sharex-ui/src/sys/native.rs", "hide_from_taskbar", "only if the taskbar can't remove the button (ITaskbarList)"),
];

const CALLS: &[&str] = &["ShowWindow(", "ShowWindowAsync(", "SetWindowPos(", "SetForegroundWindow(", "SetActiveWindow(", "BringWindowToTop("];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The code of a file with its test modules blank, each line where it was. `#[cfg(test)]` on a single item, or on a
/// module in a file of its own, leaves the code as it is, and so does code after a test module.
fn without_tests(source: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(source.len()), source);
    while let Some(at) = rest.find("#[cfg(test)]") {
        let after = at + "#[cfg(test)]".len();
        let item = rest[after..].trim_start();
        let inline = item.starts_with("mod ") && item.find(['{', ';']).is_some_and(|i| item[i..].starts_with('{'));
        // rustfmt ends the module with a brace at the start of a line.
        let end = if inline { rest[after..].find("\n}").map_or(rest.len(), |i| after + i + 2) } else { after };
        out.push_str(&rest[..at]);
        out.extend(rest[at..end].chars().filter(|&c| c == '\n' || c == '\r'));
        rest = &rest[end..];
    }
    out + rest
}

/// The name of the function the text at `at` is in: the last `fn ` before it.
fn enclosing_fn(code: &str, at: usize) -> &str {
    let Some(start) = code[..at].rfind("fn ").map(|i| i + 3) else { return "" };
    let rest = &code[start..];
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn native_show_move_and_activate_calls_wait_for_the_app_update() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for krate in ["sharex-app", "sharex-ui"] {
        rust_files(&crates.join(krate).join("src"), &mut files);
    }
    assert!(files.len() > 50, "found only {} source files under {}", files.len(), crates.display());
    let mut found = Vec::new();
    let mut used = vec![false; ALLOWED.len()];
    for file in files {
        let rel = file.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&file).unwrap();
        let code = without_tests(&source);
        let code = code.as_str();
        for call in CALLS {
            for (at, _) in code.match_indices(call) {
                // Part of a longer name (`IsWindowVisible(` never matches; `MyShowWindow(` would).
                if code[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let line_start = code[..at].rfind('\n').map_or(0, |i| i + 1);
                if code[line_start..at].trim_start().starts_with("//") {
                    continue;
                }
                let function = enclosing_fn(code, at);
                match ALLOWED.iter().position(|(f, name, _)| *f == rel && *name == function) {
                    Some(i) => used[i] = true,
                    None => found.push(format!("{rel}: `{call}` in `fn {function}`")),
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "native window calls outside the helpers that wait for the app update; use platform::set_window_visible, \
         platform::show_window, sys::show_later or sys::place_popup:\n{}",
        found.join("\n")
    );
    let stale: Vec<_> = ALLOWED.iter().zip(&used).filter(|(_, u)| !**u).map(|((f, n, _), _)| format!("{f} {n}")).collect();
    assert!(stale.is_empty(), "allowed places that no longer make such a call: {stale:?}");
}
