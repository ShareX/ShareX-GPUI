//! Command-line destination instance, routing, migration, and upload commands
//! (`ShareX/ShareX#8868`, `R008 §3.10`, ported from `XerahS.CLI/Commands/RouteCommand.cs`).
//!
//! Usage:
//!
//! ```text
//!   sharex instance list
//!   sharex instance add <uploader> <name>
//!   sharex instance duplicate <source> [new-name]
//!   sharex instance rename <source> <new-name>
//!   sharex instance remove <instance> [--replace-with <other>]
//!   sharex route list
//!   sharex route set <extension|file-type> <uploader|instance>
//!   sharex route remove <extension|file-type>
//!   sharex route explain [--as-file] <file>
//!   sharex route migrate [--apply | --repair-hotkeys]
//!   sharex upload [--as-file] [--explain] [--instance <name-or-id> | --uploader <target>] <file>
//! ```

use sharex_core::AppPaths;
use sharex_core::settings::{self, ApplicationConfig, HotkeysConfig};
use sharex_uploaders::instances;
use sharex_uploaders::oauth::secrets::{PlatformSecretStore, SecretStore};
use sharex_uploaders::routes::{self, RouteOutcome, RouteStore, RouteTarget};
use sharex_uploaders::{DataKind, Job, NoInteraction, UploaderService, UploadersConfig};
use std::path::Path;
use std::sync::Arc;

/// Where the verb is: the first argument that isn't a switch, `/portable`, `/p`, `/sandbox` and `/silent` being the
/// switches written with a slash that the start accepts.
pub(crate) fn verb_index(args: &[String]) -> Option<usize> {
    args.iter().position(|a| !a.starts_with('-') && !crate::is_leading_start_option(a))
}

/// Checks if the command line invokes `instance`, `route`, or `upload`; if so, runs it and returns `Some(exit_code)`.
pub fn try_run(args: &[String]) -> Option<i32> {
    let sub_idx = verb_index(args)?;
    let cmd = args[sub_idx].as_str();
    if cmd != "route" && cmd != "upload" && cmd != "instance" {
        return None;
    }
    // The parameter of a switch is not a verb: `sharex -task upload a.png` starts the task named `upload`, as the
    // check for arguments sent to a running ShareX (`validate_forwarded`) already reads it.
    let parsed = sharex_app::StartOptions::parse(args.to_vec());
    if parsed.commands.iter().any(|c| c.is_command && c.parameter.as_deref() == Some(cmd)) {
        return None;
    }

    // No window here, so the startup errors the app shows in message boxes go to stderr.
    let startup = AppPaths::detect_startup(args);
    for error in &startup.errors {
        eprintln!("{}: {}", error.caption(), error.message());
    }
    let paths = startup.paths;
    // As the app does, or a token refreshed here would be saved outside the secret store.
    sharex_uploaders::legacy_secrets::set_up_secret_store(&paths);
    let backup = paths.backup_folder();
    let app_config: ApplicationConfig = settings::load(&paths.application_config_file(), Some(&backup));
    let custom_dir = app_config.custom_uploaders_config_path.as_deref().unwrap_or("");
    let uploaders_path = paths.uploaders_config_file_for(&app_config);
    let mut uploaders = UploadersConfig::load(&uploaders_path, Some(&backup));
    // As the app does, so custom uploaders saved with the old syntax run the same way.
    uploaders.backward_compatibility();
    let routes_store = RouteStore::load(paths.file_type_routes_file(custom_dir), paths.sandbox);
    let secret_store = PlatformSecretStore::for_personal_folder(&paths.personal_folder);
    let rest = &args[sub_idx + 1..];
    if !paths.sandbox {
        secret_store.migrate_fallback();
    }
    // Credentials an earlier build wrote into FileTypeRoutes.json move to the secret store (R008 §3.9). Not in sandbox
    // mode, which keeps everything in its own folder, as the app does.
    if !paths.sandbox
        && routes_store.snapshot().instances.iter().any(|i| instances::has_inline_secrets(&i.settings))
        && let Err(e) = routes_store.update(|t| t.seal_inline_secrets(&secret_store))
    {
        eprintln!("Warning: {e}");
    }

    let code = match cmd {
        "instance" => run_instance(rest, &uploaders, &routes_store, &secret_store),
        "route" => run_route(rest, &paths, &app_config, &uploaders, &routes_store, &secret_store),
        "upload" => run_upload(rest, &paths, &app_config, &uploaders, &routes_store, &secret_store),
        _ => unreachable!(),
    };
    Some(code)
}

fn data_kind_for(path: &Path, app_config: &ApplicationConfig, as_file: bool) -> DataKind {
    if as_file {
        return DataKind::File;
    }
    sharex_app::upload_jobs::find_data_type(path, &app_config.default_task_settings)
}

fn run_instance(args: &[String], uploaders: &UploadersConfig, store: &RouteStore, secrets: &PlatformSecretStore) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        print_instance_usage();
        return 1;
    };
    match sub {
        "list" => {
            let table = store.snapshot();
            if table.instances.is_empty() {
                println!("No destination instances configured. Seed them from legacy settings with: sharex route migrate --apply");
                return 0;
            }
            for inst in &table.instances {
                let accepts: Vec<&str> = inst.accepts.iter().map(|a| a.display_name()).collect();
                println!("{}  [{}]  id={}  accepts={}", inst.name, inst.uploader, inst.id, accepts.join(", "));
            }
            0
        }
        "add" => {
            if args.len() < 3 {
                eprintln!("Usage: sharex instance add <uploader> <name>");
                return 1;
            }
            let uploader_raw = &args[1];
            let uploader_id = if uploader_raw.eq_ignore_ascii_case("CustomUploader") {
                "CustomUploader".to_string()
            } else if let Some(svc) = UploaderService::from_identifier(uploader_raw) {
                svc.identifier().to_string()
            } else {
                eprintln!("Unknown uploader type '{uploader_raw}'.");
                return 1;
            };
            let name = args[2..].join(" ");
            match store.update(|t| t.add_instance_from_config(&name, &uploader_id, uploaders, None, Some(secrets))) {
                Ok(inst) => {
                    println!("Added instance '{}' [{}] ({})", inst.name, inst.uploader, inst.id);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "duplicate" => {
            if args.len() < 2 {
                eprintln!("Usage: sharex instance duplicate <source> [new-name]");
                return 1;
            }
            let src = &args[1];
            let new_name = (args.len() >= 3).then(|| args[2..].join(" "));
            match store.update(|t| t.duplicate_instance(src, new_name.as_deref(), Some(secrets))) {
                Ok(inst) => {
                    println!("Duplicated as '{}' [{}] ({})", inst.name, inst.uploader, inst.id);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "rename" => {
            if args.len() < 3 {
                eprintln!("Usage: sharex instance rename <source> <new-name>");
                return 1;
            }
            let src = &args[1];
            let new_name = args[2..].join(" ");
            match store.update(|t| t.rename_instance(src, &new_name)) {
                Ok(()) => {
                    println!("Renamed '{src}' -> '{new_name}'.");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "remove" | "rm" => {
            if args.len() < 2 {
                eprintln!("Usage: sharex instance remove <instance> [--replace-with <other>]");
                return 1;
            }
            let target = &args[1];
            // Nothing is removed when it is not clear what was asked: `remove My FTP`, without the quotes, would remove
            // the instance named `My`.
            let replacement = match &args[2..] {
                [] => None,
                [option, other] if option == "--replace-with" => Some(other.clone()),
                _ => {
                    eprintln!("Usage: sharex instance remove <instance> [--replace-with <other>]");
                    return 1;
                }
            };
            match store.update(|t| t.remove_instance(target, replacement.as_deref(), Some(secrets))) {
                Ok(()) => {
                    println!("Removed instance '{target}'.");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        _ => {
            print_instance_usage();
            1
        }
    }
}

fn run_route(
    args: &[String],
    paths: &AppPaths,
    app_config: &ApplicationConfig,
    uploaders: &UploadersConfig,
    store: &RouteStore,
    secret_store: &PlatformSecretStore,
) -> i32 {
    let Some(sub) = args.first().map(String::as_str) else {
        print_route_usage();
        return 1;
    };
    match sub {
        "list" => {
            let table = store.snapshot();
            if table.file_type_overrides.is_empty() && table.routes.is_empty() {
                println!("No file type routes. Add one with: sharex route set <extension|file-type> <uploader|instance>");
                return 0;
            }
            if !table.file_type_overrides.is_empty() {
                println!("Extension overrides:");
                for r in &table.file_type_overrides {
                    let target_desc = match RouteTarget::resolve_with_table(&r.target, uploaders, &table) {
                        Ok(t) => format!("{} ({})", t.describe(), t.canonical_target()),
                        Err(_) => format!("(missing target '{}')", r.target),
                    };
                    println!("  .{:<10} -> {target_desc}", r.extension);
                }
            }
            if !table.routes.is_empty() {
                println!("File type routes:");
                for r in &table.routes {
                    let ft_name = table.file_type_name(&r.file_type);
                    let inst_desc = match table.instance_by_id(&r.instance_id) {
                        Some(inst) => format!("{} [{}] ({})", inst.name, inst.uploader, inst.id),
                        None => format!("(missing instance {})", r.instance_id),
                    };
                    println!("  {:<12} -> {inst_desc}", ft_name);
                }
            }
            0
        }
        "set" => {
            if args.len() < 3 {
                eprintln!("Usage: sharex route set <extension|file-type> <uploader|instance>");
                return 1;
            }
            let key_arg = &args[1];
            let target_arg = args[2..].join(" ");
            let table = store.snapshot();

            // Check if `key_arg` names a premade or custom file type (#8868 route) first.
            if let Some(ft_ref) = table.resolve_file_type(key_arg) {
                let ft_name = table.file_type_name(&ft_ref);
                return match store.update(|t| t.set_destination_route(ft_ref, &target_arg)) {
                    Ok(()) => {
                        println!("{ft_name} -> {target_arg}");
                        0
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        1
                    }
                };
            }

            // Otherwise treat as a direct extension override (XerahS style, e.g. `md` or `tar.gz`).
            let target = match RouteTarget::resolve_with_table(&target_arg, uploaders, &table) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            };
            match store.set_route(key_arg, &target) {
                Ok(ext) => {
                    println!(".{ext} -> {} ({})", target.describe(), target.canonical_target());
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "remove" | "rm" => {
            if args.len() < 2 {
                eprintln!("Usage: sharex route remove <extension|file-type>");
                return 1;
            }
            let table = store.snapshot();
            if let Some(ft_ref) = table.resolve_file_type(&args[1]) {
                let name = table.file_type_name(&ft_ref);
                return match store.update(|t| t.remove_destination_route(&ft_ref)) {
                    Ok(true) => {
                        println!("Removed the route for '{name}'.");
                        0
                    }
                    Ok(false) => {
                        println!("No route for '{name}'.");
                        1
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        1
                    }
                };
            }
            let ext_display = args[1].trim().trim_start_matches('.');
            match store.remove_route(&args[1]) {
                Ok(true) => {
                    println!("Removed the route for .{ext_display}.");
                    0
                }
                Ok(false) => {
                    println!("No route for .{ext_display}.");
                    1
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "explain" => {
            let mut as_file = false;
            let mut file = None;
            for arg in &args[1..] {
                if arg == "--as-file" {
                    as_file = true;
                } else if !arg.starts_with('-') && file.is_none() {
                    file = Some(arg.as_str());
                }
            }
            let Some(file) = file else {
                eprintln!("Usage: sharex route explain [--as-file] <file>");
                return 1;
            };
            explain_file(file, as_file, None, app_config, uploaders, store)
        }
        "migrate" => {
            let apply = args.iter().any(|a| a == "--apply");
            let repair = args.iter().any(|a| a == "--repair-hotkeys");
            let backup = paths.backup_folder();
            let hotkeys_path = paths.hotkeys_config_file(app_config.custom_hotkeys_config_path.as_deref().unwrap_or(""));
            if (apply || repair) && paths.sandbox {
                eprintln!("Sandbox mode does not save settings, so nothing was written.");
                return 1;
            }
            // Writes need the file as it is now; an unreadable one is an error, never replaced by defaults.
            let mut hotkeys: HotkeysConfig = if apply || repair {
                match instances::read_hotkeys_strict(&hotkeys_path) {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                }
            } else {
                settings::load(&hotkeys_path, Some(&backup))
            };
            if repair {
                // A table migrated before hotkey overrides were written: run the migration like the preview (no
                // secrets stored) and put its overrides on the existing instances.
                let migrated = instances::migrate_from_legacy_with_secrets(app_config, &hotkeys, uploaders, None);
                return match instances::repair_hotkeys_file(paths.sandbox, &hotkeys_path, Some(&backup), &mut hotkeys, &migrated, &store.snapshot()) {
                    Ok(out) => {
                        for line in &out.unmatched {
                            println!("{line}");
                        }
                        println!("Repaired the route overrides of {} hotkey(s) in {}.", out.changed, hotkeys_path.display());
                        0
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        1
                    }
                };
            }
            if apply && let Err(e) = instances::check_table_is_unmigrated(&store.snapshot()) {
                eprintln!("{e} If an earlier migration left your hotkeys without their destinations, run `sharex route migrate --repair-hotkeys`.");
                return 1;
            }
            // A dry run stores nothing: only --apply moves credentials into the secret store.
            let migrated = instances::migrate_from_legacy_with_secrets(app_config, &hotkeys, uploaders, apply.then_some(secret_store as &dyn SecretStore));
            print!("{}", migrated.report.format_summary());
            if apply {
                match instances::apply_migration(store, paths.sandbox, &hotkeys_path, Some(&backup), &mut hotkeys, &migrated, secret_store) {
                    Ok(changed) => {
                        println!(
                            "Wrote migrated instances and routes to {} and the route overrides of {changed} hotkey(s) to {} (UploadersConfig.json unchanged).",
                            store.path().display(),
                            hotkeys_path.display()
                        );
                        0
                    }
                    Err(e) => {
                        eprintln!("Failed to apply the migration, nothing was changed. {e}");
                        1
                    }
                }
            } else {
                println!("Dry run only. Pass --apply to write FileTypeRoutes.json and the hotkeys' route overrides (UploadersConfig.json is never modified).");
                0
            }
        }
        _ => {
            print_route_usage();
            1
        }
    }
}

fn run_upload(args: &[String], paths: &AppPaths, app_config: &ApplicationConfig, uploaders: &UploadersConfig, store: &RouteStore, secrets: &PlatformSecretStore) -> i32 {
    let mut as_file = false;
    let mut explain = false;
    let mut uploader_arg: Option<String> = None;
    let mut file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--as-file" => as_file = true,
            "--explain" => explain = true,
            "--uploader" | "--instance" => {
                if i + 1 < args.len() {
                    i += 1;
                    uploader_arg = Some(args[i].clone());
                } else {
                    eprintln!("{} requires an uploader or instance name/ID.", args[i]);
                    return 1;
                }
            }
            // Nothing is uploaded when it is not clear what was asked: a mistyped `--explain` would send the file.
            a if a.starts_with('-') => {
                eprintln!("Unknown option '{a}'.\nUsage: {UPLOAD_USAGE}");
                return 1;
            }
            a if file.is_some() => {
                eprintln!("Only one file can be uploaded at a time ('{a}').\nUsage: {UPLOAD_USAGE}");
                return 1;
            }
            a => file = Some(a.to_string()),
        }
        i += 1;
    }

    let Some(file_str) = file else {
        eprintln!("Usage: {UPLOAD_USAGE}");
        return 1;
    };

    let table = store.snapshot();
    let explicit = match uploader_arg {
        Some(ref q) => match RouteTarget::resolve_with_table(q, uploaders, &table) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        },
        None => None,
    };

    if explain {
        return explain_file(&file_str, as_file, explicit.as_ref(), app_config, uploaders, store);
    }

    // This command uploads on its own, without a task, so it asks `IsUploadAllowed` itself, before reading the file.
    if let Some(message) = sharex_app::upload::disabled_upload_message(app_config.disable_upload) {
        eprintln!("{message}");
        return 1;
    }

    let path = Path::new(&file_str);
    // Sent as it is read, so a large file is never loaded whole.
    let data = match sharex_uploaders::UploadData::from_file(path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Cannot read '{}': {e}", path.display());
            return 1;
        }
    };
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file_str.clone());
    let destinations = sharex_app::upload::destinations(&app_config.default_task_settings);
    let filters = &app_config.default_task_settings.upload().uploader_filters;
    let task_overrides = &app_config.default_task_settings.route_overrides;
    let kind = data_kind_for(path, app_config, as_file);
    let job = Job { proxy: sharex_app::upload::job_proxy(app_config), known_hosts: paths.sftp_known_hosts_file(), ..Job::default() };
    let interaction: Arc<dyn sharex_uploaders::Interaction> = Arc::new(NoInteraction);
    // The text uploaders take the task's text format (`TaskReferenceHelper.TextFormat`), here the default task's.
    let uploaders = &UploadersConfig { task_text_format: app_config.default_task_settings.advanced().text_format, ..uploaders.clone() };

    let result = routes::upload_with_routes_for_task_with_secrets(
        &job,
        uploaders,
        &destinations,
        &table,
        Some(secrets),
        task_overrides,
        filters,
        explicit.as_ref(),
        kind,
        data,
        &file_name,
        &interaction,
    );
    if let Some(refreshed) = &result.refreshed_oauth {
        store_refreshed_oauth(paths, app_config, refreshed);
    }
    if !result.errors.is_empty() {
        if !result.error_title.is_empty() {
            eprintln!("{}\n", result.error_title);
        }
        eprintln!("{}", result.errors_text());
        return 1;
    }
    let out = result.best_url();
    if !out.is_empty() {
        println!("{out}");
    }
    0
}

/// Saves a token a built-in uploader refreshed (#1799): the settings are read again, so whatever changed on disk
/// during the upload stays, and the token goes in only while the account still holds the one the upload started from.
///
/// The file is locked while it is read and written, so that the app cannot write it in between, and what the app wrote
/// in the meantime is merged in: the file never ends up pointing at a secret store entry that is gone (#1817).
fn store_refreshed_oauth(paths: &AppPaths, app_config: &ApplicationConfig, refreshed: &sharex_uploaders::oauth::RefreshedOAuth) {
    if paths.sandbox {
        return;
    }
    let backup = paths.backup_folder();
    let path = paths.uploaders_config_file_for(app_config);
    let saved = sharex_uploaders::edit_uploaders_config(&path, Some(&backup), |current, report| {
        // Settings that came from a backup or the defaults are not written over a file that could not be read.
        report.unreadable.is_none() && refreshed.store_into(current)
    });
    if let Err(e) = saved {
        eprintln!("Warning: saving the refreshed sign-in failed: {e:#}");
    }
}

fn explain_file(
    file: &str,
    as_file: bool,
    explicit: Option<&RouteTarget>,
    app_config: &ApplicationConfig,
    uploaders: &UploadersConfig,
    store: &RouteStore,
) -> i32 {
    let path = Path::new(file);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.to_string());
    let destinations = sharex_app::upload::destinations(&app_config.default_task_settings);
    let table = store.snapshot();
    let filters = &app_config.default_task_settings.upload().uploader_filters;
    let task_overrides = &app_config.default_task_settings.route_overrides;
    let kind = data_kind_for(path, app_config, as_file);

    match routes::resolve_upload_route_for_task(uploaders, &destinations, &table, task_overrides, filters, explicit, kind, &name) {
        RouteOutcome::Resolved(res) => {
            println!("{name} -> {} ({})", res.target.describe(), res.target.canonical_target());
            println!("Rule: {}", res.rule_description);
            0
        }
        RouteOutcome::BrokenRoute { extension, missing_target } => {
            println!("{name} -> broken route (missing target '{missing_target}')");
            println!("Rule: route for '{extension}' points to a missing or removed uploader (upload will stop rather than redirect).");
            1
        }
    }
}

const INSTANCE_USAGE_LINES: &[&str] = &[
    "  sharex instance list",
    "  sharex instance add <uploader> <name>",
    "  sharex instance duplicate <source> [new-name]",
    "  sharex instance rename <source> <new-name>",
    "  sharex instance remove <instance> [--replace-with <other>]",
];

const ROUTE_USAGE_LINES: &[&str] = &[
    "  sharex route list",
    "  sharex route set <extension|file-type> <uploader|instance>",
    "  sharex route remove <extension|file-type>",
    "  sharex route explain [--as-file] <file>",
    "  sharex route migrate [--apply | --repair-hotkeys]",
];

const UPLOAD_USAGE: &str = "sharex upload [--as-file] [--explain] [--instance <name-or-id> | --uploader <target>] <file>";

pub(crate) fn usage_text() -> String {
    let mut out = String::new();
    for line in INSTANCE_USAGE_LINES.iter().chain(ROUTE_USAGE_LINES.iter()) {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("  ");
    out.push_str(UPLOAD_USAGE);
    out
}

fn print_instance_usage() {
    eprintln!("Usage:");
    for line in INSTANCE_USAGE_LINES {
        eprintln!("{line}");
    }
}

fn print_route_usage() {
    eprintln!("Usage:");
    for line in ROUTE_USAGE_LINES {
        eprintln!("{line}");
    }
}
