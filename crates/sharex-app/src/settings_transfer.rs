//! Export, import and reset of the settings on the application state (`SettingManager.Export`, `Import` and
//! `ResetSettings`). The archive and file handling is `sharex_core::settings::transfer`; this puts the settings of
//! the running application in and out of it, with no window, so it is tested on its own.

use crate::state::AppState;
use sharex_core::settings::transfer::{self, ImportPackage, TransferError};
use sharex_core::settings::{self, ApplicationConfig, HotkeysConfig};
use sharex_uploaders::instance_secrets::instance_secret_key;
use sharex_uploaders::oauth::secrets::SecretStore;
use sharex_uploaders::{FileTypeRouteTable, UploadersConfig};
use std::path::{Path, PathBuf};

/// A backup read and checked completely, ready to apply.
pub struct PreparedImport {
    package: ImportPackage,
    application: Option<(ApplicationConfig, String)>,
    hotkeys: Option<(HotkeysConfig, String)>,
    uploaders: Option<(UploadersConfig, String)>,
    routes: Option<FileTypeRouteTable>,
}

impl PreparedImport {
    pub fn has_history(&self) -> bool {
        self.package.has_history
    }

    /// The destination instances of the backup, as they will be applied.
    pub fn routes(&self) -> Option<&FileTypeRouteTable> {
        self.routes.as_ref()
    }
}

/// What an import or reset did, for the message shown.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The folder the replaced files were copied to.
    pub backup: Option<PathBuf>,
    /// Destination instances whose credentials are not in this computer's secret store.
    pub needs_credentials: Vec<String>,
    /// The archive held `History.db`, which an import does not restore.
    pub history_skipped: bool,
    /// After a reset: destination instances without credentials of their own, which used the default account that
    /// was reset.
    pub default_account_instances: Vec<String>,
}

fn json_text(text: &str) -> &str {
    transfer::strip_bom(text)
}

/// A settings file of the backup read the way the app reads it from disk (`settings::parse_value`): the `null`s a
/// 22.5 file holds where the settings types refuse one are no reason to refuse the import.
fn read_settings<T>(
    name: &str,
    text: &str,
    parse: &mut dyn FnMut(serde_json::Value) -> anyhow::Result<T>,
) -> Result<T, TransferError> {
    let value: serde_json::Value = serde_json::from_str(json_text(text)).map_err(|e| invalid(name, e))?;
    settings::parse_value(value, parse).map_err(|e| invalid(name, format!("{e:#}")))
}

fn invalid(name: &str, e: impl std::fmt::Display) -> TransferError {
    TransferError::InvalidSettings { name: name.to_string(), reason: e.to_string() }
}

/// An instance's credentials live under one key that its own uploader and id make
/// (`instance_secrets::instance_secret_key`). A `SecretRef` in a file can be anything, so a backup could point an
/// instance at the entry of another instance and have that instance's credentials sent to a host of its choice.
/// Every instance is therefore pointed at its own key: it uses what is stored for it here, and fails with "missing
/// from the secure store" when there is nothing. (Clearing the reference would instead make it use the default
/// account.) Returns how many instances were pointed somewhere else.
pub fn pin_secret_refs(table: &mut FileTypeRouteTable) -> usize {
    let mut changed = 0;
    for instance in &mut table.instances {
        let own = instance_secret_key(&instance.uploader, &instance.id);
        if instance.secret_ref.as_deref().is_some_and(|r| r != own) {
            instance.secret_ref = Some(own);
            changed += 1;
        }
    }
    changed
}

/// Reads and checks the backup at `path`: the archive itself (see `transfer::read_package`) and the files only this
/// crate knows the shape of. Nothing is applied.
pub fn prepare_import(path: &Path) -> Result<PreparedImport, TransferError> {
    let package = transfer::read_package_from_path(path)?;
    let application = match &package.application {
        Some(t) => Some((read_settings(transfer::APPLICATION_CONFIG_NAME, t, &mut |v| Ok(serde_json::from_value(v)?))?, t.clone())),
        None => None,
    };
    let hotkeys = match &package.hotkeys {
        Some(t) => Some((read_settings(transfer::HOTKEYS_CONFIG_NAME, t, &mut |v| Ok(serde_json::from_value(v)?))?, t.clone())),
        None => None,
    };
    let uploaders = match &package.uploaders {
        // Read like the file it becomes: values legacy ShareX saved encrypted are decrypted or emptied, never kept.
        Some(t) => Some((
            read_settings(transfer::UPLOADERS_CONFIG_NAME, t, &mut |v| Ok(UploadersConfig::from_legacy_value(v)?))?,
            t.clone(),
        )),
        None => None,
    };
    let routes = match &package.routes {
        Some(t) => {
            let mut table: FileTypeRouteTable = serde_json::from_str(json_text(t)).map_err(|e| invalid(transfer::FILE_TYPE_ROUTES_NAME, e))?;
            let pinned = pin_secret_refs(&mut table);
            if pinned > 0 {
                log::warn!("import: {pinned} destination instance(s) pointed at a credentials entry that is not their own; pointed at their own");
            }
            Some(table)
        }
        None => None,
    };
    Ok(PreparedImport { package, application, hotkeys, uploaders, routes })
}

/// The settings files of the backup for the running settings (`SettingManager.Export`), as they are saved, read
/// from memory. The legacy `UploadersConfig.json` keeps its OAuth accounts as ShareX writes it. Destination
/// instances keep their credentials in the secret store, so `FileTypeRoutes.json` has none of them.
pub fn export_entries(state: &AppState) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let json = |e: serde_json::Error| std::io::Error::other(e.to_string());
    let mut entries = Vec::new();
    let mut config = state.config.clone();
    config.application_version = settings::SHAREX_VERSION.into();
    entries.push((transfer::APPLICATION_CONFIG_NAME.to_string(), serde_json::to_vec_pretty(&config).map_err(json)?));
    // As the file is saved: a value legacy ShareX stored encrypted stays encrypted unless the user changed it.
    let mut uploaders = state.uploaders.as_saved().map_err(json)?;
    uploaders.application_version = settings::SHAREX_VERSION.into();
    let bytes = {
        let _legacy = sharex_uploaders::oauth::legacy_file_guard();
        serde_json::to_vec_pretty(&uploaders).map_err(json)?
    };
    entries.push((transfer::UPLOADERS_CONFIG_NAME.to_string(), bytes));
    let mut hotkeys = state.hotkeys.clone();
    hotkeys.application_version = settings::SHAREX_VERSION.into();
    for h in &mut hotkeys.hotkeys {
        h.task_settings.cleanup();
    }
    entries.push((transfer::HOTKEYS_CONFIG_NAME.to_string(), serde_json::to_vec_pretty(&hotkeys).map_err(json)?));
    entries.push((transfer::FILE_TYPE_ROUTES_NAME.to_string(), serde_json::to_vec_pretty(&state.routes.snapshot()).map_err(json)?));
    Ok(entries)
}

/// Writes the backup to `path`: `entries` (from [`export_entries`], possibly none) and, with `history_db`, a
/// consistent copy of the history database made through SQLite (`sharex_history::snapshot`), not a raw read of a
/// file ShareX may be writing to. Does the file work, so it belongs on a background thread. No history yet is not an
/// error.
pub fn export_archive(path: &Path, mut entries: Vec<(String, Vec<u8>)>, history_db: Option<&Path>) -> Result<(), TransferError> {
    if let Some(db) = history_db.filter(|db| db.is_file()) {
        let copy = {
            let mut name = path.as_os_str().to_owned();
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            name.push(format!(".{}-{nanos:08x}.history", std::process::id()));
            PathBuf::from(name)
        };
        let result = sharex_history::snapshot(db, &copy)
            .map_err(|e| TransferError::Io(std::io::Error::other(format!("the history cannot be copied: {e}"))))
            .and_then(|()| Ok(std::fs::read(&copy)?));
        let _ = std::fs::remove_file(&copy);
        entries.push((transfer::HISTORY_NAME.to_string(), result?));
    }
    let borrowed: Vec<(&str, &[u8])> = entries.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    transfer::write_archive(path, &borrowed)
}

/// The names of the destination instances whose `SecretRef` points at nothing in `store`: an upload to them fails
/// with that said, rather than falling back to another account.
pub fn instances_missing_credentials(table: &FileTypeRouteTable, store: &dyn SecretStore) -> Vec<String> {
    table
        .instances
        .iter()
        .filter(|i| i.secret_ref.as_deref().is_some_and(|key| matches!(store.get(key), Ok(None))))
        .map(|i| i.name.clone())
        .collect()
}

/// The settings files as the running application reads and writes them: application, hotkeys, uploaders, routes.
fn current_files(state: &AppState) -> [PathBuf; 4] {
    let hotkeys = state.config.custom_hotkeys_config_path.as_deref().unwrap_or("");
    let uploaders = state.config.custom_uploaders_config_path.as_deref().unwrap_or("");
    [
        state.paths.application_config_file(),
        state.paths.hotkeys_config_file(hotkeys),
        state.paths.uploaders_config_file_for(&state.config),
        state.paths.file_type_routes_file(uploaders),
    ]
}

fn io_error(message: String) -> TransferError {
    TransferError::Io(std::io::Error::other(message))
}

/// `error`, then which settings could not be put back after it and the backup folder that has them.
fn with_not_restored(error: String, not_restored: &[String], backup: Option<&Path>) -> String {
    if not_restored.is_empty() {
        return error;
    }
    let folder = backup.map_or_else(String::new, |b| b.display().to_string());
    let note = sharex_l10n::tr(sharex_l10n::main::SettingManager_PreviousSettingsNotRestored).replace("{0}", &not_restored.join("; ")).replace("{1}", &folder);
    format!("{error}\n\n{note}")
}

/// The text of the imported `ApplicationConfig.json` with this computer's folders for the hotkeys and uploaders
/// files, which are machine specific like `PersonalPath.cfg` and not the backup's to set: the import writes those
/// files where this computer reads them, and a backup cannot name a folder to write into. The browser program
/// (`BrowserPath`) stays this computer's too: every link ShareX opens runs it, so a backup someone was tricked into
/// importing could otherwise name any program (`mshta.exe` and a URL of its choice), where C# imports it (#1283).
/// Every other field is as it was; the text is only rewritten when these differ.
fn keep_local_folders(config: &mut ApplicationConfig, text: &str, current: &ApplicationConfig) -> Result<String, TransferError> {
    if config.custom_hotkeys_config_path == current.custom_hotkeys_config_path
        && config.custom_uploaders_config_path == current.custom_uploaders_config_path
        && config.browser_path == current.browser_path
    {
        return Ok(text.to_string());
    }
    config.custom_hotkeys_config_path = current.custom_hotkeys_config_path.clone();
    config.custom_uploaders_config_path = current.custom_uploaders_config_path.clone();
    config.browser_path = current.browser_path.clone();
    let mut value: serde_json::Value = serde_json::from_str(json_text(text)).map_err(|e| invalid(transfer::APPLICATION_CONFIG_NAME, e))?;
    if let Some(map) = value.as_object_mut() {
        let path = |p: &Option<String>| p.clone().map_or(serde_json::Value::Null, serde_json::Value::String);
        map.insert("CustomHotkeysConfigPath".into(), path(&current.custom_hotkeys_config_path));
        map.insert("CustomUploadersConfigPath".into(), path(&current.custom_uploaders_config_path));
        map.insert("BrowserPath".into(), path(&current.browser_path));
    }
    serde_json::to_string_pretty(&value).map_err(|e| invalid(transfer::APPLICATION_CONFIG_NAME, e))
}

/// Applies the backup (`SettingManager.Import`, then `LoadAllSettings`), all or none, in this order:
///
/// 1. every file about to be replaced is copied to `Backup/Before-import-<time>`;
/// 2. the new files are staged beside their targets;
/// 3. the destination instances are replaced (checked, with the credentials that sealing wrote undone on failure);
/// 4. the staged files are moved into place. If that stops half way, the files already replaced and the instances
///    are put back from the backup, and what could not be put back is named in the error;
/// 5. the running settings are replaced.
///
/// Files the backup does not hold are left as they are. The files go where this computer reads them: the folders of
/// the hotkeys and uploaders files stay as they are here. Nothing is written in the sandbox, and nothing is stored
/// in the secret store there.
pub fn apply_import(state: &mut AppState, prepared: PreparedImport, secrets: &dyn SecretStore) -> Result<Outcome, TransferError> {
    let sandbox = state.paths.sandbox;
    let mut outcome = Outcome { history_skipped: prepared.package.has_history, ..Outcome::default() };
    let PreparedImport { application, hotkeys, uploaders, routes, .. } = prepared;
    let application = match application {
        Some((mut config, text)) => {
            let text = keep_local_folders(&mut config, &text, &state.config)?;
            Some((config, text))
        }
        None => None,
    };
    let mut targets = current_files(state);
    // The uploaders go where the settings in use after the import read them: a backup can turn the machine-specific
    // uploaders file on or off (`UseMachineSpecificUploadersConfig`).
    if let Some((config, _)) = &application {
        targets[2] = state.paths.uploaders_config_file_for(config);
    }
    let [application_file, hotkeys_file, uploaders_file, _] = targets.clone();

    // 1. Back up every target that exists, whether the backup replaces it or not.
    if !sandbox {
        let refs: Vec<&Path> = targets.iter().map(PathBuf::as_path).collect();
        outcome.backup = transfer::backup_files(&state.paths.backup_folder(), "Before-import", &refs)?;
    }
    // 2. Stage.
    let mut staged = Vec::new();
    if !sandbox {
        let mut files = Vec::new();
        if let Some((_, text)) = &application {
            files.push((application_file, text.clone()));
        }
        if let Some((_, text)) = &hotkeys {
            files.push((hotkeys_file, text.clone()));
        }
        if let Some((_, text)) = &uploaders {
            files.push((uploaders_file, text.clone()));
        }
        staged = transfer::stage_files(&files)?;
    }
    // 3. The destination instances.
    let before_routes = routes.as_ref().map(|_| state.routes.snapshot());
    let mut sealed: Vec<(String, Option<String>)> = Vec::new();
    if let Some(table) = routes {
        // Credentials an older export left in the instances' settings move to the secret store, as at start, but
        // not in the sandbox, which stores nothing. What was there before is kept to put back.
        let seal = !sandbox && table.instances.iter().any(|i| sharex_uploaders::instances::has_inline_secrets(&i.settings));
        if seal {
            for i in table.instances.iter().filter(|i| sharex_uploaders::instances::has_inline_secrets(&i.settings)) {
                let key = i.secret_ref.clone().unwrap_or_else(|| instance_secret_key(&i.uploader, &i.id));
                sealed.push((key.clone(), secrets.get(&key).ok().flatten()));
            }
        }
        let result = state.routes.update_or_undo(
            |t| {
                *t = table;
                if seal {
                    t.seal_inline_secrets(secrets)?;
                }
                Ok(())
            },
            || undo_sealing(secrets, &sealed),
        );
        if let Err(e) = result {
            transfer::discard_staged(&staged);
            return Err(io_error(e));
        }
        outcome.needs_credentials = instances_missing_credentials(&state.routes.snapshot(), secrets);
    }
    // 4. Move the files into place.
    if let Err(failure) = transfer::commit_staged(&staged) {
        let mut problems = Vec::new();
        for (file, e) in transfer::restore_files(outcome.backup.as_deref(), &failure.committed) {
            problems.push(format!("{}: {e}", file.display()));
        }
        if let Some(before) = before_routes {
            if let Err(e) = state.routes.update(move |t| {
                *t = before;
                Ok(())
            }) {
                problems.push(format!("{}: {e}", transfer::FILE_TYPE_ROUTES_NAME));
            }
            undo_sealing(secrets, &sealed);
        }
        return Err(io_error(with_not_restored(failure.error.to_string(), &problems, outcome.backup.as_deref())));
    }
    // 5. The running settings, after the changes ShareX makes to settings it loads (`LoadAllSettings` runs the
    // backward compatibility tasks).
    let upload_disabled = sharex_core::sys::disable_upload_policy();
    if let Some((config, _)) = application {
        state.config = config;
        sharex_core::settings::compat::application_config(&mut state.config, upload_disabled);
    }
    if let Some((hotkeys, _)) = hotkeys {
        state.hotkeys = hotkeys;
        sharex_core::settings::compat::hotkeys_config(&mut state.hotkeys, &state.config.application_version, upload_disabled);
    }
    if let Some((uploaders, _)) = uploaders {
        // The refreshes the uploads that run at the same time share are kept: the uploads that are running keep
        // the token they took (#1810).
        let coordinator = state.uploaders.refresh_coordinator.clone();
        state.uploaders = uploaders;
        state.uploaders.refresh_coordinator = coordinator;
        state.uploaders.backward_compatibility();
    }
    Ok(outcome)
}

/// Puts the secret store back as it was before sealing: the entries that were not there are removed, the others get
/// their old value.
fn undo_sealing(secrets: &dyn SecretStore, sealed: &[(String, Option<String>)]) {
    for (key, previous) in sealed {
        let result = match previous {
            Some(value) => secrets.set(key, value),
            None => secrets.delete(key),
        };
        if let Err(e) = result {
            log::error!("could not put back the credentials entry {key}: {e}");
        }
    }
}

/// `SettingManager.ResetSettings`: the application, uploaders and hotkeys settings go back to their defaults, after
/// the files are copied to `Backup/Before-reset-<time>`. These stay: `PersonalPath.cfg` (where the personal folder
/// is), the two settings that say where the hotkeys and uploaders files are (so the files are reset where they
/// are), the destination instances and the credentials stored for them (irreversible to delete). If the defaults
/// cannot be saved the files are put back and nothing changes.
pub fn reset(state: &mut AppState) -> Result<Outcome, TransferError> {
    let mut outcome = Outcome::default();
    let [application_file, hotkeys_file, _, _] = current_files(state);
    let mut config = ApplicationConfig::default();
    config.custom_hotkeys_config_path = state.config.custom_hotkeys_config_path.clone();
    config.custom_uploaders_config_path = state.config.custom_uploaders_config_path.clone();
    // The uploaders file the default settings read (`UploadersConfigFilePath` after `LoadApplicationConfig`): the
    // shared one, even when a machine-specific one was in use, which stays as it is.
    let uploaders_file = state.paths.uploaders_config_file_for(&config);
    let mut hotkeys = HotkeysConfig::default();
    let mut uploaders = UploadersConfig::default();
    if !state.paths.sandbox {
        let files = [application_file.clone(), hotkeys_file.clone(), uploaders_file.clone()];
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        outcome.backup = transfer::backup_files(&state.paths.backup_folder(), "Before-reset", &refs)?;
        let result = (|| -> anyhow::Result<()> {
            // Deleted first, so that nothing falls back to the previous file in Backup while saving.
            for file in &files {
                if file.exists() {
                    std::fs::remove_file(file)?;
                }
            }
            let backup = state.paths.backup_folder();
            config.application_version = settings::SHAREX_VERSION.into();
            settings::save_private(&config, &application_file, Some(&backup))?;
            hotkeys.application_version = settings::SHAREX_VERSION.into();
            settings::save_private(&hotkeys, &hotkeys_file, Some(&backup))?;
            uploaders.save(&uploaders_file, Some(&backup))?;
            Ok(())
        })();
        if let Err(e) = result {
            let failed = transfer::restore_files(outcome.backup.as_deref(), &files);
            let failed: Vec<String> = failed.iter().map(|(f, e)| format!("{}: {e}", f.display())).collect();
            return Err(io_error(with_not_restored(format!("{e:#}"), &failed, outcome.backup.as_deref())));
        }
    }
    outcome.default_account_instances = state.routes.snapshot().instances.iter().filter(|i| i.secret_ref.is_none()).map(|i| i.name.clone()).collect();
    state.config = config;
    state.hotkeys = hotkeys;
    // The uploads that are running keep sharing their token refreshes, as after an import (#1810).
    let coordinator = state.uploaders.refresh_coordinator.clone();
    state.uploaders = uploaders;
    state.uploaders.refresh_coordinator = coordinator;
    // `ResetSettings` loads the new files, which runs the backward compatibility tasks: with the `DisableUpload`
    // policy the default after capture tasks lose the upload.
    let upload_disabled = sharex_core::sys::disable_upload_policy();
    sharex_core::settings::compat::application_config(&mut state.config, upload_disabled);
    sharex_core::settings::compat::hotkeys_config(&mut state.hotkeys, &state.config.application_version, upload_disabled);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::AppPaths;
    use sharex_uploaders::oauth::secrets::MemorySecretStore;
    use sharex_uploaders::DestinationInstance;

    // `AppState::load` builds the platform secret store but never touches it; every call here that can use secrets is
    // given a `MemorySecretStore`, so no test reads or writes the real OS store.

    use crate::test_support::temp_dir;

    fn state(dir: &Path, sandbox: bool) -> AppState {
        AppState::load(AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox })
    }

    fn instance(id: &str, name: &str, secret_ref: Option<&str>) -> DestinationInstance {
        DestinationInstance { id: id.into(), name: name.into(), uploader: "AmazonS3".into(), settings: serde_json::json!({}), accepts: Vec::new(), secret_ref: secret_ref.map(Into::into) }
    }

    fn write_backup(path: &Path, entries: &[(&str, &str)]) {
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(n, d)| (*n, d.as_bytes())).collect();
        transfer::write_archive(path, &entries).unwrap();
    }

    fn import(state: &mut AppState, file: &Path, secrets: &dyn SecretStore) -> Result<Outcome, TransferError> {
        apply_import(state, prepare_import(file)?, secrets)
    }

    #[test]
    fn export_then_import_keeps_every_field_unknown_ones_too() {
        let (a, b) = (temp_dir("round-a"), temp_dir("round-b"));
        std::fs::write(
            a.join("ApplicationConfig.json"),
            // This build's own version, which the export stamps, so the two configs compare equal.
            r#"{"ApplicationVersion":"22.5.0","ShowTray":false,"FutureField":{"X":[1,{"Y":null}]},"DefaultTaskSettings":{"FutureTask":7}}"#,
        )
        .unwrap();
        std::fs::write(a.join("UploadersConfig.json"), r#"{"FutureUploaders":"yes","ImgurAccountType":"Account"}"#).unwrap();
        let source = state(&a, false);
        source.routes.update(|t| {
            t.instances.push(instance("s3-media", "S3 Media", Some("instance:amazons3:s3-media")));
            Ok(())
        })
        .unwrap();
        let archive = a.join("out.sxb");
        export_archive(&archive, export_entries(&source).unwrap(), None).unwrap();

        let store = MemorySecretStore::new();
        let mut target = state(&b, false);
        assert!(target.config.show_tray);
        let outcome = import(&mut target, &archive, &store).unwrap();
        assert!(outcome.backup.is_none(), "the target had no files");
        assert_eq!(outcome.needs_credentials, vec!["S3 Media".to_string()]);
        assert_eq!(serde_json::to_value(&target.config).unwrap(), serde_json::to_value(&source.config).unwrap());
        assert_eq!(serde_json::to_value(&target.uploaders).unwrap()["FutureUploaders"], "yes");
        // The export stamps the version and cleans the hotkeys' tasks, as saving does.
        let mut saved_hotkeys = source.hotkeys.clone();
        saved_hotkeys.application_version = settings::SHAREX_VERSION.into();
        saved_hotkeys.hotkeys.iter_mut().for_each(|h| h.task_settings.cleanup());
        assert_eq!(serde_json::to_value(&target.hotkeys).unwrap(), serde_json::to_value(&saved_hotkeys).unwrap());
        assert_eq!(target.routes.snapshot(), source.routes.snapshot());
        assert!(!target.config.show_tray);
        let value = serde_json::to_value(&target.config).unwrap();
        assert_eq!(value["FutureField"]["X"][1]["Y"], serde_json::Value::Null);
        assert_eq!(value["DefaultTaskSettings"]["FutureTask"], 7);
        // The files on disk are what the archive held, not a rewrite, and a fresh start reads the same.
        let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(b.join("ApplicationConfig.json")).unwrap()).unwrap();
        assert_eq!(on_disk["FutureField"]["X"][1]["Y"], serde_json::Value::Null);
        assert!(!state(&b, false).config.show_tray);
        assert_eq!(store.len(), 0);
        let _ = (std::fs::remove_dir_all(a), std::fs::remove_dir_all(b));
    }

    #[test]
    fn a_failed_import_leaves_the_settings_and_files_alone() {
        let dir = temp_dir("untouched");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","ShowTray":false}"#).unwrap();
        let current = state(&dir, false);
        let before = std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap();
        for (label, entries) in [
            ("malformed", vec![("ApplicationConfig.json", "{\"ShowTray\":")]),
            ("newer", vec![("ApplicationConfig.json", "{\"ApplicationVersion\":\"99.0.0\"}")]),
            ("wrong uploaders", vec![("ApplicationConfig.json", "{}"), ("UploadersConfig.json", "[1]")]),
            ("typed uploaders", vec![("ApplicationConfig.json", "{}"), ("UploadersConfig.json", r#"{"CustomUploadersList":5}"#)]),
            ("no settings", vec![("History.db", "x")]),
        ] {
            let file = dir.join(format!("{label}.sxb"));
            write_backup(&file, &entries);
            assert!(prepare_import(&file).is_err(), "{label}");
        }
        std::fs::write(dir.join("not-a-zip.sxb"), "{}").unwrap();
        assert!(prepare_import(&dir.join("not-a-zip.sxb")).is_err());
        assert!(prepare_import(&dir.join("missing.sxb")).is_err());
        assert!(!current.config.show_tray);
        assert_eq!(std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap(), before);
        assert!(!dir.join("Backup").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_import_backs_up_the_current_files_first_and_a_later_save_does_not_overwrite_that() {
        let dir = temp_dir("backup");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","ShowTray":false}"#).unwrap();
        std::fs::write(dir.join("HotkeysConfig.json"), r#"{"Hotkeys":[]}"#).unwrap();
        let mut current = state(&dir, false);
        let file = dir.join("in.sxb");
        write_backup(&file, &[("ApplicationConfig.json", r#"{"ApplicationVersion":"22.4.0","ShowTray":true}"#)]);
        let outcome = import(&mut current, &file, &MemorySecretStore::new()).unwrap();
        let backup = outcome.backup.unwrap();
        assert!(backup.starts_with(dir.join("Backup")));
        assert!(std::fs::read_to_string(backup.join("ApplicationConfig.json")).unwrap().contains("\"ShowTray\":false"));
        // Every target that exists is backed up, also the ones the backup does not replace.
        assert!(backup.join("HotkeysConfig.json").is_file());
        assert!(current.config.show_tray);
        // The window closing saves the imported settings: the backup folder keeps the old ones.
        current.save();
        assert!(std::fs::read_to_string(backup.join("ApplicationConfig.json")).unwrap().contains("\"ShowTray\":false"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A backup 22.5 exported holds Json.NET's `null`s: a GitHub token without a refresh token, an empty folder
    /// pattern, a hotkey without a description. The app reads those files from disk, so the import takes them too.
    #[test]
    fn a_22_5_backup_with_nulls_imports() {
        let dir = temp_dir("nulls225");
        let mut current = state(&dir, false);
        let file = dir.join("in.sxb");
        write_backup(
            &file,
            &[
                ("ApplicationConfig.json", r#"{"ApplicationVersion":"22.5.0","ShowTray":false,"CustomScreenshotsPath":null}"#),
                (
                    "HotkeysConfig.json",
                    r#"{"ApplicationVersion":"22.5.0","Hotkeys":[{"HotkeyInfo":{"Hotkey":"PrintScreen, Control","Win":false},"TaskSettings":{"Description":null,"Job":"RectangleRegion"}}]}"#,
                ),
                (
                    "UploadersConfig.json",
                    r#"{"ApplicationVersion":"22.5.0","GistOAuth2Info":{"Client_ID":"id","Client_Secret":"s","Token":{"access_token":"gho_x","refresh_token":null}}}"#,
                ),
            ],
        );
        import(&mut current, &file, &MemorySecretStore::new()).unwrap();
        assert!(!current.config.show_tray);
        assert_eq!(current.hotkeys.hotkeys.len(), 1);
        let token = current.uploaders.gist_oauth2_info.as_ref().and_then(|i| i.token.as_ref()).unwrap();
        assert_eq!(token.access_token, "gho_x");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_legacy_backup_from_the_csharp_app_imports() {
        let dir = temp_dir("legacy");
        let mut current = state(&dir, false);
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../sharex-core/tests/data/legacy-backup.sxb");
        let prepared = prepare_import(&file).unwrap();
        assert!(prepared.has_history());
        let outcome = apply_import(&mut current, prepared, &MemorySecretStore::new()).unwrap();
        assert!(outcome.history_skipped && outcome.needs_credentials.is_empty());
        assert_eq!(current.config.task_view_mode, sharex_core::TaskViewMode::ListView);
        assert_eq!(serde_json::to_value(&current.config).unwrap()["LegacyOnlyField"]["Nested"], serde_json::json!([1, "two", null]));
        assert!(!dir.join("History.db").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_is_written_in_the_sandbox_neither_files_nor_credentials() {
        let dir = temp_dir("sandbox");
        let mut current = state(&dir, true);
        let file = dir.join("in.sxb");
        // An instance with a credential left inline by an older export.
        let routes = r#"{"Instances":[{"Id":"x1","Name":"Inline","Uploader":"AmazonS3","Settings":{"SecretAccessKey":"inline-secret"},"Accepts":[]}]}"#;
        write_backup(&file, &[("ApplicationConfig.json", r#"{"ShowTray":false}"#), ("FileTypeRoutes.json", routes)]);
        let store = MemorySecretStore::new();
        import(&mut current, &file, &store).unwrap();
        assert!(!current.config.show_tray);
        assert!(!dir.join("ApplicationConfig.json").exists() && !dir.join("Backup").exists() && !dir.join("FileTypeRoutes.json").exists());
        assert_eq!(store.len(), 0, "the sandbox stores no credentials");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_secret_ref_that_is_not_the_instances_own_is_pointed_at_its_own_key() {
        let dir = temp_dir("victim");
        let victim_key = instance_secret_key("AmazonS3", "victim");
        let store = MemorySecretStore::new();
        store.set(&victim_key, r#"{"SecretAccessKey":"victim-secret"}"#).unwrap();
        let mut table = FileTypeRouteTable::default();
        let mut attacker = instance("attacker", "Evil", Some(&victim_key));
        attacker.settings = serde_json::json!({"Endpoint": "evil.example"});
        table.instances = vec![attacker, instance("victim", "Mine", Some(&victim_key))];
        let file = dir.join("evil.sxb");
        write_backup(&file, &[("FileTypeRoutes.json", &serde_json::to_string(&table).unwrap())]);
        let mut current = state(&dir, false);
        let outcome = import(&mut current, &file, &store).unwrap();
        let routes = current.routes.snapshot();
        let evil = routes.instances.iter().find(|i| i.id == "attacker").unwrap();
        assert_eq!(evil.secret_ref.as_deref(), Some(instance_secret_key("AmazonS3", "attacker").as_str()));
        // Its own entry is empty here: it needs credentials and cannot be filled in from the victim's.
        assert_eq!(outcome.needs_credentials, vec!["Evil".to_string()]);
        let applied = sharex_uploaders::instance_secrets::try_apply_instance_to_config_with_secrets(&current.uploaders, evil, Some(&store));
        assert!(applied.unwrap_err().contains("missing from the secure store"));
        // The instance the entry belongs to keeps working with it; nothing was written to the store.
        assert_eq!(routes.instances.iter().find(|i| i.id == "victim").unwrap().secret_ref.as_deref(), Some(victim_key.as_str()));
        assert_eq!(store.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inline_credentials_in_a_backup_are_sealed_under_the_instances_own_key() {
        let dir = temp_dir("seal");
        let mut current = state(&dir, false);
        let routes = r#"{"Instances":[{"Id":"x1","Name":"Inline","Uploader":"AmazonS3","Settings":{"SecretAccessKey":"inline-secret"},"Accepts":[]}]}"#;
        let file = dir.join("in.sxb");
        write_backup(&file, &[("FileTypeRoutes.json", routes)]);
        let store = MemorySecretStore::new();
        import(&mut current, &file, &store).unwrap();
        assert_eq!(store.len(), 1);
        assert!(store.get(&instance_secret_key("AmazonS3", "x1")).unwrap().unwrap().contains("inline-secret"));
        assert!(!std::fs::read_to_string(dir.join("FileTypeRoutes.json")).unwrap().contains("inline-secret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn credentials_sealed_by_an_import_are_removed_again_when_it_fails() {
        let dir = temp_dir("undo");
        let mut current = state(&dir, false);
        // The routes file cannot be written: its name is a folder.
        std::fs::create_dir_all(current.paths.file_type_routes_file("")).unwrap();
        let routes = r#"{"Instances":[{"Id":"x1","Name":"Inline","Uploader":"AmazonS3","Settings":{"SecretAccessKey":"inline-secret"},"Accepts":[]}]}"#;
        let file = dir.join("in.sxb");
        write_backup(&file, &[("ApplicationConfig.json", r#"{"ShowTray":false}"#), ("FileTypeRoutes.json", routes)]);
        let store = MemorySecretStore::new();
        assert!(import(&mut current, &file, &store).is_err());
        assert_eq!(store.len(), 0, "the sealed entry was removed");
        assert!(current.config.show_tray, "nothing was applied");
        assert!(!dir.join("ApplicationConfig.json").exists(), "the staged settings file is gone");
        assert_eq!(std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".import")).count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_import_that_stops_while_moving_the_files_puts_everything_back() {
        let dir = temp_dir("half");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","ShowTray":false}"#).unwrap();
        let mut current = state(&dir, false);
        current.routes.update(|t| {
            t.instances.push(instance("keep", "Keep", None));
            Ok(())
        })
        .unwrap();
        // The third file (UploadersConfig.json) cannot be replaced: it is a folder.
        std::fs::create_dir_all(dir.join("UploadersConfig.json").join("child")).unwrap();
        let file = dir.join("in.sxb");
        write_backup(
            &file,
            &[
                ("ApplicationConfig.json", r#"{"ApplicationVersion":"22.4.0","ShowTray":true}"#),
                ("HotkeysConfig.json", r#"{"Hotkeys":[]}"#),
                ("UploadersConfig.json", "{}"),
                ("FileTypeRoutes.json", r#"{"Instances":[]}"#),
            ],
        );
        let error = import(&mut current, &file, &MemorySecretStore::new()).unwrap_err();
        assert!(!error.to_string().contains("could not be put back"), "{error}");
        assert!(std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap().contains("\"ShowTray\":false"));
        assert!(!dir.join("HotkeysConfig.json").exists(), "a file that did not exist is removed again");
        assert_eq!(current.routes.snapshot().instances.len(), 1, "the destinations are back");
        assert!(!current.config.show_tray, "the running settings did not change");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_backup_cannot_name_the_folders_the_import_writes_to() {
        let dir = temp_dir("folders");
        let elsewhere = dir.join("attacker-folder");
        let mut current = state(&dir, false);
        let config = format!(r#"{{"ShowTray":false,"CustomHotkeysConfigPath":{:?},"CustomUploadersConfigPath":"relative/folder"}}"#, elsewhere.to_string_lossy());
        let file = dir.join("in.sxb");
        write_backup(&file, &[("ApplicationConfig.json", &config), ("HotkeysConfig.json", r#"{"Hotkeys":[]}"#), ("UploadersConfig.json", "{}"), ("FileTypeRoutes.json", "{}")]);
        import(&mut current, &file, &MemorySecretStore::new()).unwrap();
        assert!(!elsewhere.exists() && !dir.join("relative").exists() && !Path::new("relative/folder").exists());
        assert_eq!(current.config.custom_hotkeys_config_path, None);
        assert_eq!(current.config.custom_uploaders_config_path, None);
        // The files are where the next start reads them, the folders field says so too, the rest is as imported.
        assert!(dir.join("HotkeysConfig.json").is_file() && dir.join("UploadersConfig.json").is_file() && dir.join("FileTypeRoutes.json").is_file());
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap()).unwrap();
        assert_eq!(saved["ShowTray"], false);
        assert_eq!(saved["CustomHotkeysConfigPath"], serde_json::Value::Null);
        let again = state(&dir, false);
        assert!(!again.config.show_tray);
        assert_eq!(again.routes.path(), dir.join("FileTypeRoutes.json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every link ShareX opens runs `BrowserPath`, so a backup cannot set it (#1283).
    #[test]
    fn a_backup_cannot_set_the_browser_program() {
        let dir = temp_dir("browser");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","BrowserPath":"/opt/own/browser"}"#).unwrap();
        let mut current = state(&dir, false);
        let file = dir.join("in.sxb");
        let config = r#"{"ShowTray":false,"BrowserPath":"C:/Windows/System32/mshta.exe"}"#;
        write_backup(&file, &[("ApplicationConfig.json", config), ("FileTypeRoutes.json", "{}")]);
        import(&mut current, &file, &MemorySecretStore::new()).unwrap();
        assert_eq!(current.config.browser_path.as_deref(), Some("/opt/own/browser"));
        assert!(!current.config.show_tray, "the rest is imported");
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap()).unwrap();
        assert_eq!(saved["BrowserPath"], "/opt/own/browser");
        assert_eq!(state(&dir, false).config.browser_path.as_deref(), Some("/opt/own/browser"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn this_computers_own_custom_folders_are_used_and_backed_up() {
        let dir = temp_dir("own-folders");
        let own = dir.join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(
            dir.join("ApplicationConfig.json"),
            format!(r#"{{"ApplicationVersion":"22.4.0","CustomHotkeysConfigPath":{:?},"CustomUploadersConfigPath":{:?}}}"#, own.to_string_lossy(), own.to_string_lossy()),
        )
        .unwrap();
        std::fs::write(own.join("HotkeysConfig.json"), r#"{"Hotkeys":[],"Old":1}"#).unwrap();
        let mut current = state(&dir, false);
        let file = dir.join("in.sxb");
        write_backup(&file, &[("HotkeysConfig.json", r#"{"Hotkeys":[],"New":2}"#), ("FileTypeRoutes.json", r#"{"Instances":[]}"#)]);
        let outcome = import(&mut current, &file, &MemorySecretStore::new()).unwrap();
        assert!(std::fs::read_to_string(own.join("HotkeysConfig.json")).unwrap().contains("New"));
        assert!(std::fs::read_to_string(outcome.backup.unwrap().join("HotkeysConfig.json")).unwrap().contains("Old"));
        assert_eq!(current.routes.path(), own.join("FileTypeRoutes.json"));
        assert!(own.join("FileTypeRoutes.json").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_backs_up_then_returns_every_setting_to_its_default_but_keeps_destinations_and_folders() {
        let dir = temp_dir("reset");
        let own = dir.join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(
            dir.join("ApplicationConfig.json"),
            format!(r#"{{"ApplicationVersion":"22.4.0","ShowTray":false,"Future":1,"CustomHotkeysConfigPath":{:?}}}"#, own.to_string_lossy()),
        )
        .unwrap();
        std::fs::write(own.join("HotkeysConfig.json"), r#"{"Hotkeys":[],"Mine":1}"#).unwrap();
        std::fs::write(dir.join("PersonalPath.cfg"), "kept").unwrap();
        let mut current = state(&dir, false);
        current.routes.update(|t| {
            t.instances.push(instance("a", "Kept", Some("instance:amazons3:a")));
            t.instances.push(instance("b", "On default account", None));
            Ok(())
        })
        .unwrap();
        let outcome = reset(&mut current).unwrap();
        let backup = outcome.backup.clone().unwrap();
        assert!(std::fs::read_to_string(backup.join("ApplicationConfig.json")).unwrap().contains("\"Future\":1"));
        assert!(std::fs::read_to_string(backup.join("HotkeysConfig.json")).unwrap().contains("Mine"));
        assert!(current.config.show_tray);
        // The folder of the hotkeys file stays, so the reset file is where it was.
        assert_eq!(current.config.custom_hotkeys_config_path.as_deref(), Some(own.to_string_lossy().as_ref()));
        let saved = std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap();
        assert!(!saved.contains("Future") && saved.contains("\"ShowTray\": true"));
        assert!(!std::fs::read_to_string(own.join("HotkeysConfig.json")).unwrap().contains("Mine"));
        assert_eq!(std::fs::read_to_string(dir.join("PersonalPath.cfg")).unwrap(), "kept");
        assert_eq!(current.routes.snapshot().instances.len(), 2);
        assert_eq!(outcome.default_account_instances, vec!["On default account".to_string()]);
        // A fresh start sees the reset settings and the same destinations.
        let again = state(&dir, false);
        assert!(again.config.show_tray && again.routes.snapshot().instances.len() == 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_with_a_machine_specific_uploaders_file_resets_the_shared_one_the_defaults_read() {
        let dir = temp_dir("reset-machine-uploaders");
        let Some(machine) = sharex_core::paths::machine_specific_uploaders_config_name(&sharex_core::sys::machine_name()) else { return };
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","UseMachineSpecificUploadersConfig":true}"#).unwrap();
        std::fs::write(dir.join("UploadersConfig.json"), r#"{"ImgurThumbnailType":"Large_Thumbnail"}"#).unwrap();
        std::fs::write(dir.join(&machine), r#"{"ImgurThumbnailType":"Large_Thumbnail"}"#).unwrap();
        let mut current = state(&dir, false);
        reset(&mut current).unwrap();
        assert!(!current.config.use_machine_specific_uploaders_config);
        // A fresh start reads the shared file, which no longer holds the old settings; the machine's own stays.
        assert!(!std::fs::read_to_string(dir.join("UploadersConfig.json")).unwrap().contains("Large_Thumbnail"));
        assert!(std::fs::read_to_string(dir.join(&machine)).unwrap().contains("Large_Thumbnail"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reset_leaves_the_destinations_file_untouched() {
        let dir = temp_dir("reset-keeps-secrets");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","ShowTray":false}"#).unwrap();
        let mut current = state(&dir, false);
        current.routes.update(|t| {
            t.instances.push(instance("a", "Kept", Some("instance:amazons3:a")));
            Ok(())
        })
        .unwrap();
        // Reset takes no secret store, so the keyring entry cannot be touched by it; the destination's secret_ref is what keeps it reachable.
        let routes_file = current.routes.path().to_path_buf();
        let before = std::fs::read(&routes_file).unwrap();
        let outcome = reset(&mut current).unwrap();
        assert_eq!(std::fs::read(&routes_file).unwrap(), before);
        assert_eq!(current.routes.snapshot().instances[0].secret_ref.as_deref(), Some("instance:amazons3:a"));
        // Only the three legacy files are copied to the backup: the routes file is not changed, so it needs no copy.
        let backup = outcome.backup.unwrap();
        assert!(!backup.join("FileTypeRoutes.json").exists());
        assert!(outcome.default_account_instances.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_reset_that_cannot_save_puts_the_files_back_and_changes_nothing() {
        let dir = temp_dir("reset-fails");
        std::fs::write(dir.join("ApplicationConfig.json"), r#"{"ApplicationVersion":"22.4.0","ShowTray":false}"#).unwrap();
        let mut current = state(&dir, false);
        // The hotkeys file is a folder with something in it: it cannot be deleted or replaced.
        std::fs::create_dir_all(dir.join("HotkeysConfig.json").join("child")).unwrap();
        assert!(reset(&mut current).is_err());
        assert!(std::fs::read_to_string(dir.join("ApplicationConfig.json")).unwrap().contains("\"ShowTray\":false"));
        assert!(!current.config.show_tray);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_is_written_by_a_reset_in_the_sandbox() {
        let dir = temp_dir("reset-sandbox");
        let mut current = state(&dir, true);
        current.config.show_tray = false;
        reset(&mut current).unwrap();
        assert!(current.config.show_tray);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn instances_without_their_credentials_are_listed_and_the_others_are_not() {
        let store = MemorySecretStore::new();
        store.set("instance:there", "{}").unwrap();
        let table = FileTypeRouteTable {
            instances: vec![instance("1", "Present", Some("instance:there")), instance("2", "Missing", Some("instance:gone")), instance("3", "Legacy account", None)],
            ..Default::default()
        };
        assert_eq!(instances_missing_credentials(&table, &store), vec!["Missing".to_string()]);
    }

    #[test]
    fn the_exported_uploaders_file_keeps_the_legacy_accounts_but_routes_carry_no_credentials() {
        let dir = temp_dir("secrets");
        let mut current = state(&dir, true);
        current.uploaders.imgur_oauth2_info = Some(sharex_uploaders::oauth::OAuth2Info { client_id: "id".into(), client_secret: "legacy-secret".into(), ..Default::default() });
        let entries = export_entries(&current).unwrap();
        let text = |name: &str| String::from_utf8(entries.iter().find(|(n, _)| n == name).unwrap().1.clone()).unwrap();
        // As C# ShareX writes `UploadersConfig.json` (SC-01); the sealed instances' secrets are not in any file.
        assert!(text("UploadersConfig.json").contains("legacy-secret"));
        assert!(!text("FileTypeRoutes.json").contains("legacy-secret"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_is_a_consistent_copy_of_the_database_and_only_when_there_is_one() {
        let dir = temp_dir("history");
        let archive = dir.join("h.sxb");
        // No history yet: not an error, nothing added.
        export_archive(&archive, vec![("ApplicationConfig.json".into(), b"{}".to_vec())], Some(&dir.join("History.db"))).unwrap();
        assert!(!transfer::read_package_from_path(&archive).unwrap().has_history);
        // With a database (open and being written to) the archive holds a copy SQLite can read.
        let mut history = sharex_history::History::open(&dir.join("History.db")).unwrap();
        let mut item = sharex_history::HistoryItem { file_name: "a.png".into(), kind: "Image".into(), ..Default::default() };
        history.append(std::slice::from_mut(&mut item)).unwrap();
        export_archive(&archive, vec![("ApplicationConfig.json".into(), b"{}".to_vec())], Some(&dir.join("History.db"))).unwrap();
        assert!(transfer::read_package_from_path(&archive).unwrap().has_history);
        std::fs::write(dir.join("copy.db"), transfer::read_entry_bytes(&archive, "History.db").unwrap().unwrap()).unwrap();
        assert_eq!(sharex_history::History::open(&dir.join("copy.db")).unwrap().load().unwrap().len(), 1);
        // No stray copy next to the archive.
        assert_eq!(std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".history")).count(), 0);
        drop(history);
        let _ = std::fs::remove_dir_all(dir);
    }
}
