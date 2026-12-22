//! The name of a process (`%pn`) from `/proc`.
//!
//! .NET's `Process.ProcessName` is the executable's file name, so the order is: the file name of the `/proc/<pid>/exe`
//! link (`comm` is cut to 15 characters), then the first `cmdline` argument, then `comm`. A sandbox launcher
//! (`bwrap`, which Flatpak starts the app under) names no app, so its command after `--` is used instead.
//! An AppImage's `exe` is the binary inside its mount, which carries the app's own name.

use std::path::Path;

/// The process name for `pid` read from `/proc`; empty when the process is gone or unreadable.
pub fn process_name(pid: u32) -> String {
    name_in(Path::new("/proc"), pid)
}

fn name_in(proc_root: &Path, pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let dir = proc_root.join(pid.to_string());
    let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
    let args: Vec<String> = cmdline.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let exe = std::fs::read_link(dir.join("exe")).ok().and_then(|p| base(&p.to_string_lossy().replace(" (deleted)", "")));
    let name = exe
        .or_else(|| args.first().and_then(|a| base(a)))
        .or_else(|| std::fs::read_to_string(dir.join("comm")).ok().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()))
        .unwrap_or_default();
    if matches!(name.as_str(), "bwrap" | "bubblewrap") {
        if let Some(app) = sandboxed_command(&args) {
            return app;
        }
    }
    name
}

/// The file name of a path or command (`/app/bin/firefox` gives `firefox`).
fn base(path: &str) -> Option<String> {
    path.rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string)
}

/// The program `bwrap` runs: the first argument after `--`.
fn sandboxed_command(args: &[String]) -> Option<String> {
    let at = args.iter().position(|a| a == "--")?;
    base(args.get(at + 1)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_this_process_by_its_executable() {
        let exe = std::env::current_exe().unwrap();
        let name = process_name(std::process::id());
        assert_eq!(name, exe.file_name().unwrap().to_string_lossy());
        // `comm` would have been cut to 15 characters; the executable's name is not.
        assert!(!name.is_empty());
    }

    #[test]
    fn unknown_pid_is_empty() {
        assert_eq!(process_name(0), "");
        assert_eq!(process_name(u32::MAX), "");
    }

    #[test]
    fn falls_back_to_cmdline_then_comm_and_unwraps_bwrap() {
        let root = sharex_test_support::temp_path("pn");
        let mk = |pid: &str, cmdline: &[u8], comm: &str| {
            let d = root.join(pid);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("cmdline"), cmdline).unwrap();
            std::fs::write(d.join("comm"), comm).unwrap();
        };
        mk("11", b"/usr/lib/firefox/firefox\0--new-window\0", "firefox\n");
        mk("12", b"", "kworker/0:1\n");
        mk("13", b"bwrap\0--args\041\0--\0/app/bin/obs\0-x\0", "bwrap\n");
        assert_eq!(name_in(&root, 11), "firefox");
        assert_eq!(name_in(&root, 12), "kworker/0:1");
        // No `exe` link here, so cmdline's first argument is `bwrap` and its command after `--` is the app.
        assert_eq!(name_in(&root, 13), "obs");
    }
}
