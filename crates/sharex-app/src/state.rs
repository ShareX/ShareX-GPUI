//! The application state (`ApplicationState` in ShareX): paths, settings and the task list.

use gpui::{App, Global};
use sharex_core::settings::{self, ApplicationConfig, HotkeysConfig, TaskSettings};
use sharex_core::AppPaths;
use std::path::PathBuf;

pub struct AppState {
    pub paths: AppPaths,
    pub config: ApplicationConfig,
    pub hotkeys: HotkeysConfig,
    pub uploaders: sharex_uploaders::UploadersConfig,
    pub routes: sharex_uploaders::RouteStore,
    /// Where destination instances keep their credentials (R008 §3.9).
    pub secrets: std::sync::Arc<sharex_uploaders::oauth::secrets::PlatformSecretStore>,
    /// Finished and running tasks shown in the main window, oldest first.
    pub tasks: Vec<crate::tasks::TaskItem>,
    pub next_task_id: u64,
    /// The last region captured, for `LastRegion`.
    pub last_region: Option<sharex_capture::PixelRect>,
    /// Each region of the last region capture (`RegionCaptureIntegration.LastRegionRectangles`).
    pub last_regions: Vec<sharex_capture::PixelRect>,
    /// Why the application settings could not be saved, for the tip [`watch_save_failures`] shows
    /// (`SettingsSaveFailed`).
    save_failure: Option<String>,
    /// The settings files that could not be read at the start, for the start's message boxes
    /// ([`Self::take_unreadable_settings`]).
    unreadable_settings: Vec<sharex_core::paths::StartupError>,
}

impl Global for AppState {}

/// `Settings_SettingsSaveFailed`'s message: the anti-virus hint when the file was blocked (`FileHelpers.IsAccessBlocked`:
/// access denied or not found), else the error itself.
pub(crate) fn save_failure_message(error: &anyhow::Error) -> String {
    let blocked = error
        .chain()
        .filter_map(|c| c.downcast_ref::<std::io::Error>())
        .any(|e| matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound));
    if blocked {
        sharex_l10n::tr(sharex_l10n::main::YourAntiVirusSoftwareOrTheControlledFolderAccessFeatureInWindowsCouldBeBlockingShareX).to_owned()
    } else {
        format!("{error:#}")
    }
}

/// The message box for a settings file `load` could not read, after keeping a copy of it in `backup` (the save that
/// replaces it would otherwise lose it). The sandbox writes nothing, so it keeps no copy, but still says so.
fn unreadable_settings_error(
    path: &std::path::Path,
    backup: &std::path::Path,
    report: settings::LoadReport,
    sandbox: bool,
) -> Option<sharex_core::paths::StartupError> {
    let error = report.unreadable?;
    let kept_as = if sandbox {
        None
    } else {
        match settings::preserve_unreadable(path, backup) {
            Ok(copy) => {
                log::warn!("kept the unreadable settings file {} as {}", path.display(), copy.display());
                Some(copy)
            }
            Err(e) => {
                log::error!("could not keep the unreadable settings file {}: {e:#}", path.display());
                None
            }
        }
    };
    Some(sharex_core::paths::StartupError::UnreadableSettings { file: path.to_path_buf(), kept_as, error })
}

/// `SettingManager.Settings_SettingsSaveFailed`: a tip, "ShareX - Failed to save settings", for 5 seconds, after a save
/// of the application settings failed.
pub fn watch_save_failures(cx: &mut App) {
    cx.observe_global::<AppState>(|cx| {
        // Only taken when there is one: taking it notifies this observer again.
        if AppState::get(cx).save_failure.is_none() {
            return;
        }
        let Some(message) = AppState::get_mut(cx).save_failure.take() else { return };
        let title = format!("ShareX - {}", sharex_l10n::tr(sharex_l10n::main::FailedToSaveSettings));
        crate::notification::show_tip(&message, &title, Some(5000), cx);
    })
    .detach();
}

impl AppState {
    /// `ToolsSettingsReference`: the settings whose tools settings `task` uses, the hotkey's own tools settings when
    /// it has them, else the default task settings.
    pub(crate) fn tools_owner(&self, task: &TaskSettings) -> &TaskSettings {
        match self.own_tools_hotkey(task) {
            Some(i) => &self.hotkeys.hotkeys[i].task_settings,
            None => &self.config.default_task_settings,
        }
    }

    /// [`tools_owner`](Self::tools_owner), to change.
    pub(crate) fn tools_owner_mut(&mut self, task: &TaskSettings) -> &mut TaskSettings {
        match self.own_tools_hotkey(task) {
            Some(i) => &mut self.hotkeys.hotkeys[i].task_settings,
            None => &mut self.config.default_task_settings,
        }
    }

    /// `CaptureSettingsReference`: the settings whose capture settings `task` uses, the hotkey's own capture settings
    /// when it has them, else the default task settings.
    pub(crate) fn capture_owner(&self, task: &TaskSettings) -> &TaskSettings {
        match self.own_capture_hotkey(task) {
            Some(i) => &self.hotkeys.hotkeys[i].task_settings,
            None => &self.config.default_task_settings,
        }
    }

    /// [`capture_owner`](Self::capture_owner), to change.
    pub(crate) fn capture_owner_mut(&mut self, task: &TaskSettings) -> &mut TaskSettings {
        match self.own_capture_hotkey(task) {
            Some(i) => &mut self.hotkeys.hotkeys[i].task_settings,
            None => &mut self.config.default_task_settings,
        }
    }

    /// The hotkey whose own tools settings `task` uses, if any.
    fn own_tools_hotkey(&self, task: &TaskSettings) -> Option<usize> {
        self.own_hotkey(task, |t| t.use_default_tools_settings, |a, b| a.tools_settings == b.tools_settings)
    }

    /// The hotkey whose own capture settings `task` uses, if any.
    pub(crate) fn own_capture_hotkey(&self, task: &TaskSettings) -> Option<usize> {
        self.own_hotkey(task, |t| t.use_default_capture_settings, |a, b| a.capture_settings == b.capture_settings)
    }

    /// The hotkey `task` came from, when neither uses the default settings for a part (`uses_default`). A task that does
    /// not know its hotkey (one removed or loaded again since) goes to one with the same job and description, best the
    /// one whose part is the same as the task's (`same_part`).
    fn own_hotkey(&self, task: &TaskSettings, uses_default: impl Fn(&TaskSettings) -> bool, same_part: impl Fn(&TaskSettings, &TaskSettings) -> bool) -> Option<usize> {
        if task.is_using_default_settings() || uses_default(task) {
            return None;
        }
        if let Some(i) = task.origin.id().and_then(|id| self.hotkeys.position(id)) {
            return (!uses_default(&self.hotkeys.hotkeys[i].task_settings)).then_some(i);
        }
        let candidates = || {
            self.hotkeys.hotkeys.iter().enumerate().filter(|(_, h)| h.task_settings.job == task.job && h.task_settings.description == task.description && !uses_default(&h.task_settings))
        };
        candidates().find(|(_, h)| same_part(&h.task_settings, task)).or_else(|| candidates().next()).map(|(i, _)| i)
    }

    pub fn load(paths: AppPaths) -> Self {
        let backup = paths.backup_folder();
        // `HelpersOptions.ShareXSpecialFolders`: `%ShareXImageEffects%` in image effect paths.
        sharex_core::paths::set_sharex_special_folders(vec![("ShareXImageEffects".into(), paths.image_effects_folder())]);
        let upload_disabled = sharex_core::sys::disable_upload_policy();
        let mut unreadable_settings = Vec::new();
        let config_path = paths.application_config_file();
        let (mut config, report): (ApplicationConfig, _) = settings::load_reported(&config_path, Some(&backup));
        unreadable_settings.extend(unreadable_settings_error(&config_path, &backup, report, paths.sandbox));
        settings::compat::application_config(&mut config, upload_disabled);
        let hotkeys_path = paths.hotkeys_config_file(config.custom_hotkeys_config_path.as_deref().unwrap_or(""));
        let (mut hotkeys, report): (HotkeysConfig, _) = settings::load_reported(&hotkeys_path, Some(&backup));
        unreadable_settings.extend(unreadable_settings_error(&hotkeys_path, &backup, report, paths.sandbox));
        settings::compat::hotkeys_config(&mut hotkeys, &config.application_version, upload_disabled);
        let custom_uploaders_dir = config.custom_uploaders_config_path.as_deref().unwrap_or("");
        let uploaders_path = paths.uploaders_config_file_for(&config);
        let (mut uploaders, report) = sharex_uploaders::UploadersConfig::load_reported(&uploaders_path, Some(&backup));
        unreadable_settings.extend(unreadable_settings_error(&uploaders_path, &backup, report, paths.sandbox));
        uploaders.backward_compatibility();
        let routes_path = paths.file_type_routes_file(custom_uploaders_dir);
        let routes = sharex_uploaders::RouteStore::load(routes_path, paths.sandbox);
        let secrets = std::sync::Arc::new(sharex_uploaders::oauth::secrets::PlatformSecretStore::for_personal_folder(&paths.personal_folder));
        // A Secrets.dat an earlier build wrote moves under the Windows data protection API (#971).
        if !paths.sandbox {
            secrets.migrate_fallback();
        }
        // Credentials an earlier build wrote into FileTypeRoutes.json move to the secret store.
        if !paths.sandbox
            && routes.snapshot().instances.iter().any(|i| sharex_uploaders::instances::has_inline_secrets(&i.settings))
            && let Err(e) = routes.update(|t| t.seal_inline_secrets(secrets.as_ref()))
        {
            log::warn!("{e}");
        }
        Self {
            paths,
            config,
            hotkeys,
            uploaders,
            routes,
            secrets,
            tasks: Vec::new(),
            next_task_id: 1,
            last_region: None,
            last_regions: Vec::new(),
            save_failure: None,
            unreadable_settings,
        }
    }

    /// The message boxes for the settings files that could not be read at the start, once.
    pub fn take_unreadable_settings(&mut self) -> Vec<sharex_core::paths::StartupError> {
        std::mem::take(&mut self.unreadable_settings)
    }

    /// A new task's id: one more than the last.
    pub fn alloc_task_id(&mut self) -> u64 {
        let id = self.next_task_id;
        self.next_task_id += 1;
        id
    }

    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }

    pub fn get_mut(cx: &mut App) -> &mut AppState {
        cx.global_mut::<AppState>()
    }

    /// Saves the application and hotkey settings (`SettingManager.SaveAllSettings`), unless in sandbox mode.
    pub fn save(&mut self) {
        if self.paths.sandbox {
            return;
        }
        let backup = self.paths.backup_folder();
        self.config.application_version = settings::SHAREX_VERSION.into();
        if let Err(e) = settings::save_private(&self.config, &self.paths.application_config_file(), Some(&backup)) {
            log::error!("saving application settings failed: {e:#}");
            self.save_failure = Some(save_failure_message(&e));
        }
        let mut hotkeys = self.hotkeys.clone();
        hotkeys.application_version = settings::SHAREX_VERSION.into();
        for h in &mut hotkeys.hotkeys {
            h.task_settings.cleanup();
        }
        let path = self.paths.hotkeys_config_file(self.config.custom_hotkeys_config_path.as_deref().unwrap_or(""));
        if let Err(e) = settings::save_private(&hotkeys, &path, Some(&backup)) {
            log::error!("saving hotkey settings failed: {e:#}");
            self.save_failure = Some(save_failure_message(&e));
        }
        self.save_uploaders();
    }

    /// Saves the uploader settings alone (`SettingManager.SaveUploadersConfigAsync`, which closing Destination settings
    /// runs), unless in sandbox mode.
    ///
    /// The file is locked while it is written and what the command line wrote in the meantime is merged in, so that the
    /// settings never point at a secret store entry that is gone (#1817).
    pub fn save_uploaders(&mut self) {
        if self.paths.sandbox {
            return;
        }
        let backup = self.paths.backup_folder();
        let path = self.paths.uploaders_config_file_for(&self.config);
        if let Err(e) = self.uploaders.save(&path, Some(&backup)) {
            log::error!("saving uploader settings failed: {e:#}");
            self.save_failure = Some(save_failure_message(&e));
        }
    }

    /// The default task settings for jobs started from menus (`TaskSettings.GetDefaultTaskSettings`).
    pub fn default_task_settings(&self) -> TaskSettings {
        self.config.default_task_settings.clone()
    }

    /// A workflow's settings resolved against the defaults.
    pub fn resolve(&self, task: &TaskSettings) -> TaskSettings {
        task.resolved(&self.config.default_task_settings)
    }

    pub fn screenshots_folder(&self) -> PathBuf {
        self.paths.screenshots_parent_folder(&self.config)
    }
}

/// Where a task writes a file it can't do without (a recording, a downloaded URL, video thumbnails): its screenshots
/// folder, or a temporary one in `-sandbox` mode, which leaves the user's personal folder untouched
/// ([`sandbox_temp_folder`]).
pub(crate) fn output_folder(paths: &sharex_core::AppPaths, config: &settings::ApplicationConfig, task: &TaskSettings, metadata: &sharex_core::task_helpers::TaskMetadata) -> PathBuf {
    if paths.sandbox {
        sandbox_temp_folder()
    } else {
        sharex_core::task_helpers::get_screenshots_folder(paths, config, task, metadata)
    }
}

/// Temporary folder used in `-sandbox` mode for outputs that must be written to a file (such as screen recordings and
/// URL downloads), keeping the user's personal folder untouched.
///
/// Allocated once per process under `std::env::temp_dir()` with an unguessable 64-bit random suffix and owner-only
/// permissions (`0700` on Unix), never following pre-existing files or symlinks.
fn sandbox_temp_folder() -> PathBuf {
    let create = || create_sandbox_temp_folder(&std::env::temp_dir());
    #[cfg(not(test))]
    {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(create).clone()
    }
    // Each test has its own, deleted when it ends.
    #[cfg(test)]
    {
        thread_local!(static DIR: std::cell::OnceCell<PathBuf> = const { std::cell::OnceCell::new() });
        DIR.with(|dir| {
            dir.get_or_init(|| {
                let dir = create();
                sharex_test_support::delete_after_test(&dir);
                dir
            })
            .clone()
        })
    }
}

fn create_sandbox_temp_folder(base: &std::path::Path) -> PathBuf {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher as _;

    let pid = std::process::id();
    for attempt in 0..32u32 {
        let nonce = RandomState::new().hash_one((pid, attempt));
        let candidate = base.join(format!("sharex-sandbox-{pid}-{nonce:016x}"));
        match crate::sys::create_new_dir_owner_only(&candidate) {
            Ok(()) => return candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if sharex_core::sys::create_dir_all_owner_only(base).is_ok()
                    && crate::sys::create_new_dir_owner_only(&candidate).is_ok()
                {
                    return candidate;
                }
                log::warn!("cannot create sandbox temp directory {}: {e}", candidate.display());
                break;
            }
            Err(e) => {
                log::warn!("cannot create sandbox temp directory {}: {e}", candidate.display());
                break;
            }
        }
    }
    let nonce = RandomState::new().hash_one((pid, u32::MAX));
    base.join(format!("sharex-sandbox-{pid}-{nonce:016x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_save_names_the_anti_virus() {
        let denied = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied)).context("replacing ApplicationConfig.json");
        let hint = save_failure_message(&denied);
        assert!(hint.contains("anti-virus"), "{hint}");
        let other = anyhow::anyhow!("the disk is full");
        assert_eq!(save_failure_message(&other), "the disk is full");
    }

    #[cfg(unix)]
    #[test]
    fn save_writes_application_and_hotkey_configs_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = sharex_test_support::temp_dir("app-state-private");

        let paths = AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false };
        let app_cfg = paths.application_config_file();
        let hk_cfg = paths.hotkeys_config_file("");
        std::fs::write(&app_cfg, "{}").unwrap();
        std::fs::write(&hk_cfg, "{}").unwrap();
        std::fs::set_permissions(&app_cfg, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&hk_cfg, std::fs::Permissions::from_mode(0o644)).unwrap();

        let mut state = AppState::load(paths);
        state.save();

        let app_mode = std::fs::metadata(&app_cfg).unwrap().permissions().mode() & 0o777;
        let hk_mode = std::fs::metadata(&hk_cfg).unwrap().permissions().mode() & 0o777;
        assert_eq!(app_mode, 0o600, "ApplicationConfig.json must be owner-only");
        assert_eq!(hk_mode, 0o600, "HotkeysConfig.json must be owner-only");
    }

    #[test]
    fn loading_settings_an_older_sharex_saved_upgrades_them() {
        let dir = sharex_test_support::temp_dir("app-state-upgrade");
        let paths = AppPaths { personal_folder: dir.clone(), portable: false, sandbox: true };
        std::fs::write(paths.application_config_file(), r#"{"ApplicationVersion":"16.0.0","CheckPreReleaseUpdates":true}"#).unwrap();
        std::fs::write(
            paths.uploaders_config_file("", false),
            r#"{"CustomUploadersList":[{"Version":"13.0.0","Name":"Old","DestinationType":"ImageUploader","RequestURL":"https://example.com/up?key=1","URL":"$json:url$"}]}"#,
        )
        .unwrap();

        let state = AppState::load(paths);
        assert_eq!(state.config.update_channel, sharex_core::enums::UpdateChannel::PreRelease);
        let item = &state.uploaders.custom_uploaders_list[0];
        assert_eq!(item.request_url, "https://example.com/up");
        assert_eq!(item.url, "{json:url}");
    }

    #[test]
    fn save_uploaders_records_save_failure_on_error() {
        let dir = sharex_test_support::temp_dir("app-state-uploaders-err");

        let paths = AppPaths { personal_folder: dir.clone(), portable: false, sandbox: false };
        let mut state = AppState::load(paths.clone());
        // Make the target UploadersConfig path a directory so saving fails cleanly.
        let uploaders_path = paths.uploaders_config_file("", false);
        std::fs::create_dir_all(&uploaders_path).unwrap();

        state.save_uploaders();
        assert!(state.save_failure.is_some(), "expected save_uploaders failure to surface");

    }

    #[test]
    fn sandbox_load_and_save_write_nothing_to_personal_folder() {
        let base = sharex_test_support::temp_path("app-state-sandbox");
        let personal = base.join("ShareX");
        let paths = AppPaths { personal_folder: personal.clone(), portable: false, sandbox: true };

        let mut state = AppState::load(paths);
        state.paths.create_folders(&state.screenshots_folder());
        state.save();
        state.save_uploaders();
        assert_eq!(state.paths.log_file(), None);
        assert_eq!(state.paths.sftp_known_hosts_file(), None);
        assert!(!personal.exists(), "sandbox mode must not create {}", personal.display());
    }

    #[test]
    fn sandbox_temp_folder_uses_unguessable_owner_only_directory() {
        let base = sharex_test_support::temp_dir("sandbox-temp");

        let dir_a = create_sandbox_temp_folder(&base);
        let dir_b = create_sandbox_temp_folder(&base);
        assert_ne!(dir_a, dir_b, "each allocation must pick an unguessable random suffix");
        let name = dir_a.file_name().unwrap().to_string_lossy();
        let prefix = format!("sharex-sandbox-{}-", std::process::id());
        let suffix = name.strip_prefix(&prefix).expect("expected sharex-sandbox-<pid>-<hex>");
        assert_eq!(suffix.len(), 16);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()), "{suffix}");
        assert!(dir_a.is_dir());

        // The same directory across calls.
        assert_eq!(sandbox_temp_folder(), sandbox_temp_folder());
        assert!(sandbox_temp_folder().is_dir());

        // Atomic creation refuses pre-existing directories and symlinks.
        let existing_err = crate::sys::create_new_dir_owner_only(&dir_a).unwrap_err();
        assert_eq!(existing_err.kind(), std::io::ErrorKind::AlreadyExists);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let meta = std::fs::symlink_metadata(&dir_a).unwrap();
            assert!(!meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o700, "sandbox temp dir must be owner-only (0700)");

            let link = base.join("precreated-link");
            std::os::unix::fs::symlink(&dir_a, &link).unwrap();
            let link_err = crate::sys::create_new_dir_owner_only(&link).unwrap_err();
            assert_eq!(link_err.kind(), std::io::ErrorKind::AlreadyExists);
        }

    }
}
