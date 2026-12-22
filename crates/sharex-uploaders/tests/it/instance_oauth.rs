//! Per-instance OAuth 2.0 sign-in and refresh write-back (R008 §3.1, §3.9, ShareX#80). No network: a local mock token
//! endpoint and a `MemorySecretStore`.

use serde_json::json;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::instance_oauth::{
    self, authorize_instance, commit_sign_in, is_signed_in, oauth2_client_config_for, refresh_before_upload_at,
    sign_in_instance_with_config, sign_out_instance,
};
use sharex_uploaders::instance_secrets::try_apply_instance_to_config_with_secrets;
use sharex_uploaders::instances::DestinationInstance;
use sharex_uploaders::oauth::oauth2::OAuth2ClientConfig;
use sharex_uploaders::oauth::secrets::{MemorySecretStore, SecretStore};
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token, legacy_file_guard};
use sharex_uploaders::{Job, RouteStore, url};
use crate::support::{http_get_raw, serve_sequence};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// A "browser" that approves at once: it calls the loopback redirect with a code.
fn approve(auth_url: &str) {
    let q = url::parse_query(auth_url);
    let redirect = q.iter().find(|(k, _)| k == "redirect_uri").unwrap().1.clone();
    let state = q.iter().find(|(k, _)| k == "state").unwrap().1.clone();
    thread::spawn(move || {
        http_get_raw(&format!("{redirect}?code=the-code&state={state}"));
    });
}

fn mock_config(base: &str) -> OAuth2ClientConfig {
    let mut cfg = oauth2_client_config_for("Dropbox").unwrap();
    cfg.token_endpoint = format!("{base}/token");
    cfg
}

fn dropbox_instance(id: &str, name: &str) -> DestinationInstance {
    DestinationInstance {
        id: id.into(),
        name: name.into(),
        uploader: "Dropbox".into(),
        settings: json!({ "DropboxOAuth2Info": { "Client_ID": "app-id" }, "DropboxUploadPath": "ShareX/%y" }),
        accepts: Vec::new(),
        secret_ref: None,
    }
}

/// Seals instance `inst` with a ready account, as migration does.
fn seed_account(store: &MemorySecretStore, inst: &mut DestinationInstance, access: &str, refresh: &str, secret: &str) {
    let mut extra = std::collections::BTreeMap::new();
    extra.insert("DropboxOAuth2Info.client_secret".to_string(), secret.to_string());
    extra.insert("DropboxOAuth2Info.access_token".to_string(), access.to_string());
    extra.insert("DropboxOAuth2Info.refresh_token".to_string(), refresh.to_string());
    sharex_uploaders::instance_secrets::seal_instance(store, inst, Some(&extra)).unwrap();
}

fn legacy_config() -> UploadersConfig {
    let mut cfg = UploadersConfig::default();
    let mut info = OAuth2Info::new("legacy-id", "legacy-secret");
    info.token = Some(OAuth2Token { access_token: "LEGACY-ACCESS".into(), refresh_token: "LEGACY-REFRESH".into(), expires_in: 3600, ..Default::default() });
    cfg.dropbox_oauth2_info = Some(info);
    cfg
}

fn legacy_bytes(cfg: &UploadersConfig) -> String {
    let _guard = legacy_file_guard();
    serde_json::to_string(cfg).unwrap()
}

#[test]
fn client_config_covers_every_oauth2_uploader_and_no_other() {
    for u in ["Dropbox", "Imgur", "Gist", "OneDrive", "GoogleDrive", "Box", "YouTube", "GoogleCloudStorage"] {
        let c = oauth2_client_config_for(u).unwrap_or_else(|| panic!("{u}"));
        assert!(c.authorization_endpoint.starts_with("https://"), "{u}");
        assert!(c.token_endpoint.starts_with("https://"), "{u}");
        assert!(instance_oauth::account_key_for(u).is_some(), "{u}");
    }
    assert!(oauth2_client_config_for("Flickr").is_none());
    assert!(oauth2_client_config_for("AmazonS3").is_none());
    assert_eq!(oauth2_client_config_for("OneDrive").unwrap().scope, "offline_access files.readwrite");
}

#[test]
fn signing_in_instance_b_leaves_a_and_the_legacy_account_untouched() {
    let store = MemorySecretStore::new();
    let legacy = legacy_config();
    let legacy_before = legacy_bytes(&legacy);

    let mut a = dropbox_instance("id-a", "Dropbox A");
    seed_account(&store, &mut a, "TOKEN-A", "REFRESH-A", "secret-a");
    let a_entry_before = store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap();
    let a_json_before = serde_json::to_string(&a).unwrap();

    // The user typed the app's secret into B's settings JSON; applying the settings sealed it.
    let mut b = dropbox_instance("id-b", "Dropbox B");
    b.settings["DropboxOAuth2Info"]["Client_Secret"] = json!("secret-b");
    sharex_uploaders::instance_secrets::seal_instance(&store, &mut b, None).unwrap();
    assert!(!is_signed_in(&store, &b));
    let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"access_token":"TOKEN-B","refresh_token":"REFRESH-B","expires_in":3600,"token_type":"bearer"}"#)]);
    let who = sign_in_instance_with_config(
        &Job::default(),
        &store,
        &mut b,
        None,
        &mock_config(&base),
        approve,
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(who, "");
    { let r = recorded.lock().unwrap(); assert!(r[0].contains("client_secret=secret-b"), "{}", r[0]); }

    // A and the legacy account: byte for byte.
    assert_eq!(store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap(), a_entry_before);
    assert_eq!(serde_json::to_string(&a).unwrap(), a_json_before);
    assert_eq!(legacy_bytes(&legacy), legacy_before);

    // B is sealed with its own entry, and no JSON of it carries a credential.
    assert!(b.secret_ref.is_some() && b.secret_ref != a.secret_ref);
    assert!(is_signed_in(&store, &b) && is_signed_in(&store, &a));
    let table_json = serde_json::to_string(&[&a, &b]).unwrap();
    for secret in ["TOKEN-A", "REFRESH-A", "TOKEN-B", "REFRESH-B", "secret-a", "secret-b"] {
        assert!(!table_json.contains(secret), "{secret} leaked into instance JSON: {table_json}");
    }
    assert_eq!(b.settings["DropboxOAuth2Info"], json!({ "Client_ID": "app-id" }));
    assert_eq!(b.settings["DropboxUploadPath"], "ShareX/%y");

    // Applying each instance uploads as its own account, never the legacy one.
    let (cfg_a, _) = try_apply_instance_to_config_with_secrets(&legacy, &a, Some(&store)).unwrap();
    let (cfg_b, _) = try_apply_instance_to_config_with_secrets(&legacy, &b, Some(&store)).unwrap();
    assert_eq!(cfg_a.dropbox_oauth2_info.unwrap().token.unwrap().access_token, "TOKEN-A");
    let info_b = cfg_b.dropbox_oauth2_info.unwrap();
    assert_eq!(info_b.token.as_ref().unwrap().access_token, "TOKEN-B");
    assert_eq!(info_b.token.as_ref().unwrap().refresh_token, "REFRESH-B");
    assert_eq!(info_b.client_secret, "secret-b");
    assert!(!info_b.token.unwrap().is_expired());
}

#[test]
fn failure_timeout_and_cancel_change_nothing() {
    let store = MemorySecretStore::new();
    let mut a = dropbox_instance("id-a", "Dropbox A");
    seed_account(&store, &mut a, "TOKEN-A", "REFRESH-A", "secret-a");
    let b0 = dropbox_instance("id-b", "Dropbox B");
    let fallback = Some(("app-id".to_string(), "secret-b".to_string()));
    let entries_before = store.len();
    let a_entry = store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap();

    // Token endpoint refuses the code.
    let mut b = b0.clone();
    let (base, _) = serve_sequence(vec![("400 Bad Request", r#"{"error":"invalid_grant"}"#)]);
    let err = sign_in_instance_with_config(&Job::default(), &store, &mut b, fallback.clone(), &mock_config(&base), approve, Duration::from_secs(10)).unwrap_err();
    assert!(err.starts_with("Sign-in failed"), "{err}");
    assert!(!err.contains("secret-b"));
    assert_eq!(serde_json::to_string(&b).unwrap(), serde_json::to_string(&b0).unwrap());

    // The browser never comes back.
    let started = std::time::Instant::now();
    let err = sign_in_instance_with_config(&Job::default(), &store, &mut b, fallback.clone(), &mock_config("http://127.0.0.1:9"), |_| {}, Duration::from_millis(150)).unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(serde_json::to_string(&b).unwrap(), serde_json::to_string(&b0).unwrap());

    // Cancel.
    let job = Job::default();
    let cancel = job.cancel.clone();
    let err = sign_in_instance_with_config(&job, &store, &mut b, fallback, &mock_config("http://127.0.0.1:9"), move |_| cancel.store(true, Ordering::Relaxed), Duration::from_secs(10)).unwrap_err();
    assert!(err.contains("cancelled"), "{err}");

    // No client ID anywhere.
    let mut c = dropbox_instance("id-c", "C");
    c.settings = json!({});
    let err = sign_in_instance_with_config(&Job::default(), &store, &mut c, None, &mock_config("http://127.0.0.1:9"), |_| {}, Duration::from_millis(50)).unwrap_err();
    assert!(err.contains("Client_ID"), "{err}");

    assert!(b.secret_ref.is_none() && !is_signed_in(&store, &b));
    assert_eq!(store.len(), entries_before);
    assert_eq!(store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap(), a_entry);
}

#[test]
fn a_store_failure_at_commit_changes_nothing() {
    struct Failing;
    impl SecretStore for Failing {
        fn get(&self, _: &str) -> Result<Option<String>, sharex_uploaders::oauth::secrets::SecretError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), sharex_uploaders::oauth::secrets::SecretError> {
            Err(sharex_uploaders::oauth::secrets::SecretError::Backend("down".into()))
        }
        fn delete(&self, _: &str) -> Result<(), sharex_uploaders::oauth::secrets::SecretError> {
            Ok(())
        }
    }
    let (base, _) = serve_sequence(vec![("200 OK", r#"{"access_token":"T","expires_in":3600}"#)]);
    let signed = authorize_instance(&Job::default(), "Dropbox", ("app-id".into(), "s".into()), &mock_config(&base), approve, Duration::from_secs(10)).unwrap();
    let mut b = dropbox_instance("id-b", "B");
    let before = serde_json::to_string(&b).unwrap();
    let err = commit_sign_in(&Failing, &mut b, &signed).unwrap_err();
    assert!(err.contains("Nothing was changed"), "{err}");
    assert_eq!(serde_json::to_string(&b).unwrap(), before);
}

#[test]
fn sign_out_removes_only_this_instances_tokens() {
    let store = MemorySecretStore::new();
    let legacy = legacy_config();
    let mut a = dropbox_instance("id-a", "A");
    let mut b = dropbox_instance("id-b", "B");
    seed_account(&store, &mut a, "TOKEN-A", "REFRESH-A", "secret-a");
    seed_account(&store, &mut b, "TOKEN-B", "REFRESH-B", "secret-b");
    let a_entry = store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap();

    sign_out_instance(&store, &mut b).unwrap();
    assert!(!is_signed_in(&store, &b));
    assert!(is_signed_in(&store, &a));
    assert_eq!(store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap(), a_entry);
    assert!(b.secret_ref.is_some(), "stays sealed");
    // Signed out and sealed: it never falls back to the legacy account.
    let (cfg_b, _) = try_apply_instance_to_config_with_secrets(&legacy, &b, Some(&store)).unwrap();
    let token = cfg_b.dropbox_oauth2_info.and_then(|i| i.token);
    assert!(token.is_none_or(|t| t.access_token.is_empty()), "legacy token leaked into a signed-out instance");
}

#[test]
fn a_sealed_instance_without_an_account_object_never_uses_the_legacy_account() {
    let store = MemorySecretStore::new();
    let legacy = legacy_config();
    let mut b = dropbox_instance("id-b", "B");
    seed_account(&store, &mut b, "TOKEN-B", "REFRESH-B", "secret-b");
    // The settings JSON was edited and the account object removed.
    b.settings = json!({ "DropboxUploadPath": "x" });
    let (cfg, _) = try_apply_instance_to_config_with_secrets(&legacy, &b, Some(&store)).unwrap();
    assert!(cfg.dropbox_oauth2_info.is_none());
    // An instance that was never sealed uses the legacy account on purpose.
    let unsealed = DestinationInstance { secret_ref: None, ..b };
    let (cfg, _) = try_apply_instance_to_config_with_secrets(&legacy, &unsealed, Some(&store)).unwrap();
    assert_eq!(cfg.dropbox_oauth2_info.unwrap().token.unwrap().access_token, "LEGACY-ACCESS");
}

#[test]
fn a_refresh_writes_back_to_the_instance_entry_only() {
    let store = MemorySecretStore::new();
    let legacy = legacy_config();
    let legacy_before = legacy_bytes(&legacy);
    let mut a = dropbox_instance("id-a", "A");
    let mut b = dropbox_instance("id-b", "B");
    // Box refreshes in C# ShareX (Dropbox does not).
    for (inst, id) in [(&mut a, "id-a"), (&mut b, "id-b")] {
        inst.uploader = "Box".into();
        inst.settings = json!({ "BoxOAuth2Info": { "Client_ID": "box-app", "Token": { "ExpireDate": "2020-01-01T00:00:00Z" } } });
        let mut extra = std::collections::BTreeMap::new();
        extra.insert("BoxOAuth2Info.client_secret".to_string(), "box-secret".to_string());
        extra.insert("BoxOAuth2Info.access_token".to_string(), format!("OLD-{id}"));
        extra.insert("BoxOAuth2Info.refresh_token".to_string(), format!("REFRESH-{id}"));
        sharex_uploaders::instance_secrets::seal_instance(&store, inst, Some(&extra)).unwrap();
    }
    let a_entry = store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap();

    let (base, recorded) = serve_sequence(vec![("200 OK", r#"{"access_token":"NEW-B","refresh_token":"ROTATED-B","expires_in":3600,"token_type":"bearer"}"#)]);
    let (mut cfg, _) = try_apply_instance_to_config_with_secrets(&legacy, &b, Some(&store)).unwrap();
    assert!(cfg.box_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().is_expired());
    let report = refresh_before_upload_at(&Job::default(), &store, &b, &mut cfg, Some(&format!("{base}/token"))).unwrap();
    assert!(report.refreshed && report.warning.is_none());
    { let r = recorded.lock().unwrap(); assert!(r[0].contains("REFRESH-id-b") && r[0].contains("refresh_token"), "{}", r[0]); }
    // The upload sees the fresh token.
    let token = cfg.box_oauth2_info.as_ref().unwrap().token.clone().unwrap();
    assert_eq!((token.access_token.as_str(), token.refresh_token.as_str()), ("NEW-B", "ROTATED-B"));
    assert!(!token.is_expired());

    // It was written to B's entry only, and applying B again gives the new account without refreshing.
    assert_eq!(store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap(), a_entry);
    assert_eq!(legacy_bytes(&legacy), legacy_before);
    let (mut again, _) = try_apply_instance_to_config_with_secrets(&legacy, &b, Some(&store)).unwrap();
    let t = again.box_oauth2_info.as_ref().unwrap().token.clone().unwrap();
    assert_eq!((t.access_token.as_str(), t.refresh_token.as_str()), ("NEW-B", "ROTATED-B"));
    assert!(!t.is_expired(), "the new expiry is kept beside the token");
    assert!(!refresh_before_upload_at(&Job::default(), &store, &b, &mut again, Some("http://127.0.0.1:9/token")).unwrap().refreshed);
    // A's token is still the old one.
    let (cfg_a, _) = try_apply_instance_to_config_with_secrets(&legacy, &a, Some(&store)).unwrap();
    assert_eq!(cfg_a.box_oauth2_info.unwrap().token.unwrap().access_token, "OLD-id-a");
    assert!(!serde_json::to_string(&[&a, &b]).unwrap().contains("NEW-B"));
}

#[test]
fn dropbox_and_unsealed_instances_are_not_refreshed() {
    let store = MemorySecretStore::new();
    let legacy = legacy_config();
    let mut d = dropbox_instance("id-d", "D");
    seed_account(&store, &mut d, "TOKEN-D", "REFRESH-D", "s");
    d.settings["DropboxOAuth2Info"]["Token"] = json!({ "ExpireDate": "2020-01-01T00:00:00Z" });
    let (mut cfg, _) = try_apply_instance_to_config_with_secrets(&legacy, &d, Some(&store)).unwrap();
    assert!(!refresh_before_upload_at(&Job::default(), &store, &d, &mut cfg, Some("http://127.0.0.1:9/token")).unwrap().refreshed);
    let mut unsealed = dropbox_instance("id-u", "U");
    unsealed.uploader = "Box".into();
    assert!(!refresh_before_upload_at(&Job::default(), &store, &unsealed, &mut legacy.clone(), None).unwrap().refreshed);
}

/// A token endpoint that holds its reply until `release` is sent, so a test can act while a refresh is in flight.
fn serve_gated(body: &'static str) -> (String, std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (arrived_tx, arrived_rx) = std::sync::mpsc::channel::<()>();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 8192];
        let mut total = 0;
        // Read until the multipart/form body is complete enough (headers + some body), then signal.
        stream.set_read_timeout(Some(Duration::from_millis(300))).ok();
        while let Ok(n) = stream.read(&mut buf[total..]) {
            if n == 0 {
                break;
            }
            total += n;
        }
        arrived_tx.send(()).ok();
        release_rx.recv().ok();
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let _ = stream.write_all(reply.as_bytes());
    });
    (format!("http://{addr}/token"), release_tx, arrived_rx)
}

fn box_instance(store: &MemorySecretStore, id: &str) -> DestinationInstance {
    let mut inst = dropbox_instance(id, id);
    inst.uploader = "Box".into();
    inst.settings = json!({ "BoxOAuth2Info": { "Client_ID": "box-app", "Token": { "ExpireDate": "2020-01-01T00:00:00Z" } } });
    let mut extra = std::collections::BTreeMap::new();
    extra.insert("BoxOAuth2Info.client_secret".to_string(), "box-secret".to_string());
    extra.insert("BoxOAuth2Info.access_token".to_string(), "OLD-ACCESS".to_string());
    extra.insert("BoxOAuth2Info.refresh_token".to_string(), "OLD-REFRESH".to_string());
    sharex_uploaders::instance_secrets::seal_instance(store, &mut inst, Some(&extra)).unwrap();
    inst
}

/// Runs a refresh of `inst` on another thread, runs `during` while the token endpoint is holding its reply, then
/// releases it and returns what the refresh reported.
fn refresh_while(store: &Arc<MemorySecretStore>, inst: &DestinationInstance, during: impl FnOnce()) -> sharex_uploaders::instance_oauth::RefreshReport {
    let (endpoint, release, arrived) = serve_gated(r#"{"access_token":"REFRESHED","refresh_token":"REFRESHED-R","expires_in":3600,"token_type":"bearer"}"#);
    let (store2, inst2) = (store.clone(), inst.clone());
    let worker = thread::spawn(move || {
        let (mut cfg, _) = try_apply_instance_to_config_with_secrets(&UploadersConfig::default(), &inst2, Some(store2.as_ref())).unwrap();
        refresh_before_upload_at(&Job::default(), store2.as_ref(), &inst2, &mut cfg, Some(&endpoint)).unwrap()
    });
    arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    during();
    release.send(()).unwrap();
    worker.join().unwrap()
}

#[test]
fn a_refresh_that_finishes_after_a_new_sign_in_does_not_overwrite_it() {
    let store = Arc::new(MemorySecretStore::new());
    let mut inst = box_instance(&store, "id-1");
    let (base, _) = serve_sequence(vec![("200 OK", r#"{"access_token":"B-ACCESS","refresh_token":"B-REFRESH","expires_in":3600}"#)]);
    let mut cfg = oauth2_client_config_for("Box").unwrap();
    cfg.token_endpoint = format!("{base}/token");
    let signed = authorize_instance(&Job::default(), "Box", ("box-app".into(), "box-secret".into()), &cfg, approve, Duration::from_secs(10)).unwrap();
    let report = refresh_while(&store, &inst.clone(), || {
        commit_sign_in(store.as_ref(), &mut inst, &signed).unwrap();
    });
    assert!(report.refreshed, "this upload still uses its refreshed token");
    let entry = store.get(inst.secret_ref.as_deref().unwrap()).unwrap().unwrap();
    assert!(entry.contains("B-ACCESS") && entry.contains("B-REFRESH"), "{entry}");
    assert!(!entry.contains("REFRESHED"), "{entry}");
}

#[test]
fn a_sign_out_during_a_refresh_sticks() {
    let store = Arc::new(MemorySecretStore::new());
    let mut inst = box_instance(&store, "id-1");
    refresh_while(&store, &inst.clone(), || sign_out_instance(store.as_ref(), &mut inst).unwrap());
    assert!(!is_signed_in(store.as_ref(), &inst));
    let entry = store.get(inst.secret_ref.as_deref().unwrap()).unwrap().unwrap();
    assert!(!entry.contains("REFRESHED") && entry.contains("box-secret"), "{entry}");
}

#[test]
fn removing_the_instance_during_a_refresh_creates_no_entry() {
    let store = Arc::new(MemorySecretStore::new());
    let inst = box_instance(&store, "id-1");
    let key = inst.secret_ref.clone().unwrap();
    refresh_while(&store, &inst, || store.delete(&key).unwrap());
    assert!(store.get(&key).unwrap().is_none());
    assert!(store.is_empty());
}

#[test]
fn a_table_write_failure_rolls_back_memory_and_the_secret_entry() {
    let dir = sharex_test_support::temp_path("inst-oauth");
    // The routes "file" is a directory, so the atomic write fails after the secrets were written.
    let path = dir.join("FileTypeRoutes.json");
    std::fs::create_dir_all(&path).unwrap();
    let routes = RouteStore::load(&path, false);
    let store = MemorySecretStore::new();
    let mut a = dropbox_instance("id-a", "A");
    seed_account(&store, &mut a, "TOKEN-A", "REFRESH-A", "secret-a");
    let entry_before = store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap();
    let snapshot = instance_oauth::snapshot_entry(&store, &a).unwrap();
    let (base, _) = serve_sequence(vec![("200 OK", r#"{"access_token":"NEW","refresh_token":"NEW-R","expires_in":3600}"#)]);
    let signed = authorize_instance(&Job::default(), "Dropbox", ("app-id".into(), "s".into()), &mock_config(&base), approve, Duration::from_secs(10)).unwrap();

    let a_in = a.clone();
    let res = routes.update_or_undo(
        |table| {
            table.instances.push(a_in);
            let inst = table.instances.last_mut().unwrap();
            commit_sign_in(&store, inst, &signed)?;
            assert!(store.get(inst.secret_ref.as_deref().unwrap()).unwrap().unwrap().contains("NEW"));
            Ok(())
        },
        || instance_oauth::restore_entry(&store, &snapshot),
    );
    assert!(res.is_err());
    assert!(routes.snapshot().instances.is_empty(), "memory was rolled back");
    assert_eq!(store.get(a.secret_ref.as_deref().unwrap()).unwrap().unwrap(), entry_before);
}

#[test]
fn a_failed_write_back_is_reported_to_the_user() {
    use sharex_uploaders::oauth::secrets::SecretError;
    struct ReadOnly(MemorySecretStore);
    impl SecretStore for ReadOnly {
        fn get(&self, k: &str) -> Result<Option<String>, SecretError> {
            self.0.get(k)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Backend("keyring locked".into()))
        }
        fn delete(&self, k: &str) -> Result<(), SecretError> {
            self.0.delete(k)
        }
    }
    let inner = MemorySecretStore::new();
    let inst = box_instance(&inner, "id-1");
    let store = ReadOnly(inner);
    let (base, _) = serve_sequence(vec![("200 OK", r#"{"access_token":"N","refresh_token":"N-R","expires_in":3600}"#)]);
    let (mut cfg, _) = try_apply_instance_to_config_with_secrets(&UploadersConfig::default(), &inst, Some(&store)).unwrap();
    let report = refresh_before_upload_at(&Job::default(), &store, &inst, &mut cfg, Some(&format!("{base}/token"))).unwrap();
    assert!(report.refreshed);
    let warning = report.warning.expect("the user is told");
    assert!(warning.contains("sign in") && warning.contains("keyring locked") && !warning.contains("N-R"), "{warning}");
    assert_eq!(cfg.box_oauth2_info.unwrap().token.unwrap().access_token, "N", "this upload still uses the new token");
}

fn flickr_instance(id: &str, name: &str) -> DestinationInstance {
    DestinationInstance {
        id: id.into(),
        name: name.into(),
        uploader: "Flickr".into(),
        accepts: vec![sharex_uploaders::instances::PremadeFileType::Images],
        settings: json!({ "DirectLink": true }),
        secret_ref: None,
    }
}

#[test]
fn flickr_oauth1_per_instance_sign_in_isolation_and_sign_out() {
    let store = MemorySecretStore::new();
    let mut legacy = UploadersConfig::default();
    let mut legacy_info = sharex_uploaders::oauth::OAuthInfo::new("legacy-ck", "legacy-cs");
    legacy_info.user_token = "LEGACY-FLICKR-TOK".into();
    legacy_info.user_secret = "LEGACY-FLICKR-SEC".into();
    legacy.flickr_oauth_info = Some(legacy_info);
    let legacy_before = legacy_bytes(&legacy);

    assert!(instance_oauth::is_oauth1_uploader("Flickr"));
    assert!(instance_oauth::supports_instance_sign_in("Flickr"));
    assert_eq!(instance_oauth::account_key_for("Flickr"), Some("FlickrOAuthInfo"));
    assert_eq!(instance_oauth::legacy_oauth1_consumer_for("Flickr", &legacy), Some(("legacy-ck".into(), "legacy-cs".into())));

    let mut a = flickr_instance("fl-a", "Flickr A");
    a.settings["FlickrOAuthInfo"] = json!({ "ConsumerKey": "ck-a", "ConsumerSecret": "cs-a" });
    sharex_uploaders::instance_secrets::seal_instance(&store, &mut a, None).unwrap();
    assert!(!is_signed_in(&store, &a));
    assert_eq!(instance_oauth::resolve_oauth1_consumer(&store, &a, None).unwrap(), ("ck-a".into(), "cs-a".into()));

    // Instance B falls back to legacy consumer key/secret (never legacy tokens).
    let b = flickr_instance("fl-b", "Flickr B");
    assert_eq!(
        instance_oauth::resolve_oauth1_consumer(&store, &b, instance_oauth::legacy_oauth1_consumer_for("Flickr", &legacy)).unwrap(),
        ("legacy-ck".into(), "legacy-cs".into())
    );

    // Mock OAuth 1.0a request_token + access_token for A.
    let (base, recorded) = serve_sequence(vec![
        ("200 OK", "oauth_callback_confirmed=true&oauth_token=REQ-A&oauth_token_secret=REQ-SEC-A"),
        ("200 OK", "oauth_token=USER-TOK-A&oauth_token_secret=USER-SEC-A"),
    ]);
    let endpoints = instance_oauth::OAuth1Endpoints {
        request_token_url: format!("{base}/request_token"),
        authorize_url: format!("{base}/authorize"),
        access_token_url: format!("{base}/access_token"),
    };
    let pending = instance_oauth::begin_oauth1_at(&Job::default(), "Flickr", ("ck-a".into(), "cs-a".into()), &endpoints).unwrap();
    assert!(pending.url.starts_with(&format!("{base}/authorize?oauth_token=REQ-A")), "unexpected OAuth1 authorize URL prefix");
    assert!(pending.url.ends_with("&perms=write"), "unexpected OAuth1 authorize URL suffix");

    // Complete using a full callback URL containing oauth_verifier.
    let signed = instance_oauth::complete_oauth1(
        &Job::default(),
        &pending,
        "https://getsharex.com/callback/?oauth_token=REQ-A&oauth_verifier=VERIF-123#frag",
    )
    .unwrap();
    instance_oauth::commit_oauth1_sign_in(&store, &mut a, &signed).unwrap();
    assert!(is_signed_in(&store, &a));
    assert!(!is_signed_in(&store, &b));
    assert!(recorded.lock().unwrap()[1].contains("oauth_verifier=VERIF-123"));

    // Tokens and consumer secret MUST NOT appear in instance JSON (FileTypeRoutes.json).
    let a_json = serde_json::to_string(&a).unwrap();
    for needle in ["cs-a", "USER-TOK-A", "USER-SEC-A", "REQ-A", "REQ-SEC-A", "VERIF-123"] {
        assert!(!a_json.contains(needle), "Flickr instance JSON leaked a sensitive value");
    }
    assert!(a_json.contains("\"ConsumerKey\":\"ck-a\""), "{a_json}");
    assert!(!sharex_uploaders::instance_secrets::has_inline_secrets(&a.settings));

    // Hydrating A applies A's own tokens, never legacy's.
    let (cfg_a, _) = try_apply_instance_to_config_with_secrets(&legacy, &a, Some(&store)).unwrap();
    let info_a = cfg_a.flickr_oauth_info.unwrap();
    assert_eq!(info_a.consumer_key, "ck-a");
    assert_eq!(info_a.consumer_secret, "cs-a");
    assert_eq!(info_a.user_token, "USER-TOK-A");
    assert_eq!(info_a.user_secret, "USER-SEC-A");
    assert_eq!(legacy_bytes(&legacy), legacy_before);

    // Sign out A: clears user tokens, preserves ConsumerKey + consumer_secret so A can sign in again.
    sign_out_instance(&store, &mut a).unwrap();
    assert!(!is_signed_in(&store, &a));
    assert_eq!(instance_oauth::resolve_oauth1_consumer(&store, &a, None).unwrap(), ("ck-a".into(), "cs-a".into()));
    let (cfg_a_out, _) = try_apply_instance_to_config_with_secrets(&legacy, &a, Some(&store)).unwrap();
    let info_a_out = cfg_a_out.flickr_oauth_info.unwrap();
    assert!(info_a_out.user_token.is_empty() && info_a_out.user_secret.is_empty(), "signed-out instance must not inherit legacy tokens");
    assert_eq!(legacy_bytes(&legacy), legacy_before);

    // Also verify B (unsealed) is untouched.
    assert!(b.secret_ref.is_none());
}

#[test]
fn normalize_pasted_verifier_handles_pins_callbacks_and_rejects_bad_input() {
    use sharex_uploaders::oauth::pasted::normalize_pasted_verifier;
    assert_eq!(normalize_pasted_verifier("  123-456-789  ").unwrap(), "123-456-789");
    assert_eq!(
        normalize_pasted_verifier("https://getsharex.com/callback/?oauth_token=abc&oauth_verifier=xyz789#done").unwrap(),
        "xyz789"
    );
    assert!(normalize_pasted_verifier("").is_err());
    assert!(normalize_pasted_verifier("   ").is_err());
    assert!(normalize_pasted_verifier("abc def").is_err());
    assert!(normalize_pasted_verifier("https://getsharex.com/callback/?error=denied").is_err());
    assert!(normalize_pasted_verifier("https://getsharex.com/callback/?oauth_token=only").is_err());
    assert!(normalize_pasted_verifier("https://getsharex.com/callback/?oauth_verifier=a&oauth_verifier=b").is_err());
}
