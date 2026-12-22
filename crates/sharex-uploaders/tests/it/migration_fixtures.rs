//! SC-01 / SC-02: migrating the ShareX 18 fixtures never touches the legacy `UploadersConfig.json`, never puts a
//! credential in the routes table, and reports what it created.

use crate::support::assert_same;
use serde_json::Value;
use sharex_core::settings::{ApplicationConfig, HotkeysConfig};
use sharex_uploaders::UploadersConfig;
use sharex_uploaders::instances::{apply_hotkey_overrides, install_migrated_table, has_inline_secrets, migrate_from_legacy_with_secrets, MigrationResult};
use sharex_uploaders::oauth::legacy_file_guard;
use sharex_uploaders::oauth::secrets::MemorySecretStore;

const APPLICATION: &str = include_str!("../fixtures/ApplicationConfig.json");
const HOTKEYS: &str = include_str!("../fixtures/HotkeysConfig.json");
const UPLOADERS: &[(&str, &str)] = &[
    ("UploadersConfig.json", include_str!("../fixtures/UploadersConfig.json")),
    ("UploadersConfig.accounts.json", include_str!("../fixtures/UploadersConfig.accounts.json")),
];

const FAKE_SECRETS: &[&str] = &[
    "FAKE-ACCESS-TOKEN",
    "FAKE-REFRESH-TOKEN",
    "FAKE-DROPBOX-CLIENT-SECRET",
    "FAKE-IMGUR-SECRET",
    "FAKE-IMGUR-ACCESS",
    "FAKE-S3-SECRET-ACCESS-KEY",
    "FAKE-SHARE-PASSWORD",
    "FAKE-CUSTOM-BEARER",
    "FAKE-PROXY-PASSWORD",
];

fn parse(text: &str) -> Value {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap()
}

fn load(uploaders: &str) -> (ApplicationConfig, HotkeysConfig, UploadersConfig, Value) {
    let original = parse(uploaders);
    (
        serde_json::from_value(parse(APPLICATION)).unwrap(),
        serde_json::from_value(parse(HOTKEYS)).unwrap(),
        serde_json::from_value(original.clone()).unwrap(),
        original,
    )
}

fn legacy_json(uploaders: &UploadersConfig) -> Value {
    // The legacy file is written with its credentials, as C# ShareX does.
    let _guard = legacy_file_guard();
    serde_json::to_value(uploaders).unwrap()
}

#[test]
fn migration_leaves_the_legacy_uploaders_config_unchanged() {
    for (name, text) in UPLOADERS {
        let (app, hotkeys, uploaders, original) = load(text);
        let before = legacy_json(&uploaders);
        let store = MemorySecretStore::new();
        let _ = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&store));
        let after = legacy_json(&uploaders);
        assert_eq!(before, after, "{name} changed by migration");
        // The credentials are still in the legacy file for C# ShareX.
        let credentials = after.to_string();
        assert_eq!(credentials.contains("FAKE-ACCESS-TOKEN"), original.to_string().contains("FAKE-ACCESS-TOKEN"), "{name}");
    }
}

#[test]
fn migrated_table_holds_no_credentials() {
    for (name, text) in UPLOADERS {
        let (app, hotkeys, uploaders, _) = load(text);
        let store = MemorySecretStore::new();
        let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&store));
        let json = serde_json::to_string(&migrated.table).unwrap();
        for secret in FAKE_SECRETS {
            assert!(!json.contains(secret), "{name}: '{secret}' is in the routes table");
        }
        assert!(migrated.table.instances.iter().all(|i| !has_inline_secrets(&i.settings)), "{name}");
    }
}

/// A summary line without the generated instance id.
fn without_id(line: &str) -> String {
    match line.rfind(" (") {
        Some(i) if line.ends_with(')') => line[..i].to_string(),
        _ => line.to_string(),
    }
}

#[test]
fn migration_report_lists_the_expected_instances_and_routes() {
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    let store = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&store));
    let report = &migrated.report;
    let instances: Vec<String> = report.created_instances.iter().map(|l| without_id(l)).collect();
    assert_eq!(
        instances,
        [
            "My text host [CustomUploader]",
            "My image host [CustomUploader]",
            "NAS share [SharedFolder]",
            "Web server [FTP]",
            "FTP account 2 [FTP]",
            "Imgur [Imgur]",
            "Dropbox [Dropbox]",
            "Amazon S3 [AmazonS3]",
            "Pastebin [Pastebin]",
        ]
    );
    assert_eq!(report.created_routes, ["Images -> Dropbox", "Text -> My text host", "Other files -> NAS share"]);
    assert_eq!(
        report.hotkey_overrides,
        [
            "Hotkey #1 (RectangleRegion): 3 override(s)",
            "Hotkey #2 (RectangleRegion): 1 override(s)",
            "Hotkey #3 (ScreenRecorder): 1 override(s)",
            "Hotkey #5 (FileUpload): 3 override(s)",
            "Hotkey #6 (RectangleRegion): 2 override(s)",
            "Hotkey #7 (UploadText): 1 override(s)",
        ]
    );
    assert_eq!(report.unmapped, [
            "Hotkey #7: URL shortener override (YOURLS) is not a destination route; it stays in the hotkey's task settings.",
            "Hotkey #7: URL sharing service override (Reddit) is not a destination route; it stays in the hotkey's task settings.",
            "Hotkey #7: screenshots folder override is not a destination route; it stays in the hotkey's task settings.",
        ]);
    let summary = report.format_summary();
    assert!(summary.starts_with("Instances created (9):\n"), "{summary}");
    assert!(summary.contains("Routes created (3):\n  - Images -> Dropbox\n"), "{summary}");
    assert!(summary.contains("Hotkey route overrides (6):\n"), "{summary}");
    assert!(summary.contains("Hotkey #7: URL shortener override (YOURLS) is not a destination route"), "{summary}");
    assert!(!summary.contains("C:\\Users"), "{summary}");
    // Every instance holds its credentials in the store, none inline.
    for inst in migrated.table.instances.iter().filter(|i| matches!(i.uploader.as_str(), "AmazonS3" | "Dropbox" | "SharedFolder")) {
        assert!(inst.secret_ref.is_some(), "{} has no secret_ref", inst.name);
    }
}

#[test]
fn the_plain_reference_config_migrates_without_instances_of_its_own() {
    // No custom uploaders or shared folders: only the destinations the hotkeys and defaults name get an instance.
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[0].1);
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.report.created_instances.iter().all(|l| !l.contains("[CustomUploader]") && !l.contains("[SharedFolder]")));
}

// SC-02: hotkeys that carry their own destinations, as ShareX 18 HotkeysConfig.json has them
// (Hotkeys #5-#7: Imgur images, a Dropbox file destination, custom uploader index 1, a Pastebin
// text destination, and a shortener / FTP / screenshots-folder override).

#[test]
fn hotkeys_fixture_with_destination_overrides_round_trips() {
    assert!(HOTKEYS.starts_with('\u{feff}'), "fixture lost its UTF-8 BOM");
    let original = parse(HOTKEYS);
    let config: HotkeysConfig = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(config.hotkeys.len(), 8);
    let hk5 = &config.hotkeys[5].task_settings;
    assert!(!hk5.use_default_destinations);
    assert_eq!(hk5.image_destination, "Imgur");
    assert_eq!(hk5.file_destination, "Dropbox");
    let hk6 = &config.hotkeys[6].task_settings;
    assert!(!hk6.use_default_destinations);
    assert_eq!(hk6.image_destination, "CustomImageUploader");
    assert!(hk6.override_custom_uploader);
    assert_eq!(hk6.custom_uploader_index, 1);
    let hk7 = &config.hotkeys[7].task_settings;
    assert!(!hk7.use_default_destinations);
    assert_eq!(hk7.text_destination, "Pastebin");
    assert_eq!(hk7.url_shortener_destination, "YOURLS");
    assert_eq!(hk7.url_sharing_service_destination, "Reddit");
    assert!(hk7.override_ftp);
    assert_eq!(hk7.ftp_index, 0);
    assert!(hk7.override_screenshots_folder);
    assert_eq!(hk7.screenshots_folder, "C:\\Users\\mike\\Pictures\\ShareXHotkey");
    assert_same("HotkeysConfig.json", &original, &serde_json::to_value(&config).unwrap());
}

/// One line per route override a hotkey created, with the target instance's name instead of its
/// generated id: `Hotkey #5: Premade:Images -> Imgur`.
fn override_lines(migrated: &MigrationResult) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, overrides) in &migrated.hotkey_route_overrides {
        for o in overrides {
            let name = o
                .instance_id
                .as_deref()
                .and_then(|id| migrated.table.instances.iter().find(|i| i.id == id))
                .map(|i| i.name.as_str())
                .unwrap_or("?");
            out.push(format!("Hotkey #{idx}: {} -> {name}", o.file_type));
        }
    }
    out
}

#[test]
fn per_hotkey_destinations_migrate_to_named_route_overrides() {
    // The populated config: default routes are Images -> Dropbox, Text -> My text host,
    // Other files -> NAS share. Every hotkey below carries its own destinations instead, and each
    // one becomes a route override naming the instance it resolved to.
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert_eq!(
        override_lines(&migrated),
        [
            "Hotkey #1: Premade:Images -> Imgur",
            "Hotkey #1: Premade:Text -> Pastebin",
            "Hotkey #1: Premade:OtherFiles -> Dropbox",
            "Hotkey #2: Premade:Images -> Amazon S3",
            "Hotkey #3: Premade:Text -> Pastebin",
            "Hotkey #5: Premade:Images -> Imgur",
            "Hotkey #5: Premade:Text -> Pastebin",
            "Hotkey #5: Premade:OtherFiles -> Dropbox",
            "Hotkey #6: Premade:Images -> My image host",
            "Hotkey #6: Premade:Text -> Pastebin",
            "Hotkey #7: Premade:Text -> Pastebin",
        ]
    );
}

#[test]
fn migration_maps_only_the_three_file_type_destinations_of_a_hotkey() {
    // Hotkey #7 overrides its URL shortener ("YOURLS" against the default "BITLY"), its sharing
    // service ("Reddit" against "Email"), its FTP account and its screenshots folder. The routes
    // model has no such targets and R008 is silent on them, so migration maps only the
    // Images/Text/OtherFiles destinations, creates no route override for the rest, and reports each
    // one as unmapped. The legacy TaskSettings keep the values for the app to read.
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let hk7 = &hotkeys.hotkeys[7].task_settings;
    assert_ne!(app.default_task_settings.url_shortener_destination, hk7.url_shortener_destination);
    assert_ne!(app.default_task_settings.url_sharing_service_destination, hk7.url_sharing_service_destination);
    assert!(!hk7.use_default_after_upload_job);
    assert_eq!(
        serde_json::to_value(hk7.after_upload_job).unwrap(),
        Value::String("UseURLShortener, CopyURLToClipboard".into())
    );
    assert!(hk7.override_ftp);
    assert!(hk7.override_screenshots_folder);
    // The only override Hotkey #7 gets is its Text route.
    assert_eq!(override_lines(&migrated).iter().filter(|l| l.starts_with("Hotkey #7")).count(), 1);
    assert!(migrated.hotkey_route_overrides.iter().all(|(_, ovs)| ovs
        .iter()
        .all(|o| matches!(o.file_type.as_str(), "Premade:Images" | "Premade:Text" | "Premade:OtherFiles"))));
    assert_eq!(
        migrated.report.unmapped,
        ["Hotkey #7: URL shortener override (YOURLS) is not a destination route; it stays in the hotkey's task settings.",
         "Hotkey #7: URL sharing service override (Reddit) is not a destination route; it stays in the hotkey's task settings.",
         "Hotkey #7: screenshots folder override is not a destination route; it stays in the hotkey's task settings."]
    );
}

#[test]
fn a_hotkey_with_an_ftp_override_that_no_destination_uses_or_a_folder_override_gets_no_route_override() {
    let (mut app, mut hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    app.default_task_settings.url_shortener_destination = "BITLY".into();
    app.default_task_settings.url_sharing_service_destination = "Email".into();
    hotkeys.hotkeys.truncate(1);
    {
        let ts = &mut hotkeys.hotkeys[0].task_settings;
        ts.use_default_destinations = true;
        ts.override_custom_uploader = false;
        // Ignored while UseDefaultDestinations is true (TaskSettings.GetSafeTaskSettings).
        ts.url_shortener_destination = "YOURLS".into();
        ts.url_sharing_service_destination = "Reddit".into();
        ts.override_ftp = true;
        ts.ftp_index = 2;
        ts.override_screenshots_folder = true;
        ts.screenshots_folder = "D:\\Shots".into();
    }
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.hotkey_route_overrides.is_empty());
    assert_eq!(
        migrated.report.unmapped,
        ["Hotkey #0: screenshots folder override is not a destination route; it stays in the hotkey's task settings."]
    );
    // An enabled folder override with an empty path does nothing in ShareX (TaskHelpers.GetScreenshotsFolder).
    {
        let ts = &mut hotkeys.hotkeys[0].task_settings;
        ts.override_ftp = false;
        ts.screenshots_folder.clear();
    }
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.hotkey_route_overrides.is_empty());
    assert!(migrated.report.unmapped.is_empty(), "{:?}", migrated.report.unmapped);
}

#[test]
fn per_hotkey_overrides_fall_back_when_the_config_lacks_the_accounts() {
    // The plain reference config has no custom uploaders and no shared folders. The same hotkeys
    // then resolve their Custom*Uploader and SharedFolder destinations out of range: each is
    // reported unmapped and falls back to the default route instead of creating an instance.
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[0].1);
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated
        .report
        .unmapped
        .iter()
        .any(|l| l.contains("Hotkey #6 Images: custom uploader index 1 is out of range (0 configured)")));
    assert!(migrated
        .report
        .unmapped
        .iter()
        .any(|l| l.contains("Hotkey #7 Other files: Shared folder index 0 is out of range (0 configured)")));
    let lines = override_lines(&migrated);
    // Hotkey #6's custom uploader index is out of range, so its Images route falls back to the
    // default; its Text route still points at Pastebin.
    assert!(!lines.iter().any(|l| l.starts_with("Hotkey #6: Premade:Images")));
    assert!(lines.contains(&"Hotkey #6: Premade:Text -> Pastebin".to_string()));
    assert!(lines.contains(&"Hotkey #5: Premade:Images -> Imgur".to_string()));
    assert!(lines.contains(&"Hotkey #5: Premade:Text -> Pastebin".to_string()));
    assert!(lines.contains(&"Hotkey #7: Premade:Text -> Pastebin".to_string()));
}

#[test]
fn shortener_and_sharing_service_equal_to_the_default_are_not_reported() {
    let (app, mut hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    hotkeys.hotkeys.truncate(1);
    {
        let ts = &mut hotkeys.hotkeys[0].task_settings;
        ts.use_default_destinations = false;
        ts.url_shortener_destination = app.default_task_settings.url_shortener_destination.clone();
        ts.url_sharing_service_destination = app.default_task_settings.url_sharing_service_destination.clone();
    }
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.report.unmapped.is_empty(), "{:?}", migrated.report.unmapped);
}

#[test]
fn a_stale_sharing_service_with_default_destinations_is_not_reported() {
    let (app, mut hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    hotkeys.hotkeys.truncate(1);
    {
        let ts = &mut hotkeys.hotkeys[0].task_settings;
        ts.use_default_destinations = true;
        ts.url_sharing_service_destination = "Reddit".into();
    }
    assert_ne!(app.default_task_settings.url_sharing_service_destination, "Reddit");
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.report.unmapped.is_empty(), "{:?}", migrated.report.unmapped);
}

#[test]
fn the_fixtures_saved_extension_lists_equal_the_premade_lists_so_no_extension_type_is_added() {
    // ApplicationConfig.json says ApplicationVersion 18.0.1, but ShareX routes by the SAVED
    // AdvancedSettings.ImageExtensions / TextExtensions (TaskHelpers.FindDataType), and the fixture's saved lists are
    // the 22.4.0 lists (webp is an image, tif is not, the version says nothing). They equal the premade lists, so
    // migration adds no custom file type: .webp -> Images and .tif -> Other files, as ShareX does for this file.
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    assert_eq!(app.application_version, "18.0.1");
    let adv = app.default_task_settings.advanced();
    assert!(adv.image_extensions.iter().any(|e| e == "webp"));
    assert!(!adv.image_extensions.iter().any(|e| e == "tif"));
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert!(migrated.table.custom_file_types.is_empty(), "{:?}", migrated.table.custom_file_types);
    assert_eq!(migrated.report.created_routes.len(), 3);
}

/// A hand-written ShareX 18 `HotkeysConfig` with one hotkey that overrides its shortener, sharing service, FTP
/// account and screenshots folder, with `UseDefaultDestinations` as given.
fn single_override_hotkey(use_default_destinations: bool) -> HotkeysConfig {
    serde_json::from_value(serde_json::json!({
        "Hotkeys": [{
            "HotkeyInfo": { "Hotkey": "None" },
            "TaskSettings": {
                "Job": "PrintScreen",
                "UseDefaultDestinations": use_default_destinations,
                "URLShortenerDestination": "YOURLS",
                "URLSharingServiceDestination": "Reddit",
                "OverrideFTP": true,
                "FTPIndex": 1,
                "OverrideScreenshotsFolder": true,
                "ScreenshotsFolder": "D:\\Shots"
            }
        }]
    }))
    .unwrap()
}

#[test]
fn the_hotkey_overrides_without_a_route_are_reported_and_none_dropped_from_the_settings() {
    let (mut app, _, uploaders, _) = load(UPLOADERS[1].1);
    app.default_task_settings.url_shortener_destination = "BITLY".into();
    app.default_task_settings.url_sharing_service_destination = "Email".into();
    let hotkeys = single_override_hotkey(false);
    let before = serde_json::to_value(&hotkeys).unwrap();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    assert_eq!(migrated.report.unmapped.iter().filter(|l| l.starts_with("Hotkey #0:")).count(), 3);
    for needle in ["URL shortener override (YOURLS)", "URL sharing service override (Reddit)", "screenshots folder override"] {
        assert!(migrated.report.unmapped.iter().any(|l| l.starts_with("Hotkey #0:") && l.contains(needle)), "{needle}");
    }
    // SC-01: the values stay in the hotkey's task settings, untouched.
    assert_eq!(serde_json::to_value(&hotkeys).unwrap(), before);
    let ts = &hotkeys.hotkeys[0].task_settings;
    assert_eq!(
        (ts.url_shortener_destination.as_str(), ts.url_sharing_service_destination.as_str(), ts.ftp_index, ts.screenshots_folder.as_str()),
        ("YOURLS", "Reddit", 1, "D:\\Shots")
    );
    // With the destinations left at the defaults, the shortener and sharing service do not apply (C# GetSafeTaskSettings),
    // so only the folder override is listed (the FTP override is a route override when a destination is FTP).
    let migrated = migrate_from_legacy_with_secrets(&app, &single_override_hotkey(true), &uploaders, Some(&MemorySecretStore::new()));
    let notes = &migrated.report.unmapped;
    assert!(notes.iter().any(|l| l.contains("screenshots folder override")), "{notes:?}");
    assert!(!notes.iter().any(|l| l.contains("FTP account override")), "{notes:?}");
    assert!(!notes.iter().any(|l| l.contains("shortener") || l.contains("sharing service")), "{notes:?}");
}

#[test]
fn migration_is_deterministic_apart_from_generated_ids() {
    let (app, hotkeys, uploaders, original) = load(UPLOADERS[1].1);
    let run = || migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let (a, b) = (run(), run());
    let ids = |m: &MigrationResult| m.report.created_instances.iter().map(|l| without_id(l)).collect::<Vec<_>>();
    assert_eq!(ids(&a), ids(&b));
    // No instance twice under the same name within one run.
    let mut names: Vec<&str> = a.table.instances.iter().map(|i| i.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), a.table.instances.len());
    assert_eq!(a.table.routes.len(), b.table.routes.len());
    assert_eq!(a.table.custom_file_types.len(), b.table.custom_file_types.len());
    assert_eq!(override_lines(&a), override_lines(&b));
    assert_eq!(a.report.unmapped, b.report.unmapped);
    assert_eq!(a.report.created_routes, b.report.created_routes);
    assert_eq!(a.report.hotkey_overrides, b.report.hotkey_overrides);
    // The legacy settings the migration read are unchanged.
    assert_same("UploadersConfig.json", &original, &legacy_json(&uploaders));
}

fn imgur_hotkey(use_default_destinations: bool) -> HotkeysConfig {
    serde_json::from_value(serde_json::json!({
        "Hotkeys": [
            { "HotkeyInfo": { "Hotkey": "None" }, "TaskSettings": { "Job": "PrintScreen", "UseDefaultDestinations": use_default_destinations, "ImageDestination": "Imgur" } },
            { "HotkeyInfo": { "Hotkey": "None" }, "TaskSettings": { "Job": "FullScreen" } }
        ]
    }))
    .unwrap()
}

#[test]
fn applying_a_migration_makes_the_hotkey_upload_to_its_own_destination() {
    use sharex_uploaders::{DataKind, Destinations, RouteOutcome, resolve_upload_route_for_task};
    let (app, _, uploaders, _) = load(UPLOADERS[1].1);
    let mut hotkeys = imgur_hotkey(false);
    let before_second = serde_json::to_value(&hotkeys.hotkeys[1]).unwrap();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let mut table = sharex_uploaders::FileTypeRouteTable::default();
    install_migrated_table(&mut table, &migrated).unwrap();
    assert_eq!(apply_hotkey_overrides(&mut hotkeys, &migrated), 1);
    // Only the first hotkey's route_overrides changed.
    assert_eq!(serde_json::to_value(&hotkeys.hotkeys[1]).unwrap(), before_second);
    let imgur = table.instances.iter().find(|i| i.uploader == "Imgur").unwrap();
    let resolve = |ts: &sharex_core::settings::TaskSettings| {
        let r = resolve_upload_route_for_task(&uploaders, &Destinations { image: "Imgur".into(), image_file: "Dropbox".into(), text: "Pastebin".into(), text_file: "Dropbox".into(), file: "Dropbox".into(), url_shortener: "BITLY".into() }, &table, &ts.route_overrides, &[], None, DataKind::Image, "shot.png");
        match r {
            RouteOutcome::Resolved(r) => r.instance_id,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(resolve(&hotkeys.hotkeys[0].task_settings), Some(imgur.id.clone()));
    assert_ne!(resolve(&hotkeys.hotkeys[1].task_settings), Some(imgur.id.clone()));
    // Applying again changes nothing and adds no duplicate.
    let once = serde_json::to_value(&hotkeys).unwrap();
    assert_eq!(apply_hotkey_overrides(&mut hotkeys, &migrated), 0);
    assert_eq!(serde_json::to_value(&hotkeys).unwrap(), once);
}

#[test]
fn a_second_apply_is_refused_and_keeps_what_the_user_added() {
    use sharex_uploaders::{DestinationRoute, FileTypeRef};
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let mut table = sharex_uploaders::FileTypeRouteTable::default();
    install_migrated_table(&mut table, &migrated).unwrap();
    let first = table.instances.len();
    table.routes.push(DestinationRoute { file_type: FileTypeRef::Custom("user-type".into()), instance_id: table.instances[0].id.clone() });
    let again = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let snapshot = serde_json::to_value(&table).unwrap();
    assert!(install_migrated_table(&mut table, &again).is_err());
    assert_eq!(serde_json::to_value(&table).unwrap(), snapshot);
    assert_eq!(table.instances.len(), first);
}

// --- the glue: apply and repair against real files in a temp dir ---

use sharex_uploaders::RouteStore;
use sharex_uploaders::instances::{apply_migration, read_hotkeys_strict, repair_hotkeys_file};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sharex-migration-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_hotkeys(path: &std::path::Path, hotkeys: &HotkeysConfig) {
    std::fs::write(path, serde_json::to_string_pretty(hotkeys).unwrap()).unwrap();
}

fn secrets_stored(store: &MemorySecretStore, migrated: &MigrationResult) -> usize {
    use sharex_uploaders::oauth::secrets::SecretStore;
    migrated.secret_refs().iter().filter(|k| store.get(k).unwrap().is_some()).count()
}

/// `HotkeysConfig.json` can hold API keys: on Unix its owner alone reads it.
fn assert_owner_only(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[test]
fn apply_writes_table_and_only_changed_hotkeys_and_refuses_in_sandbox() {
    let (app, _, uploaders, _) = load(UPLOADERS[1].1);
    let dir = temp_dir("apply");
    let (hk_path, table_path) = (dir.join("HotkeysConfig.json"), dir.join("FileTypeRoutes.json"));
    let mut hotkeys = imgur_hotkey(false);
    write_hotkeys(&hk_path, &hotkeys);
    let secrets = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&secrets));
    // Sandbox: refused, nothing written, and the caller removes the secrets it stored.
    let sandbox_store = RouteStore::load(&table_path, true);
    assert!(secrets_stored(&secrets, &migrated) > 0);
    assert!(apply_migration(&sandbox_store, true, &hk_path, None, &mut hotkeys, &migrated, &secrets).is_err());
    assert_eq!(secrets_stored(&secrets, &migrated), 0, "a refused sandbox apply must not leave credentials behind");
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&secrets));
    assert!(!table_path.exists());
    assert!(hotkeys.hotkeys[0].task_settings.route_overrides.is_empty());
    // Real apply.
    let store = RouteStore::load(&table_path, false);
    assert_eq!(apply_migration(&store, false, &hk_path, None, &mut hotkeys, &migrated, &secrets).unwrap(), 1);
    assert!(table_path.exists());
    assert_owner_only(&hk_path);
    let on_disk = read_hotkeys_strict(&hk_path).unwrap();
    assert!(on_disk.hotkeys[0].task_settings.route_overrides.iter().any(|o| o.file_type == "Premade:Images"));
    assert!(on_disk.hotkeys[1].task_settings.route_overrides.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hotkeys_file_is_not_written_when_no_hotkey_changes() {
    let (app, _, uploaders, _) = load(UPLOADERS[1].1);
    let dir = temp_dir("nochange");
    let (hk_path, table_path) = (dir.join("HotkeysConfig.json"), dir.join("FileTypeRoutes.json"));
    let mut hotkeys = imgur_hotkey(true); // default destinations: no overrides
    write_hotkeys(&hk_path, &hotkeys);
    let before = std::fs::read(&hk_path).unwrap();
    let mtime = std::fs::metadata(&hk_path).unwrap().modified().unwrap();
    let secrets = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&secrets));
    let store = RouteStore::load(&table_path, false);
    assert_eq!(apply_migration(&store, false, &hk_path, None, &mut hotkeys, &migrated, &secrets).unwrap(), 0);
    assert_eq!(std::fs::read(&hk_path).unwrap(), before);
    assert_eq!(std::fs::metadata(&hk_path).unwrap().modified().unwrap(), mtime);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_table_write_undoes_hotkeys_table_and_secrets() {
    let (app, _, uploaders, _) = load(UPLOADERS[1].1);
    let dir = temp_dir("rollback");
    let (hk_path, table_path) = (dir.join("HotkeysConfig.json"), dir.join("FileTypeRoutes.json"));
    let mut hotkeys = imgur_hotkey(false);
    write_hotkeys(&hk_path, &hotkeys);
    // The original with a BOM and its own formatting: a rollback must give back these exact bytes.
    let mut before = b"\xEF\xBB\xBF".to_vec();
    before.extend(std::fs::read(&hk_path).unwrap());
    before.extend(b"\n\n");
    std::fs::write(&hk_path, &before).unwrap();
    let backup = dir.join("Backup");
    // A directory where the table file belongs makes the table write fail after the hotkeys were saved.
    std::fs::create_dir_all(&table_path).unwrap();
    let secrets = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&secrets));
    assert!(!migrated.secret_refs().is_empty() && secrets_stored(&secrets, &migrated) > 0);
    let store = RouteStore::load(&table_path, false);
    let err = apply_migration(&store, false, &hk_path, Some(&backup), &mut hotkeys, &migrated, &secrets).unwrap_err();
    assert!(!err.contains("could not be put back"), "{err}");
    assert_eq!(std::fs::read(&hk_path).unwrap(), before);
    assert_owner_only(&hk_path);
    // The backup the first save made is the original file, not a re-serialised or migrated one.
    assert_eq!(std::fs::read(backup.join("HotkeysConfig.json")).unwrap(), before);
    assert_eq!(secrets_stored(&secrets, &migrated), 0);
    assert!(store.snapshot().instances.is_empty());
    assert!(hotkeys.hotkeys[0].task_settings.route_overrides.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreadable_hotkeys_file_aborts_instead_of_being_replaced() {
    let dir = temp_dir("unreadable");
    let path = dir.join("HotkeysConfig.json");
    std::fs::write(&path, "{ not json").unwrap();
    assert!(read_hotkeys_strict(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repair_maps_overrides_onto_an_existing_migrated_table() {
    let (app, _, uploaders, _) = load(UPLOADERS[1].1);
    let dir = temp_dir("repair");
    let hk_path = dir.join("HotkeysConfig.json");
    let mut hotkeys = imgur_hotkey(false);
    write_hotkeys(&hk_path, &hotkeys);
    // A table migrated by the old build: instances and routes, no hotkey overrides.
    let first = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let mut table = sharex_uploaders::FileTypeRouteTable::default();
    install_migrated_table(&mut table, &first).unwrap();
    // The repair runs without a secret store and a different set of generated ids.
    let preview = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, None);
    let out = repair_hotkeys_file(false, &hk_path, None, &mut hotkeys, &preview, &table).unwrap();
    assert_eq!((out.changed, out.unmatched.len()), (1, 0), "{:?}", out.unmatched);
    let imgur = table.instances.iter().find(|i| i.uploader == "Imgur").unwrap();
    let saved = read_hotkeys_strict(&hk_path).unwrap();
    assert_eq!(saved.hotkeys[0].task_settings.route_overrides.iter().find(|o| o.file_type == "Premade:Images").unwrap().instance_id.as_deref(), Some(imgur.id.as_str()));
    // Again: nothing changes. In sandbox: refused. Against an empty table: reported, not written.
    assert_eq!(repair_hotkeys_file(false, &hk_path, None, &mut hotkeys, &preview, &table).unwrap().changed, 0);
    assert!(repair_hotkeys_file(true, &hk_path, None, &mut hotkeys, &preview, &table).is_err());
    let mut other = imgur_hotkey(false);
    let none = repair_hotkeys_file(false, &hk_path, None, &mut other, &preview, &sharex_uploaders::FileTypeRouteTable::default()).unwrap();
    assert!(none.changed == 0 && !none.unmatched.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repair_refuses_ambiguous_swapped_or_edited_matches_and_keeps_existing_overrides() {
    let (app, hotkeys, uploaders, _) = load(UPLOADERS[1].1);
    let first = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
    let mut table = sharex_uploaders::FileTypeRouteTable::default();
    install_migrated_table(&mut table, &first).unwrap();
    let preview = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, None);
    let run = |table: &sharex_uploaders::FileTypeRouteTable| {
        let mut h = hotkeys.clone();
        sharex_uploaders::instances::repair_hotkey_overrides(&mut h, &preview, table)
    };
    let base = run(&table);
    assert!(base.changed > 0 && base.unmatched.is_empty(), "{:?}", base.unmatched);

    // Duplicate names: two Imgur instances of the same name are ambiguous.
    let mut dup = table.clone();
    let imgur = dup.instances.iter().find(|i| i.uploader == "Imgur").unwrap().clone();
    dup.instances.push(imgur);
    assert!(run(&dup).unmatched.iter().any(|l| l.contains("Imgur")));

    // Edited legacy config: the custom uploader's URL changed, so it is not the same account.
    let custom = |t: &sharex_uploaders::FileTypeRouteTable| t.instances.iter().position(|i| i.name == "My image host").unwrap();
    assert!(table.instances[custom(&table)].settings.get("RequestURL").is_some(), "{:?}", table.instances[custom(&table)].settings);
    let mut edited = table.clone();
    let i = custom(&edited);
    edited.instances[i].settings.as_object_mut().unwrap().insert("RequestURL".into(), Value::String("https://elsewhere.example/up".into()));
    assert!(run(&edited).unmatched.len() > base.unmatched.len());

    // Swapped names between two instances of one uploader whose settings differ.
    let mut swapped = table.clone();
    let customs: Vec<usize> = swapped.instances.iter().enumerate().filter(|(_, i)| i.uploader == "CustomUploader").map(|(n, _)| n).collect();
    assert!(customs.len() >= 2);
    let (a, b) = (swapped.instances[customs[0]].name.clone(), swapped.instances[customs[1]].name.clone());
    swapped.instances[customs[0]].name = b;
    swapped.instances[customs[1]].name = a;
    assert!(run(&swapped).unmatched.len() > base.unmatched.len());

    // An override the hotkey already has is kept, not replaced.
    let mut h = hotkeys.clone();
    let idx = preview.hotkey_route_overrides[0].0;
    h.hotkeys[idx].task_settings.route_overrides = vec![sharex_core::settings::TaskRouteOverride { file_type: preview.hotkey_route_overrides[0].1[0].file_type.clone(), instance_id: Some("mine".into()) }];
    let out = sharex_uploaders::instances::repair_hotkey_overrides(&mut h, &preview, &table);
    assert!(!out.kept.is_empty());
    assert_eq!(h.hotkeys[idx].task_settings.route_overrides[0].instance_id.as_deref(), Some("mine"));
}

#[test]
fn preview_migration_holds_no_inline_credentials() {
    for (name, text) in UPLOADERS {
        let (app, hotkeys, uploaders, _) = load(text);
        let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, None);
        let json = serde_json::to_string(&migrated.table).unwrap();
        for (idx, secret) in FAKE_SECRETS.iter().enumerate() {
            assert!(!json.contains(secret), "{name}: preview routes table leaked credential #{idx}");
        }
        assert!(migrated.table.instances.iter().all(|i| !has_inline_secrets(&i.settings)), "{name}");
    }
}

#[test]
fn oauth1_uploaders_migrate_and_seal_tokens_and_consumer_secrets() {
    use sharex_uploaders::instance_secrets::try_apply_instance_to_config_with_secrets;
    use sharex_uploaders::oauth::OAuthInfo;

    let (app, hotkeys, mut uploaders, _) = load(UPLOADERS[0].1);
    uploaders.flickr_oauth_info = Some(OAuthInfo {
        consumer_key: "flickr-key".into(),
        consumer_secret: "flickr-csec-1".into(),
        consumer_private_key: "flickr-priv-1".into(),
        auth_token: "flickr-atok-1".into(),
        auth_secret: "flickr-asec-1".into(),
        auth_verifier: "flickr-aver-1".into(),
        user_token: "flickr-utok-1".into(),
        user_secret: "flickr-usec-1".into(),
        ..Default::default()
    });
    // ShareX ships no Photobucket uploader any more: a C# account is kept as an unknown key, and it must neither become
    // an instance nor reach the routes table.
    uploaders.other.insert(
        "PhotobucketOAuthInfo".into(),
        serde_json::json!({
            "ConsumerKey": "pb-key",
            "ConsumerSecret": "pb-csec-1",
            "AuthToken": "pb-atok-1",
            "AuthSecret": "pb-asec-1",
            "UserToken": "pb-utok-1",
            "UserSecret": "pb-usec-1"
        }),
    );

    let oauth1_secrets = [
        "flickr-csec-1",
        "flickr-priv-1",
        "flickr-atok-1",
        "flickr-asec-1",
        "flickr-aver-1",
        "flickr-utok-1",
        "flickr-usec-1",
        "pb-csec-1",
        "pb-atok-1",
        "pb-asec-1",
        "pb-utok-1",
        "pb-usec-1",
    ];

    // Preview (no secret store) must not keep OAuth1 credentials inline.
    let preview = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, None);
    let preview_json = serde_json::to_string(&preview.table).unwrap();
    for (idx, val) in oauth1_secrets.iter().enumerate() {
        assert!(!preview_json.contains(val), "preview routes table leaked oauth1 value #{idx}");
    }

    // Real migration seals every OAuth1 credential into the store.
    let store = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&store));
    let json = serde_json::to_string(&migrated.table).unwrap();
    for (idx, val) in oauth1_secrets.iter().enumerate() {
        assert!(!json.contains(val), "migrated routes table leaked oauth1 value #{idx}");
    }

    let flickr = migrated.table.instances.iter().find(|i| i.uploader == "Flickr").expect("Flickr instance");
    assert!(migrated.table.instances.iter().all(|i| i.uploader != "Photobucket"));
    assert!(flickr.secret_ref.is_some());
    assert!(!has_inline_secrets(&flickr.settings));

    // Hydrating against a different legacy account uses only the sealed instance's credentials.
    let mut other_base = UploadersConfig::default();
    other_base.flickr_oauth_info = Some(OAuthInfo {
        consumer_key: "other-key".into(),
        consumer_secret: "other-csec".into(),
        user_token: "other-utok".into(),
        user_secret: "other-usec".into(),
        ..Default::default()
    });

    let (hydrated_flickr, _) = try_apply_instance_to_config_with_secrets(&other_base, flickr, Some(&store)).unwrap();
    let f_info = hydrated_flickr.flickr_oauth_info.as_ref().expect("hydrated FlickrOAuthInfo");
    assert_eq!(f_info.consumer_key, "flickr-key");
    assert_eq!(f_info.consumer_secret, "flickr-csec-1");
    assert_eq!(f_info.consumer_private_key, "flickr-priv-1");
    assert_eq!(f_info.auth_token, "flickr-atok-1");
    assert_eq!(f_info.auth_secret, "flickr-asec-1");
    assert_eq!(f_info.auth_verifier, "flickr-aver-1");
    assert_eq!(f_info.user_token, "flickr-utok-1");
    assert_eq!(f_info.user_secret, "flickr-usec-1");

    // Fails closed when the secret store is unavailable.
    assert!(try_apply_instance_to_config_with_secrets(&other_base, flickr, None).is_err());
}

#[test]
fn oauth2_onedrive_box_youtube_migrate_and_seal_credentials() {
    use sharex_uploaders::instance_secrets::try_apply_instance_to_config_with_secrets;
    use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};

    let (app, hotkeys, mut uploaders, _) = load(UPLOADERS[0].1);
    let make_oauth2 = |prefix: &str| {
        Some(OAuth2Info {
            client_id: format!("{prefix}-cid"),
            client_secret: format!("{prefix}-csec"),
            token: Some(OAuth2Token {
                access_token: format!("{prefix}-acc"),
                refresh_token: format!("{prefix}-ref"),
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    uploaders.onedrive_v2_oauth2_info = make_oauth2("od");
    uploaders.box_oauth2_info = make_oauth2("bx");
    uploaders.youtube_oauth2_info = make_oauth2("yt");

    let store = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&store));
    let json = serde_json::to_string(&migrated.table).unwrap();
    for marker in ["od-csec", "od-acc", "od-ref", "bx-csec", "bx-acc", "bx-ref", "yt-csec", "yt-acc", "yt-ref"] {
        assert!(!json.contains(marker), "migrated table leaked oauth2 credential");
    }

    for (uploader, prefix) in [("OneDrive", "od"), ("Box", "bx"), ("YouTube", "yt")] {
        let inst = migrated.table.instances.iter().find(|i| i.uploader == uploader).expect("seeded OAuth2 instance");
        assert!(inst.secret_ref.is_some(), "{uploader} must have secret_ref");
        assert!(!has_inline_secrets(&inst.settings), "{uploader} must not have inline secrets");
        let (cfg, _) = try_apply_instance_to_config_with_secrets(&UploadersConfig::default(), inst, Some(&store)).unwrap();
        let info = match uploader {
            "OneDrive" => cfg.onedrive_v2_oauth2_info.as_ref().unwrap(),
            "Box" => cfg.box_oauth2_info.as_ref().unwrap(),
            "YouTube" => cfg.youtube_oauth2_info.as_ref().unwrap(),
            _ => unreachable!(),
        };
        assert_eq!(info.client_id, format!("{prefix}-cid"));
        assert_eq!(info.client_secret, format!("{prefix}-csec"));
        let tok = info.token.as_ref().unwrap();
        assert_eq!(tok.access_token, format!("{prefix}-acc"));
        assert_eq!(tok.refresh_token, format!("{prefix}-ref"));
    }
}
