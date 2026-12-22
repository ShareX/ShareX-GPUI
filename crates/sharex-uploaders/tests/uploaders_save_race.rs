//! #1817: the command line and the app save `UploadersConfig.json` at the same time, and a save removes the secret
//! store entries it replaced. A copy that is older than the file must not write the id of an entry that is gone: the
//! file would point at a secret that is not there any more, and the upload that needs it would be refused.

use sharex_core::paths::AppPaths;
use sharex_uploaders::config::UploadersConfig;
use sharex_uploaders::oauth::secrets::DEFAULT_SERVICE_NAME;
use sharex_uploaders::oauth::{OAuth2Info, OAuth2Token};
use sharex_uploaders::sys::{OsSecretError, OsSecrets};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The secret store of the tests, so that the values the settings file keeps out of itself can be checked on a
/// machine without a Keychain.
#[derive(Default)]
struct TestSecrets {
    entries: Mutex<BTreeMap<(String, String), String>>,
}

impl OsSecrets for TestSecrets {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, OsSecretError> {
        let key = (service.to_string(), account.to_string());
        Ok(self.entries.lock().unwrap().get(&key).cloned())
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), OsSecretError> {
        let key = (service.to_string(), account.to_string());
        self.entries.lock().unwrap().insert(key, secret.to_string());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), OsSecretError> {
        let key = (service.to_string(), account.to_string());
        self.entries.lock().unwrap().remove(&key);
        Ok(())
    }
}

/// The secret store the tests use. It is one for the whole test binary: the settings of one test must not be written
/// to the store of another one.
fn store() -> Arc<TestSecrets> {
    static STORE: OnceLock<Arc<TestSecrets>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let store = Arc::new(TestSecrets::default());
            sharex_uploaders::sys::set_test_secret_store(Some(store.clone()));
            store
        })
        .clone()
}

/// A settings folder of the test, with the secret store set up as it is off Windows.
fn folder(label: &str) -> (AppPaths, PathBuf) {
    // The store of the tests is put in place before anything is saved, so that no value goes to the Keychain.
    let _ = store();
    let dir = sharex_test_support::temp_dir(format!("uploaders-race-{label}"));
    let paths = AppPaths { personal_folder: dir, portable: false, sandbox: false };
    // The values go into the secret store, as they do off Windows.
    sharex_uploaders::legacy_secrets::set_up_secret_store(&paths);
    let path = paths.uploaders_config_file("", false);
    (paths, path)
}

/// The settings of a Box account whose token is in the secret store.
fn config_with_token(access: &str) -> UploadersConfig {
    let mut config = UploadersConfig::default();
    let mut info = OAuth2Info::new("client-id", "client-secret");
    info.token = Some(OAuth2Token {
        access_token: access.into(),
        refresh_token: "refresh".into(),
        expires_in: 3600,
        ..Default::default()
    });
    config.box_oauth2_info = Some(info);
    config
}

/// Sets the token of the Box account of the settings.
fn set_token(config: &mut UploadersConfig, access: &str) {
    config.box_oauth2_info.as_mut().unwrap().token.as_mut().unwrap().access_token = access.into();
}

/// The id of the secret store entry the token is kept under, when the settings file keeps it there.
fn token_id(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let token = value.pointer("/BoxOAuth2Info/Token/access_token")?.as_str()?;
    token.strip_prefix(sharex_uploaders::legacy_secrets::STORE_PREFIX).map(str::to_string)
}

/// The token the settings file holds.
fn token_in_file(path: &Path) -> String {
    UploadersConfig::load(path, None).box_oauth2_info.unwrap().token.unwrap().access_token
}

/// Whether the secret store still holds the entry of `id`.
fn store_holds(id: &str) -> bool {
    let account = sharex_uploaders::legacy_secrets::store_account(id);
    store().get(DEFAULT_SERVICE_NAME, &account).unwrap().is_some()
}

#[test]
fn the_command_line_save_keeps_the_token_the_app_wrote() {
    let (_paths, path) = folder("cli-after-app");
    // The file starts with a protected token (secret store off Windows, DPAPI on Windows).
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();
    let first_id = token_id(&path);

    // The command line reads the file, and the app writes a new token while the upload runs.
    let mut command_line = UploadersConfig::load(&path, None);
    let mut app = UploadersConfig::load(&path, None);
    set_token(&mut app, "second");
    app.save(&path, None).unwrap();
    let app_id = token_id(&path);
    if !sharex_uploaders::sys::HAS_DPAPI {
        assert_ne!(
            first_id.as_deref().expect("the token is kept in the secret store"),
            app_id.as_deref().expect("the token is kept in the secret store"),
            "the app stored the new token under a new id"
        );
    }

    // The command line writes what it read: the file keeps the token the app wrote.
    command_line.save(&path, None).unwrap();

    if !sharex_uploaders::sys::HAS_DPAPI {
        let app_id = app_id.expect("the token is kept in the secret store");
        assert_eq!(
            token_id(&path).expect("the token is kept in the secret store"),
            app_id,
            "the command line wrote the id the app replaced back into the file"
        );
        assert!(store_holds(&app_id), "the file points at a secret store entry that is gone");
    }
    assert_eq!(token_in_file(&path), "second", "the file kept the token the app wrote");
}

#[test]
fn the_app_save_keeps_the_token_the_command_line_wrote() {
    let (_paths, path) = folder("app-after-cli");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    // The app reads the file, and the command line replaces the token while the app runs.
    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    set_token(&mut command_line, "second");
    command_line.save(&path, None).unwrap();
    let command_line_id = token_id(&path);

    // The app saves the copy it holds: the file keeps the token the command line wrote.
    app.save(&path, None).unwrap();

    if !sharex_uploaders::sys::HAS_DPAPI {
        let command_line_id = command_line_id.expect("the token is kept in the secret store");
        assert_eq!(
            token_id(&path).expect("the token is kept in the secret store"),
            command_line_id,
            "the app wrote the id the command line replaced back into the file"
        );
        assert!(store_holds(&command_line_id), "the file points at a secret store entry that is gone");
    }
    assert_eq!(token_in_file(&path), "second", "the file kept the token the command line wrote");
}

#[test]
fn a_token_the_copy_changed_is_not_taken_from_the_file() {
    let (_paths, path) = folder("changed");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    // The app changes the token and the command line changes it too: the one that is written last wins.
    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    set_token(&mut app, "app-token");
    set_token(&mut command_line, "cli-token");
    app.save(&path, None).unwrap();
    command_line.save(&path, None).unwrap();

    assert_eq!(token_in_file(&path), "cli-token", "the last writer keeps its token");
    if !sharex_uploaders::sys::HAS_DPAPI {
        let id = token_id(&path).expect("the token is kept in the secret store");
        assert!(store_holds(&id), "the file points at a secret store entry that is gone");
    }
}

#[test]
fn a_secret_the_store_lost_is_stored_again_under_a_new_id() {
    if sharex_uploaders::sys::HAS_DPAPI {
        // On Windows values are DPAPI blobs inline in the file, not OS secret-store ids.
        return;
    }
    let (_paths, path) = folder("lost-secret");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();
    let id = token_id(&path).expect("the token is kept in the secret store");

    // The copy that holds the token, and the secret store that loses the entry (a keychain that was reset).
    let mut config = UploadersConfig::load(&path, None);
    store().delete(DEFAULT_SERVICE_NAME, &sharex_uploaders::legacy_secrets::store_account(&id)).unwrap();

    config.save(&path, None).unwrap();

    let new_id = token_id(&path).expect("the token is kept in the secret store");
    assert_ne!(new_id, id, "the file still points at the entry that is gone");
    assert!(store_holds(&new_id), "the file points at an entry that is not there");
    assert_eq!(token_in_file(&path), "first", "the token is still the one that was there");
}

#[test]
fn a_value_the_user_cleared_is_not_taken_back_from_the_file() {
    let (_paths, path) = folder("cleared");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    // The user clears the token in the app, and the command line holds an older copy of the settings.
    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    app.legacy_secrets.forget_pointer("/BoxOAuth2Info/Token/access_token");
    app.box_oauth2_info.as_mut().unwrap().token.as_mut().unwrap().access_token = String::new();
    app.save(&path, None).unwrap();

    command_line.save(&path, None).unwrap();

    let config = UploadersConfig::load(&path, None);
    let token = config.box_oauth2_info.unwrap().token.unwrap();
    assert!(token.access_token.is_empty(), "the token the user cleared is back");
}

#[test]
fn an_account_another_process_signed_in_to_is_kept_by_a_stale_copy() {
    let (_paths, path) = folder("new-account");
    // The command line reads the settings: there is no account yet.
    let mut command_line = UploadersConfig::load(&path, None);
    assert!(command_line.box_oauth2_info.is_none(), "the settings hold an account");

    // The app signs in to an account while the command line holds the copy it read.
    let mut app = config_with_token("app-token");
    app.save(&path, None).unwrap();
    let app_id = token_id(&path);

    // The command line writes the copy it holds: the account the app signed in to stays.
    command_line.save(&path, None).unwrap();

    if !sharex_uploaders::sys::HAS_DPAPI {
        let app_id = app_id.expect("the token is kept in the secret store");
        assert_eq!(
            token_id(&path).expect("the account the app signed in to is gone"),
            app_id,
            "the command line wrote an id of its own over the one the app stored"
        );
        assert!(store_holds(&app_id), "the secret store entry of the new account is gone");
    }
    assert_eq!(token_in_file(&path), "app-token", "the file kept another token");
}

#[test]
fn a_token_the_user_signed_out_of_is_not_taken_back_from_the_file() {
    let (_paths, path) = folder("signed-out");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    // The app signs the account out while the command line holds the file.
    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    app.legacy_secrets.forget_prefix("/BoxOAuth2Info/");
    app.box_oauth2_info = None;
    app.save(&path, None).unwrap();

    // The command line writes what it read: the account stays signed out.
    command_line.save(&path, None).unwrap();

    let config = UploadersConfig::load(&path, None);
    assert!(config.box_oauth2_info.is_none(), "the account was signed in again by the file on disk");
}

#[test]
fn ui_sign_out_keeping_client_object_with_no_token_is_not_resurrected_by_stale_copy() {
    let (_paths, path) = folder("ui-sign-out");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    // The UI disconnects by keeping OAuth2Info with client credentials and Token: None.
    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    app.legacy_secrets.forget_prefix("/BoxOAuth2Info/");
    app.box_oauth2_info = Some(OAuth2Info::new("client-id", "client-secret"));
    app.save(&path, None).unwrap();

    // The stale CLI copy saves: the account stays signed out (Token: None) and keeps its client credentials.
    command_line.save(&path, None).unwrap();

    let config = UploadersConfig::load(&path, None);
    let info = config.box_oauth2_info.expect("client object should remain");
    assert_eq!(info.client_id, "client-id");
    assert!(info.token.is_none(), "UI sign-out token was resurrected by stale copy");
}

#[test]
fn ui_sign_in_adding_token_to_existing_client_object_is_kept_by_stale_copy() {
    let (_paths, path) = folder("ui-sign-in");
    // Start with a signed-out OAuth2Info object (client credentials present, Token: None).
    let mut initial = UploadersConfig::default();
    initial.box_oauth2_info = Some(OAuth2Info::new("client-id", "client-secret"));
    initial.save(&path, None).unwrap();

    let mut command_line = UploadersConfig::load(&path, None);
    assert!(command_line.box_oauth2_info.as_ref().unwrap().token.is_none());

    // The UI signs in, populating Token on the existing OAuth2Info object.
    let mut app = UploadersConfig::load(&path, None);
    app.box_oauth2_info.as_mut().unwrap().token = Some(OAuth2Token {
        access_token: "ui-signed-in-token".into(),
        refresh_token: "ui-refresh".into(),
        expires_in: 3600,
        ..Default::default()
    });
    app.save(&path, None).unwrap();
    let app_id = token_id(&path);

    // The stale CLI copy saves: the new Token from the UI is adopted and its secret store entry stays intact.
    command_line.save(&path, None).unwrap();

    if !sharex_uploaders::sys::HAS_DPAPI {
        let app_id = app_id.expect("the token is kept in the secret store");
        assert_eq!(
            token_id(&path).expect("the token adopted from disk is kept in the secret store"),
            app_id,
            "the stale copy overwrote the secret store id"
        );
        assert!(store_holds(&app_id), "the secret store entry of the signed-in token is gone");
    }
    assert_eq!(token_in_file(&path), "ui-signed-in-token");
}

#[test]
fn save_disk_merge_preserves_shared_refresh_coordinator() {
    let (_paths, path) = folder("coordinator-survives-merge");
    let mut first = config_with_token("first");
    first.save(&path, None).unwrap();

    let mut app = UploadersConfig::load(&path, None);
    let mut command_line = UploadersConfig::load(&path, None);
    let shared_coordinator = app.refresh_coordinator.clone();

    // CLI updates the token on disk so app.save() performs a real disk merge.
    set_token(&mut command_line, "second");
    command_line.save(&path, None).unwrap();

    app.save(&path, None).unwrap();

    // Record a refresh on the cloned coordinator and verify app.refresh_coordinator still shares state.
    let expected = OAuth2Token {
        access_token: "coord-access".into(),
        refresh_token: "coord-refresh".into(),
        expires_in: 3600,
        ..Default::default()
    };
    assert_eq!(shared_coordinator.refresh("r-shared", |_| Some(expected.clone())), Some(expected.clone()));
    assert_eq!(
        app.refresh_coordinator.refresh("r-shared", |_| panic!("coordinator state was clobbered by disk merge")),
        Some(expected)
    );
}
