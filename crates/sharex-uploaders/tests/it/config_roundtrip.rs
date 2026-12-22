//! A ShareX `UploadersConfig.json` reads and writes back unchanged.

#[test]
fn reference_config_round_trips() {
    let text = include_str!("../fixtures/UploadersConfig.json");
    let original: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
    let config: sharex_uploaders::UploadersConfig = serde_json::from_value(original.clone()).unwrap();
    let written = serde_json::to_value(&config).unwrap();
    let (a, b) = (original.as_object().unwrap(), written.as_object().unwrap());
    for (k, v) in a {
        assert_eq!(Some(v), b.get(k), "{k}");
    }
    assert_eq!(a.len(), b.len());
}

// SC-01 / SC-02: ShareX 18 files as C# writes them (UTF-8 BOM, CRLF, PascalCase, nulls, inline credentials, fields this
// port does not model) load and write back to the same JSON, so C# ShareX can keep using the folder.

use crate::support::assert_same;
use serde_json::Value;
use sharex_core::settings::{ApplicationConfig, HotkeysConfig};
use sharex_uploaders::custom::CustomUploaderItem;
use sharex_uploaders::oauth::legacy_file_guard;

pub const APPLICATION_CONFIG: &str = include_str!("../fixtures/ApplicationConfig.json");
pub const HOTKEYS_CONFIG: &str = include_str!("../fixtures/HotkeysConfig.json");
pub const UPLOADERS_ACCOUNTS: &str = include_str!("../fixtures/UploadersConfig.accounts.json");
pub const SXCU: &str = include_str!("../fixtures/Hosted.sxcu");

fn value(text: &str) -> Value {
    assert!(text.starts_with('\u{feff}'), "fixture lost its UTF-8 BOM");
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap()
}

// `RecentEffects` and `FavoriteEffects` were added to the fixture's `ImageEditorOptions` to match
// the current legacy C# writer (legacy/ShareX.ImageEditor/Integration/ImageEditorOptions.cs),
// which the Rust `EditorOptions` port mirrors. Likewise the top-level `ClipboardContentFormats`
// (an empty list): the clipboard formats page (PR #372) added it to the Rust port, and the legacy
// writer (legacy/ShareX/ApplicationConfig.cs) writes it on every save. `QuickTaskPresets` (the C# default presets)
// was added when the Quick task menu (#23) made it a typed field; the legacy writer writes it on every save too.
// `ImageEffectPresets`, `CaptureSettings.FFmpegOptions`, the `CaptureSettings.ScreenRecord*` options, and
// `ScreenRecordRegion` were added as those fields became typed on the Rust structs, matching the C# writer.
#[test]
fn application_config_fixture_round_trips_with_unknown_fields() {
    let original = value(APPLICATION_CONFIG);
    let config: ApplicationConfig = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(config.default_task_settings.image_destination, "Dropbox");
    assert_eq!(config.application_version, "18.0.1");
    assert!(config.other.contains_key("ProxySettings"), "unmodelled top-level field was dropped on load");
    // `BrowserPath` null is kept as null on save (C# writes null until it is set).
    assert_same("ApplicationConfig.json", &original, &serde_json::to_value(&config).unwrap());
}

#[test]
fn hotkeys_config_fixture_round_trips_with_per_hotkey_task_settings() {
    let original = value(HOTKEYS_CONFIG);
    let config: HotkeysConfig = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(config.hotkeys.len(), 8);
    assert!(!config.hotkeys[1].task_settings.use_default_destinations);
    assert_eq!(config.hotkeys[2].task_settings.image_destination, "AmazonS3");
    assert!(config.hotkeys[2].task_settings.override_custom_uploader);
    assert_same("HotkeysConfig.json", &original, &serde_json::to_value(&config).unwrap());
}

#[test]
fn populated_uploaders_config_round_trips_with_inline_credentials() {
    let original = value(UPLOADERS_ACCOUNTS);
    let config: sharex_uploaders::UploadersConfig = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(config.custom_uploaders_list.len(), 2);
    assert_eq!(config.localhost_account_list.len(), 1);
    assert!(config.other.contains_key("FutureUploadersSetting"));
    // The legacy file is written with its credentials, as C# ShareX does (SC-01).
    let written = {
        let _guard = legacy_file_guard();
        serde_json::to_value(&config).unwrap()
    };
    // `OAuth2Token.scope` is null when the token endpoint sent none, and stays null on save.
    assert_same("UploadersConfig.accounts.json", &original, &written);
}

#[test]
fn sxcu_fixture_round_trips() {
    let item = CustomUploaderItem::from_json(SXCU).unwrap();
    assert_eq!(item.name, "Example image host");
    let written: Value = serde_json::from_str(&item.to_json()).unwrap();
    assert_same("Hosted.sxcu", &value(SXCU), &written);
}
