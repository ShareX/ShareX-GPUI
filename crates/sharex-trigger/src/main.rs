//! Minimal hotkey trigger binary (`sharex-trigger`, R003 §5.3): forwards hotkey jobs or files to an already-running
//! ShareX instance over `sharex-ipc` without pulling in GPUI, UI crates, async runtimes, or HTTP stacks.

use std::path::Path;

const USAGE: &str = "\
ShareX trigger client: send a capture job, task, or file to a running ShareX instance.

Usage:
  sharex-trigger [-portable|-p] [-sandbox] <region|-Job|-task NAME|-workflow NAME|FILE...>

Options:
  -portable, -p      Target a portable ShareX instance beside the executable
  -sandbox           Target a sandboxed ShareX instance
  region, --region   Shorthand for -RectangleRegion
  -h, --help         Print this help and exit
  -V, --version      Print the version and exit";

#[derive(Clone, Debug, PartialEq, Eq)]
enum TriggerCommand {
    Help,
    Version,
    MissingAction,
    Run { forwarded: Vec<String> },
}

fn is_task_or_workflow_flag(arg: &str) -> bool {
    let name = arg.trim_start_matches(['-', '/']);
    name.len() < arg.len() && (name.eq_ignore_ascii_case("task") || name.eq_ignore_ascii_case("workflow"))
}

fn parse_trigger_args(raw: &[String]) -> TriggerCommand {
    let cwd = std::env::current_dir().unwrap_or_default();
    parse_trigger_args_in(raw, &cwd)
}

fn parse_trigger_args_in(raw: &[String], cwd: &Path) -> TriggerCommand {
    let stripped = sharex_ipc::strip_location_flags(raw);
    if stripped.is_empty() {
        return TriggerCommand::MissingAction;
    }

    let mut saw_version = false;
    let mut name_follows = false;
    let mut normalized = Vec::with_capacity(stripped.len());
    for arg in stripped {
        let is_name = std::mem::take(&mut name_follows);
        if is_task_or_workflow_flag(&arg) {
            name_follows = true;
        }
        if !is_name {
            if matches!(arg.as_str(), "-h" | "--help" | "-help" | "-?" | "/?" | "/h" | "/help") {
                return TriggerCommand::Help;
            }
            if matches!(arg.as_str(), "-V" | "--version" | "-version" | "/version") {
                saw_version = true;
            }
        }
        if !is_name && (arg == "region" || arg == "--region") {
            normalized.push("-RectangleRegion".to_string());
        } else {
            normalized.push(arg);
        }
    }
    if saw_version {
        return TriggerCommand::Version;
    }

    TriggerCommand::Run {
        forwarded: sharex_ipc::absolutize_paths(&normalized, cwd),
    }
}

fn main() {
    // First, before anything loads a DLL: on Windows only System32 and the executable's folder are searched.
    sharex_core::sys::restrict_dll_search_path();
    // `std::env::args` panics on an argument that is not Unicode.
    let raw_args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let code = match parse_trigger_args(&raw_args) {
        TriggerCommand::Help => {
            println!("{USAGE}");
            0
        }
        TriggerCommand::Version => {
            println!("sharex-trigger {}", env!("CARGO_PKG_VERSION"));
            0
        }
        TriggerCommand::MissingAction => {
            eprintln!("sharex-trigger: no job or action specified\n\n{USAGE}");
            2
        }
        TriggerCommand::Run { forwarded } => {
            let paths = sharex_core::AppPaths::detect(&raw_args);
            match sharex_ipc::location_for(&paths.personal_folder, paths.sandbox) {
                Ok(loc) => match sharex_ipc::send(&loc, &forwarded) {
                    Ok(()) => 0,
                    Err(sharex_ipc::SendError::NotRunning(msg)) => {
                        eprintln!("sharex-trigger: {msg}");
                        3
                    }
                    Err(sharex_ipc::SendError::PermissionDenied(msg)) | Err(sharex_ipc::SendError::Failed(msg)) => {
                        eprintln!("sharex-trigger: {msg}");
                        1
                    }
                },
                Err(e) => {
                    eprintln!("sharex-trigger: single instance channel unavailable: {e}");
                    1
                }
            }
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn help_and_version_and_empty_args_are_handled() {
        let cwd = Path::new("/tmp");
        assert_eq!(parse_trigger_args_in(&args(&["--help"]), cwd), TriggerCommand::Help);
        assert_eq!(parse_trigger_args_in(&args(&["-portable", "-h"]), cwd), TriggerCommand::Help);
        assert_eq!(parse_trigger_args_in(&args(&["-RectangleRegion", "--help"]), cwd), TriggerCommand::Help);
        assert_eq!(parse_trigger_args_in(&args(&["-RectangleRegion", "-V", "--help"]), cwd), TriggerCommand::Help);
        assert_eq!(parse_trigger_args_in(&args(&["--version"]), cwd), TriggerCommand::Version);
        assert_eq!(parse_trigger_args_in(&args(&["-sandbox", "-V"]), cwd), TriggerCommand::Version);
        assert_eq!(parse_trigger_args_in(&args(&["-RectangleRegion", "--version"]), cwd), TriggerCommand::Version);
        assert_eq!(parse_trigger_args_in(&[], cwd), TriggerCommand::MissingAction);
        assert_eq!(parse_trigger_args_in(&args(&["-portable"]), cwd), TriggerCommand::MissingAction);
        assert_eq!(parse_trigger_args_in(&args(&["-p", "-sandbox"]), cwd), TriggerCommand::MissingAction);
    }

    #[test]
    fn region_aliases_location_stripping_task_names_and_relative_paths_work() {
        let dir = std::env::temp_dir().join(format!("sharex-trigger-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shot = dir.join("shot.png");
        std::fs::write(&shot, b"x").unwrap();

        assert_eq!(
            parse_trigger_args_in(&args(&["region"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-RectangleRegion"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["--region"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-RectangleRegion"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["-portable", "-RectangleRegion"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-RectangleRegion"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["-task", "MyTask"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-task", "MyTask"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["-task", "region"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-task", "region"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["-task", "--help"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-task", "--help"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["-workflow", "--version"]), &dir),
            TriggerCommand::Run { forwarded: args(&["-workflow", "--version"]) }
        );
        assert_eq!(
            parse_trigger_args_in(&args(&["shot.png"]), &dir),
            TriggerCommand::Run {
                forwarded: vec![PathBuf::from(&shot).to_string_lossy().into_owned()]
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
