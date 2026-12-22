//! R008 §3.9 (credentials stay out of `FileTypeRoutes.json`), §3.3 (no dead end, no silent redirect) and SC-01 (the legacy
//! `UploadersConfig.json` keeps working in C# ShareX).

use sharex_uploaders::UploadData;
use serde_json::json;
use sharex_core::settings::{ApplicationConfig, HotkeysConfig};
use sharex_uploaders::config::{AmazonS3Settings, LocalhostAccount, UploadersConfig};
use sharex_uploaders::custom::{CustomUploaderBody, CustomUploaderDestinationType, CustomUploaderItem, InstancePickerPrompt};
use sharex_uploaders::instances::{
    FileTypeRef, PremadeFileType, has_inline_secrets, migrate_from_legacy, migrate_from_legacy_with_secrets,
    try_apply_instance_to_config_with_secrets, validate_target_config,
};
use sharex_uploaders::oauth::secrets::{MemorySecretStore, SecretStore};
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};
use sharex_uploaders::routes::{FileTypeRouteTable, RouteTarget, upload_with_routes_for_task_with_secrets};
use sharex_uploaders::{DataKind, Destinations, Interaction, Job, NoInteraction};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const SECRETS: &[&str] = &["S3-SECRET-VALUE", "DBX-CLIENT-SECRET", "DBX-ACCESS", "DBX-REFRESH", "Bearer CUSTOM-BEARER", "SHARED-PASS"];

fn dests() -> Destinations {
    Destinations {
        image: "Imgur".into(),
        image_file: "Dropbox".into(),
        text: "Hastebin".into(),
        text_file: "Dropbox".into(),
        file: "Dropbox".into(),
        url_shortener: "Isgd".into(),
    }
}

fn dropbox_account(access: &str, refresh: &str, client_secret: &str) -> OAuth2Info {
    let mut info = OAuth2Info::new("CLIENT-ID", client_secret);
    info.token = Some(OAuth2Token { access_token: access.into(), refresh_token: refresh.into(), ..Default::default() });
    info
}

/// A legacy config with a credential in every kind of place: a plain setting, OAuth, a custom uploader header and a
/// shared folder password.
fn legacy_config() -> UploadersConfig {
    let mut cfg = UploadersConfig::default();
    cfg.amazon_s3_settings = AmazonS3Settings {
        access_key_id: Some("AKID".into()),
        secret_access_key: Some("S3-SECRET-VALUE".into()),
        bucket: Some("bucket".into()),
        region: Some("us-east-1".into()),
        ..Default::default()
    };
    cfg.dropbox_oauth2_info = Some(dropbox_account("DBX-ACCESS", "DBX-REFRESH", "DBX-CLIENT-SECRET"));
    let mut item = CustomUploaderItem::default();
    item.name = "Hosted".into();
    item.destination_type = CustomUploaderDestinationType::FileUploader;
    item.request_url = "http://127.0.0.1:1/upload".into();
    item.body = CustomUploaderBody::MultipartFormData;
    item.file_form_name = "file".into();
    item.url = "{response}".into();
    item.headers = Some(serde_json::from_value(json!({ "Authorization": "Bearer CUSTOM-BEARER" })).unwrap());
    cfg.custom_uploaders_list.push(item);
    cfg.localhost_account_list.push(LocalhostAccount {
        name: Some("Share".into()),
        localhost_root: Some("/tmp/share".into()),
        password: Some("SHARED-PASS".into()),
        ..Default::default()
    });
    cfg
}

fn assert_no_secret_in(text: &str) {
    for secret in SECRETS {
        assert!(!text.contains(secret), "'{secret}' is in FileTypeRoutes.json");
    }
}

#[test]
fn migration_never_writes_a_credential_to_the_routes_file() {
    let cfg = legacy_config();
    let store = MemorySecretStore::new();
    let migrated = migrate_from_legacy_with_secrets(&ApplicationConfig::default(), &HotkeysConfig::default(), &cfg, Some(&store));
    assert_no_secret_in(&serde_json::to_string(&migrated.table).unwrap());
    assert!(migrated.table.instances.iter().all(|i| !has_inline_secrets(&i.settings)));
    for uploader in ["AmazonS3", "Dropbox", "CustomUploader", "SharedFolder"] {
        let inst = migrated.table.instances.iter().find(|i| i.uploader == uploader).unwrap_or_else(|| panic!("no {uploader} instance"));
        assert!(inst.secret_ref.is_some(), "{uploader} has no secret_ref");
    }

    // The stored credentials come back for an upload, on a config that has none of them (no fallback to the legacy one).
    let blank = UploadersConfig::default();
    let s3 = migrated.table.instances.iter().find(|i| i.uploader == "AmazonS3").unwrap();
    let (applied, _) = try_apply_instance_to_config_with_secrets(&blank, s3, Some(&store)).unwrap();
    assert_eq!(applied.amazon_s3_settings.secret_access_key.as_deref(), Some("S3-SECRET-VALUE"));
    let dropbox = migrated.table.instances.iter().find(|i| i.uploader == "Dropbox").unwrap();
    let (applied, _) = try_apply_instance_to_config_with_secrets(&blank, dropbox, Some(&store)).unwrap();
    let account = applied.dropbox_oauth2_info.unwrap();
    assert_eq!(account.client_secret, "DBX-CLIENT-SECRET");
    assert_eq!(account.token.unwrap().access_token, "DBX-ACCESS");
    let custom = migrated.table.instances.iter().find(|i| i.uploader == "CustomUploader").unwrap();
    let (applied, idx) = try_apply_instance_to_config_with_secrets(&blank, custom, Some(&store)).unwrap();
    let headers = applied.custom_uploaders_list[idx.unwrap()].headers.clone().unwrap();
    assert_eq!(headers.get("Authorization").map(String::as_str), Some("Bearer CUSTOM-BEARER"));
}

#[test]
fn migration_without_a_store_still_keeps_built_in_credentials_out() {
    let cfg = legacy_config();
    let migrated = migrate_from_legacy(&ApplicationConfig::default(), &HotkeysConfig::default(), &cfg);
    // Custom uploaders and shared folders have no legacy account to fall back on, so without a store they keep their own
    // settings. The app and the CLI always migrate with the store (see the test above); a preview writes nothing.
    for inst in migrated.table.instances.iter().filter(|i| !matches!(i.uploader.as_str(), "CustomUploader" | "SharedFolder")) {
        assert!(!has_inline_secrets(&inst.settings), "{} holds a credential", inst.name);
        assert!(inst.secret_ref.is_none());
    }
    // Without a store the instance has no credentials at all (the settings merge replaces whole objects, so nothing
    // falls back to the legacy account): it is refused as unconfigured, never filled in from another account.
    let s3 = migrated.table.instances.iter().find(|i| i.uploader == "AmazonS3").unwrap();
    let (applied, _) = try_apply_instance_to_config_with_secrets(&cfg, s3, None).unwrap();
    assert_eq!(applied.amazon_s3_settings.secret_access_key, None);
    let target = RouteTarget::Instance { id: s3.id.clone(), name: s3.name.clone(), uploader: s3.uploader.clone() };
    assert!(validate_target_config(&cfg, &migrated.table, None, &target).is_err());
}

#[test]
fn two_accounts_of_one_oauth_service_use_their_own_tokens_and_fail_closed() {
    let store = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();
    let mut config_a = UploadersConfig::default();
    config_a.dropbox_oauth2_info = Some(dropbox_account("TOKEN-A", "REFRESH-A", "SECRET-A"));
    let mut config_b = UploadersConfig::default();
    config_b.dropbox_oauth2_info = Some(dropbox_account("TOKEN-B", "REFRESH-B", "SECRET-B"));
    let a = table.add_instance_from_config("Dropbox A", "Dropbox", &config_a, None, Some(&store)).unwrap();
    let b = table.add_instance_from_config("Dropbox B", "Dropbox", &config_b, None, Some(&store)).unwrap();
    let text = serde_json::to_string(&table).unwrap();
    for s in ["TOKEN-A", "TOKEN-B", "REFRESH-A", "REFRESH-B", "SECRET-A", "SECRET-B"] {
        assert!(!text.contains(s), "{s} is in FileTypeRoutes.json");
    }

    // Both share ShareX's client ID, and the legacy file holds account A: B must still get B, never A.
    for (inst, token) in [(&a, "TOKEN-A"), (&b, "TOKEN-B")] {
        let (applied, _) = try_apply_instance_to_config_with_secrets(&config_a, inst, Some(&store)).unwrap();
        assert_eq!(applied.dropbox_oauth2_info.unwrap().token.unwrap().access_token, token);
    }

    // B's credentials are gone from the store: B is refused, it does not fall back to account A.
    store.delete(b.secret_ref.as_deref().unwrap()).unwrap();
    assert!(try_apply_instance_to_config_with_secrets(&config_a, &b, Some(&store)).is_err());
    let target = RouteTarget::Instance { id: b.id.clone(), name: b.name.clone(), uploader: b.uploader.clone() };
    assert!(validate_target_config(&config_a, &table, Some(&store), &target).is_err());
    // And without any store at all.
    assert!(try_apply_instance_to_config_with_secrets(&config_a, &b, None).is_err());
}

#[test]
fn duplicate_copies_credentials_independently_and_remove_deletes_them() {
    let store = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();
    let original = table.add_instance_from_config("S3 One", "AmazonS3", &legacy_config(), None, Some(&store)).unwrap();
    let copy = table.duplicate_instance(&original.id, Some("S3 Two"), Some(&store)).unwrap();
    let (key_a, key_b) = (original.secret_ref.clone().unwrap(), copy.secret_ref.clone().unwrap());
    assert_ne!(key_a, key_b);
    assert_eq!(store.get(&key_a).unwrap(), store.get(&key_b).unwrap());
    assert_no_secret_in(&serde_json::to_string(&table).unwrap());

    store.set(&key_b, r#"{"SecretAccessKey":"CHANGED"}"#).unwrap();
    assert!(store.get(&key_a).unwrap().unwrap().contains("S3-SECRET-VALUE"));

    table.remove_instance(&copy.id, None, Some(&store)).unwrap();
    assert!(store.get(&key_b).unwrap().is_none());
    assert!(store.get(&key_a).unwrap().is_some());
}

#[test]
fn credentials_an_earlier_build_left_in_the_file_are_sealed() {
    let store = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();
    let inst = table
        .add_instance("Old S3", "AmazonS3", serde_json::to_value(&legacy_config().amazon_s3_settings).unwrap(), None)
        .unwrap();
    assert!(has_inline_secrets(&inst.settings));
    assert_eq!(table.seal_inline_secrets(&store).unwrap(), 1);
    assert_no_secret_in(&serde_json::to_string(&table).unwrap());
    assert!(table.instances[0].secret_ref.is_some());
    assert_eq!(table.seal_inline_secrets(&store).unwrap(), 0);
}

#[test]
fn an_instance_with_credentials_is_refused_when_there_is_no_store() {
    let mut table = FileTypeRouteTable::default();
    let err = table.add_instance_from_config("S3", "AmazonS3", &legacy_config(), None, None).unwrap_err();
    assert!(err.contains("secure store"), "{err}");
    assert!(table.instances.is_empty());
}

// ---- the legacy UploadersConfig.json (SC-01) ----

#[test]
fn saving_the_legacy_uploaders_file_keeps_every_oauth_secret_for_csharp_sharex() {
    let json = r#"{"DropboxOAuth2Info":{"Client_ID":"CID","Client_Secret":"CSECRET-XYZ","Token":{"access_token":"ACCESS-XYZ","refresh_token":"REFRESH-XYZ","expires_in":14400,"token_type":"bearer","scope":"","ExpireDate":"2026-01-01T00:00:00Z"}},"FlickrOAuthInfo":{"ConsumerKey":"ck","ConsumerSecret":"CONSUMER-SECRET-XYZ","UserToken":"ut","UserSecret":"USER-SECRET-XYZ"}}"#;
    let dir = std::env::temp_dir().join(format!("sharex-sc01-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("UploadersConfig.json");
    std::fs::write(&path, json).unwrap();
    let mut cfg = UploadersConfig::load(&path, None);
    cfg.save(&path, None).unwrap();
    // On Windows the secrets are saved encrypted, as C# saves them; what they hold is what C# reads back.
    let saved = crate::protected::decrypted(&std::fs::read_to_string(&path).unwrap());
    for s in ["CSECRET-XYZ", "ACCESS-XYZ", "REFRESH-XYZ", "CONSUMER-SECRET-XYZ", "USER-SECRET-XYZ"] {
        assert!(saved.contains(s), "{s} was dropped from UploadersConfig.json");
    }
    // ...and an instance snapshot of the same config holds none of them.
    let (settings, _) = sharex_uploaders::instances::snapshot_with_secrets_from_config("Dropbox", &cfg);
    let settings = settings.to_string();
    for s in ["CSECRET-XYZ", "ACCESS-XYZ", "REFRESH-XYZ"] {
        assert!(!settings.contains(s), "{s} is in an instance snapshot");
    }
    std::fs::remove_dir_all(&dir).ok();
}

// ---- no dead end: an invalid instance sends nothing and offers only valid, compatible instances ----

fn serve_once() -> (String, Arc<Mutex<String>>, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded = Arc::new(Mutex::new(String::new()));
    let rec = recorded.clone();
    let accept = listener.try_clone().unwrap();
    thread::spawn(move || {
        let Ok((mut stream, _)) = accept.accept() else { return };
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while let Ok(n) = stream.read(&mut tmp) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            // Up to the end of the body: closing with part of the request unread makes Windows reset the connection,
            // and the client then fails to read the reply (os error 10054).
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                if buf.len() >= end + 4 + length {
                    break;
                }
            }
        }
        *rec.lock().unwrap() = String::from_utf8_lossy(&buf).into_owned();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    (format!("http://{addr}"), recorded, listener)
}

struct Picker {
    choose: Option<String>,
    calls: AtomicUsize,
    seen: Mutex<Vec<InstancePickerPrompt>>,
}

impl Interaction for Picker {
    fn pick_instance(&self, prompt: &InstancePickerPrompt) -> Option<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(prompt.clone());
        self.choose.clone()
    }
}

/// A broken S3 instance routed for Images, and a working one (its endpoint is the mock) that is not routed.
fn broken_and_working(endpoint: &str, store: &MemorySecretStore) -> (FileTypeRouteTable, String, String) {
    let mut table = FileTypeRouteTable::default();
    let broken = table.add_instance("S3 Broken", "AmazonS3", json!({}), None).unwrap();
    let mut working_cfg = UploadersConfig::default();
    working_cfg.amazon_s3_settings = AmazonS3Settings {
        access_key_id: Some("AK".into()),
        secret_access_key: Some("S3-SECRET-VALUE".into()),
        endpoint: Some(endpoint.into()),
        region: Some("us-east-1".into()),
        use_path_style: true,
        bucket: Some("good-bucket".into()),
        ..Default::default()
    };
    let working = table.add_instance_from_config("S3 Working", "AmazonS3", &working_cfg, None, Some(store)).unwrap();
    table.set_destination_route(FileTypeRef::Premade(PremadeFileType::Images), &broken.id).unwrap();
    (table, broken.id, working.id)
}

fn upload_png(
    table: &FileTypeRouteTable,
    store: &MemorySecretStore,
    explicit: Option<&RouteTarget>,
    interaction: &Arc<dyn Interaction>,
) -> sharex_uploaders::UploadResult {
    upload_with_routes_for_task_with_secrets(
        &Job::default(),
        &UploadersConfig::default(),
        &dests(),
        table,
        Some(store),
        &[],
        &[],
        explicit,
        DataKind::Image,
        UploadData::from(b"PNG".to_vec()),
        "pic.png",
        interaction,
    )
}

#[test]
fn an_invalid_instance_sends_nothing_and_the_picker_offers_only_valid_ones() {
    let (endpoint, recorded, _listener) = serve_once();
    let store = MemorySecretStore::new();
    let (table, broken_id, working_id) = broken_and_working(&endpoint, &store);

    // No UI: refused, and the error says nothing was sent.
    let (idle_endpoint, _, idle_listener) = serve_once();
    let (idle_table, _, _) = broken_and_working(&idle_endpoint, &store);
    idle_listener.set_nonblocking(true).unwrap();
    let refused = upload_png(&idle_table, &store, None, &(Arc::new(NoInteraction) as Arc<dyn Interaction>));
    assert!(!refused.is_success);
    let message = refused.errors.join(" ");
    assert!(message.contains("Nothing was sent") && message.contains("S3 Broken"), "{message}");
    assert_eq!(idle_listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "a connection was made");

    // With a picker: it sees only the working, compatible instance, and the choice uploads there (the route is unchanged).
    let picker = Arc::new(Picker { choose: Some(working_id.clone()), calls: AtomicUsize::new(0), seen: Mutex::new(Vec::new()) });
    let interaction: Arc<dyn Interaction> = picker.clone();
    let result = upload_png(&table, &store, None, &interaction);
    assert!(result.is_success, "errors: {:?}", result.errors);
    assert!(recorded.lock().unwrap().starts_with("PUT /good-bucket/"), "{}", recorded.lock().unwrap());
    let seen = picker.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].compatible_instances.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), vec![working_id.as_str()]);
    assert_eq!(seen[0].target_name, "S3 Broken");
    assert!(table.routes.iter().any(|r| r.instance_id == broken_id));

    // A destination picked for this one upload is never swapped: error, picker not asked.
    let picker = Arc::new(Picker { choose: Some(working_id), calls: AtomicUsize::new(0), seen: Mutex::new(Vec::new()) });
    let interaction: Arc<dyn Interaction> = picker.clone();
    let explicit = RouteTarget::Instance { id: broken_id, name: "S3 Broken".into(), uploader: "AmazonS3".into() };
    let result = upload_png(&table, &store, Some(&explicit), &interaction);
    assert!(!result.is_success);
    assert_eq!(picker.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn legacy_default_destinations_still_pass_the_preflight() {
    // A built-in destination configured the way ShareX 18 accepts it must not be refused by the new check.
    let mut cfg = UploadersConfig::default();
    cfg.amazon_s3_settings = legacy_config().amazon_s3_settings;
    cfg.amazon_s3_settings.endpoint = Some("s3.amazonaws.com".into());
    let table = FileTypeRouteTable::default();
    let target = RouteTarget::resolve("AmazonS3", &cfg).unwrap();
    assert!(validate_target_config(&cfg, &table, None, &target).is_ok());
    // Hosts that need no configuration pass too; Pomf needs an upload address.
    for (host, ready) in [("Uguu", true), ("Hastebin", true), ("Pomf", false)] {
        let target = RouteTarget::resolve(host, &cfg).unwrap();
        assert_eq!(validate_target_config(&cfg, &table, None, &target).is_ok(), ready, "{host}");
    }
}

// ---- editing a sealed instance's settings (the JSON editor) ----

use sharex_uploaders::instances::{SEALED_MARKER, seal_instance};

fn sealed_custom_instance(store: &MemorySecretStore) -> (FileTypeRouteTable, String) {
    let mut table = FileTypeRouteTable::default();
    let mut item = legacy_config().custom_uploaders_list[0].clone();
    item.arguments = Some(serde_json::from_value(json!({ "api_key": "ARG-KEY-1" })).unwrap());
    let inst = table.add_instance("Hosted", "CustomUploader", serde_json::to_value(&item).unwrap(), None).unwrap();
    let mut sealed = inst.clone();
    seal_instance(store, &mut sealed, None).unwrap();
    *table.instances.iter_mut().find(|i| i.id == inst.id).unwrap() = sealed;
    (table, inst.id)
}

fn apply_headers(table: &FileTypeRouteTable, id: &str, store: &MemorySecretStore) -> serde_json::Value {
    let inst = table.instance_by_id(id).unwrap();
    let (applied, idx) = try_apply_instance_to_config_with_secrets(&UploadersConfig::default(), inst, Some(store)).unwrap();
    serde_json::to_value(&applied.custom_uploaders_list[idx.unwrap()]).unwrap()
}

#[test]
fn a_sealed_instance_shows_a_marker_and_editing_can_keep_replace_clear_or_delete_a_credential() {
    let store = MemorySecretStore::new();
    let (mut table, id) = sealed_custom_instance(&store);
    assert_no_secret_in(&serde_json::to_string(&table).unwrap());
    let shown = table.instance_by_id(&id).unwrap().settings.clone();
    assert_eq!(shown["Headers"]["Authorization"], SEALED_MARKER);
    assert_eq!(shown["Arguments"]["api_key"], SEALED_MARKER);
    let sent = apply_headers(&table, &id, &store);
    assert_eq!(sent["Headers"]["Authorization"], "Bearer CUSTOM-BEARER");
    assert_eq!(sent["Arguments"]["api_key"], "ARG-KEY-1");

    // Saving the settings as shown keeps both credentials.
    let inst = table.instances.iter_mut().find(|i| i.id == id).unwrap();
    inst.settings["Name"] = json!("Hosted renamed");
    seal_instance(&store, inst, None).unwrap();
    let sent = apply_headers(&table, &id, &store);
    assert_eq!(sent["Headers"]["Authorization"], "Bearer CUSTOM-BEARER");

    // Typing a new value replaces it; the new value is sealed straight away, not left in the file.
    let inst = table.instances.iter_mut().find(|i| i.id == id).unwrap();
    inst.settings["Headers"]["Authorization"] = json!("Bearer NEW-TOKEN");
    seal_instance(&store, inst, None).unwrap();
    assert_no_secret_in(&serde_json::to_string(&table).unwrap());
    assert!(!serde_json::to_string(&table).unwrap().contains("NEW-TOKEN"));
    assert_eq!(apply_headers(&table, &id, &store)["Headers"]["Authorization"], "Bearer NEW-TOKEN");

    // Emptying one clears it, and deleting a key removes it: neither comes back on the next upload.
    let inst = table.instances.iter_mut().find(|i| i.id == id).unwrap();
    inst.settings["Arguments"]["api_key"] = json!("");
    inst.settings["Headers"].as_object_mut().unwrap().remove("Authorization");
    seal_instance(&store, inst, None).unwrap();
    let sent = apply_headers(&table, &id, &store);
    // A deleted header is gone, not put back empty (a custom uploader's settings replace the whole item).
    assert!(sent["Headers"].get("Authorization").is_none(), "{sent}");
    assert_eq!(sent["Arguments"]["api_key"].as_str().unwrap_or(""), "");
    // With nothing left to protect the instance stays sealed (an empty entry), so it never takes another account's.
    assert!(table.instance_by_id(&id).unwrap().secret_ref.is_some());
}

#[test]
fn the_sealed_marker_is_never_sent_as_a_credential() {
    let store = MemorySecretStore::new();
    let (mut table, id) = sealed_custom_instance(&store);
    // The credentials were lost from the store, but the settings still show the marker.
    let key = table.instance_by_id(&id).unwrap().secret_ref.clone().unwrap();
    store.set(&key, "{}").unwrap();
    let inst = table.instances.iter_mut().find(|i| i.id == id).unwrap();
    inst.settings["Headers"]["Authorization"] = json!(SEALED_MARKER);
    let sent = apply_headers(&table, &id, &store);
    assert_ne!(sent["Headers"]["Authorization"], SEALED_MARKER);
}

// ---- the pre-flight is never stricter than ShareX 18 ----

#[test]
fn the_preflight_accepts_what_sharex_18_accepts_for_imgfish_and_lambda() {
    let table = FileTypeRouteTable::default();
    // ImgFish: the API key is optional; only the file ID length (8 to 32) matters.
    let mut cfg = UploadersConfig::default();
    cfg.img_fish_settings.api_key = String::new();
    cfg.img_fish_settings.file_id_length = 8;
    let target = RouteTarget::resolve("ImgFish", &cfg).unwrap();
    assert!(validate_target_config(&cfg, &table, None, &target).is_ok());
    cfg.img_fish_settings.file_id_length = 40;
    assert!(validate_target_config(&cfg, &table, None, &target).is_err());
    // Lambda: only the API key; an empty URL uses the default host.
    let mut cfg = UploadersConfig::default();
    cfg.lambda_settings.user_api_key = "key".into();
    cfg.lambda_settings.upload_url = String::new();
    let target = RouteTarget::resolve("Lambda", &cfg).unwrap();
    assert!(validate_target_config(&cfg, &table, None, &target).is_ok());
}

#[test]
fn deleting_a_credential_key_blanks_it_instead_of_using_the_legacy_account() {
    // B2's settings merge over the legacy config key by key, so a missing key would show the legacy value through.
    let mut legacy = UploadersConfig::default();
    legacy.b2_application_key_id = "KEY-ID".into();
    legacy.b2_application_key = "B2-LEGACY-KEY".into();
    legacy.b2_bucket_name = "bucket".into();
    let store = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();
    let inst = table.add_instance_from_config("B2 copy", "BackblazeB2", &legacy, None, Some(&store)).unwrap();
    assert!(!serde_json::to_string(&table).unwrap().contains("B2-LEGACY-KEY"));
    let (applied, _) = try_apply_instance_to_config_with_secrets(&UploadersConfig::default(), &inst, Some(&store)).unwrap();
    assert_eq!(applied.b2_application_key, "B2-LEGACY-KEY");

    // The user deletes the key from the settings and saves.
    let inst = table.instances.iter_mut().find(|i| i.id == inst.id).unwrap();
    inst.settings.as_object_mut().unwrap().remove("B2ApplicationKey");
    seal_instance(&store, inst, None).unwrap();
    let (applied, _) = try_apply_instance_to_config_with_secrets(&legacy, inst, Some(&store)).unwrap();
    assert_eq!(applied.b2_application_key, "", "the legacy account's key showed through");
    assert!(inst.secret_ref.is_some());
}

struct FailingStore;

impl SecretStore for FailingStore {
    fn get(&self, _: &str) -> Result<Option<String>, sharex_uploaders::oauth::secrets::SecretError> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), sharex_uploaders::oauth::secrets::SecretError> {
        Err(sharex_uploaders::oauth::secrets::SecretError::Backend("locked".into()))
    }
    fn delete(&self, _: &str) -> Result<(), sharex_uploaders::oauth::secrets::SecretError> {
        Ok(())
    }
}

#[test]
fn a_failing_store_leaves_the_instance_as_it_was() {
    let mut table = FileTypeRouteTable::default();
    let inst = table.add_instance("S3", "AmazonS3", json!({ "SecretAccessKey": "TYPED-SECRET" }), None).unwrap();
    let mut candidate = inst.clone();
    assert!(seal_instance(&FailingStore, &mut candidate, None).is_err());
    // Nothing was half-sealed: the caller keeps its own copy, which still holds the typed value, and drops it.
    assert_eq!(candidate.settings, inst.settings);
    assert!(candidate.secret_ref.is_none());

    // A duplicate of a sealed instance fails rather than coming out unsealed.
    let store = MemorySecretStore::new();
    let sealed = table.add_instance_from_config("Sealed S3", "AmazonS3", &legacy_config(), None, Some(&store)).unwrap();
    store.delete(sealed.secret_ref.as_deref().unwrap()).unwrap();
    assert!(table.duplicate_instance(&sealed.id, Some("Copy"), Some(&store)).is_err());
    assert!(table.duplicate_instance(&sealed.id, Some("Copy"), None).is_err());
}

#[test]
fn a_credential_that_was_empty_when_sealed_and_is_then_deleted_never_takes_the_legacy_value() {
    // The instance was sealed for account A with no application key; the legacy config holds account B's.
    let mut a = UploadersConfig::default();
    a.b2_application_key_id = "KEY-ID-A".into();
    a.b2_application_key = "B2-ACCOUNT-A-KEY".into();
    a.b2_bucket_name = "bucket-a".into();
    let mut legacy = UploadersConfig::default();
    legacy.b2_application_key = "B2-ACCOUNT-B-KEY".into();
    let store = MemorySecretStore::new();
    let mut table = FileTypeRouteTable::default();
    let inst = table.add_instance_from_config("B2 A", "BackblazeB2", &a, None, Some(&store)).unwrap();
    let inst = table.instances.iter_mut().find(|i| i.id == inst.id).unwrap();
    // First the user empties the key (nothing is stored for it any more), then deletes the line.
    inst.settings["B2ApplicationKey"] = json!("");
    seal_instance(&store, inst, None).unwrap();
    inst.settings.as_object_mut().unwrap().remove("B2ApplicationKey");
    seal_instance(&store, inst, None).unwrap();
    assert!(inst.secret_ref.is_some());
    let (applied, _) = try_apply_instance_to_config_with_secrets(&legacy, inst, Some(&store)).unwrap();
    assert_eq!(applied.b2_application_key, "", "account B's key was sent for account A");
    assert_eq!(applied.b2_application_key_id, "KEY-ID-A");
}

#[test]
fn a_failing_store_during_migration_leaves_no_plaintext_in_any_instance() {
    let migrated = migrate_from_legacy_with_secrets(&ApplicationConfig::default(), &HotkeysConfig::default(), &legacy_config(), Some(&FailingStore));
    assert_no_secret_in(&serde_json::to_string(&migrated.table).unwrap());
    assert!(migrated.table.instances.iter().all(|i| !has_inline_secrets(&i.settings)));
}
