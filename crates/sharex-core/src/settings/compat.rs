//! `SettingManager.ApplicationConfigBackwardCompatibilityTasks` and `HotkeysConfigBackwardCompatibilityTasks`: what
//! ShareX changes in the settings it has just loaded, for the `DisableUpload` policy and for settings an older ShareX
//! saved.

use super::{ApplicationConfig, HotkeysConfig, ScrollingCaptureOptions, TaskSettings, SHAREX_VERSION};
use crate::enums::{AfterCaptureTasks, UpdateChannel};
use std::cmp::Ordering;

/// `Helpers.CompareVersion`: `a.b.c.d` versions compared part by part, a missing or unreadable part counting as 0.
pub fn compare_version(a: &str, b: &str) -> Ordering {
    let parse = |v: &str| v.split('.').map(|p| p.trim().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (a, b) = (parse(a), parse(b));
    (0..a.len().max(b.len())).map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// `SettingsBase.IsUpgradeFrom`: the settings were saved by a ShareX older than this one (`IsUpgrade`), at `version`
/// or before. Settings with no `ApplicationVersion` are a first run, not an upgrade.
pub fn is_upgrade_from(saved_version: &str, version: &str) -> bool {
    !saved_version.is_empty() && compare_version(saved_version, SHAREX_VERSION).is_lt() && compare_version(saved_version, version).is_le()
}

/// `ApplicationConfigBackwardCompatibilityTasks`. `upload_disabled` is the `DisableUpload` system policy
/// (`SystemOptions.DisableUpload`); the upgrades follow the settings' own `ApplicationVersion`.
pub fn application_config(config: &mut ApplicationConfig, upload_disabled: bool) {
    if upload_disabled {
        config.default_task_settings.after_capture_job.set(AfterCaptureTasks::UploadImageToHost, false);
    }
    // 14.1.2 turned on `OverrideCLIPath` for a 32-bit system with an FFmpeg path; this port runs on 64-bit only.
    let saved = config.application_version.clone();
    if is_upgrade_from(&saved, "15.0.1") {
        upgrade_capture_from_15_0_1(&mut config.default_task_settings);
    }
    if is_upgrade_from(&saved, "16.0.2") && config.other_bool("CheckPreReleaseUpdates", false) {
        config.update_channel = UpdateChannel::PreRelease;
    }
}

/// `HotkeysConfigBackwardCompatibilityTasks`, for settings whose application settings were saved by
/// `application_version` (it checks `Settings.IsUpgradeFrom`, not the hotkey file's own version).
pub fn hotkeys_config(hotkeys: &mut HotkeysConfig, application_version: &str, upload_disabled: bool) {
    for task in hotkeys.hotkeys.iter_mut().map(|h| &mut h.task_settings) {
        if upload_disabled {
            task.after_capture_job.set(AfterCaptureTasks::UploadImageToHost, false);
        }
        if is_upgrade_from(application_version, "15.0.1") {
            upgrade_capture_from_15_0_1(task);
        }
    }
}

/// 15.0.1: the scrolling capture options start again from their defaults. Task settings that use the defaults have no
/// capture settings to change.
fn upgrade_capture_from_15_0_1(task: &mut TaskSettings) {
    if let Some(capture) = task.capture_settings.as_mut() {
        capture.scrolling_capture_options = ScrollingCaptureOptions::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{HotkeySettings, TaskSettingsCapture};

    #[test]
    fn versions_compare_part_by_part() {
        assert_eq!(compare_version("15.0.1", "15.0.1"), Ordering::Equal);
        assert_eq!(compare_version("15.0", "15.0.0.0"), Ordering::Equal);
        assert_eq!(compare_version("9.9.9", "15.0.1"), Ordering::Less);
        assert_eq!(compare_version("16.0.10", "16.0.2"), Ordering::Greater);
    }

    #[test]
    fn an_upgrade_needs_an_older_saved_version() {
        assert!(is_upgrade_from("15.0.0", "15.0.1"));
        assert!(is_upgrade_from("15.0.1", "15.0.1"));
        assert!(!is_upgrade_from("15.0.2", "15.0.1"));
        // A first run, and settings from this version or a newer one, are not upgrades.
        assert!(!is_upgrade_from("", "15.0.1"));
        assert!(!is_upgrade_from(SHAREX_VERSION, "99.0.0"));
        assert!(!is_upgrade_from("99.0.0", "99.0.0"));
    }

    fn old_capture() -> TaskSettingsCapture {
        let mut capture = TaskSettingsCapture::default();
        capture.scrolling_capture_options.scroll_amount = 9;
        capture
    }

    #[test]
    fn settings_from_15_0_1_reset_scrolling_capture() {
        let mut config = ApplicationConfig { application_version: "15.0.1".into(), ..Default::default() };
        config.default_task_settings.capture_settings = Some(old_capture());
        application_config(&mut config, false);
        let capture = config.default_task_settings.capture_settings.as_ref().unwrap();
        assert_eq!(capture.scrolling_capture_options, ScrollingCaptureOptions::default());

        let mut hotkey = HotkeySettings::default();
        hotkey.task_settings.capture_settings = Some(old_capture());
        let mut hotkeys = HotkeysConfig { hotkeys: vec![hotkey], ..Default::default() };
        hotkeys_config(&mut hotkeys, "14.0.0", false);
        assert_eq!(hotkeys.hotkeys[0].task_settings.capture_settings.as_ref().unwrap().scrolling_capture_options.scroll_amount, ScrollingCaptureOptions::default().scroll_amount);

        // Newer settings keep theirs.
        let mut config = ApplicationConfig { application_version: "15.0.2".into(), ..Default::default() };
        config.default_task_settings.capture_settings = Some(old_capture());
        application_config(&mut config, false);
        let capture = config.default_task_settings.capture_settings.as_ref().unwrap();
        assert_eq!(capture.scrolling_capture_options.scroll_amount, 9);
    }

    #[test]
    fn pre_release_updates_from_16_0_2_become_the_pre_release_channel() {
        let mut config: ApplicationConfig = serde_json::from_str(r#"{"ApplicationVersion":"16.0.2","CheckPreReleaseUpdates":true}"#).unwrap();
        application_config(&mut config, false);
        assert_eq!(config.update_channel, UpdateChannel::PreRelease);

        let mut config: ApplicationConfig = serde_json::from_str(r#"{"ApplicationVersion":"16.1.0","CheckPreReleaseUpdates":true}"#).unwrap();
        application_config(&mut config, false);
        assert_eq!(config.update_channel, UpdateChannel::Release);
    }

    #[test]
    fn the_disable_upload_policy_takes_upload_out_of_every_after_capture_job() {
        let upload = AfterCaptureTasks::CopyImageToClipboard | AfterCaptureTasks::UploadImageToHost;
        let mut config = ApplicationConfig { application_version: SHAREX_VERSION.into(), ..Default::default() };
        config.default_task_settings.after_capture_job = upload;
        let mut hotkey = HotkeySettings::default();
        hotkey.task_settings.after_capture_job = upload;
        let mut hotkeys = HotkeysConfig { hotkeys: vec![hotkey], ..Default::default() };

        application_config(&mut config.clone(), false);
        hotkeys_config(&mut hotkeys.clone(), SHAREX_VERSION, false);
        assert_eq!(config.default_task_settings.after_capture_job, upload);

        application_config(&mut config, true);
        hotkeys_config(&mut hotkeys, SHAREX_VERSION, true);
        assert_eq!(config.default_task_settings.after_capture_job, AfterCaptureTasks::CopyImageToClipboard);
        assert_eq!(hotkeys.hotkeys[0].task_settings.after_capture_job, AfterCaptureTasks::CopyImageToClipboard);
    }
}
