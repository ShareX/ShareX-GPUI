//! Secret isolation for destination instances (R008 §3.9): credentials are moved out of
//! `FileTypeRoutes.json` into a [`SecretStore`] and put back in memory only while an upload runs.
//!
//! A secret is addressed by a path: a dotted JSON path inside the instance settings (`"SecretAccessKey"`,
//! `"CheveretoUploader.APIKey"`), or `"<ConfigKey>.<field>"` for the OAuth accounts of `UploadersConfig`
//! (`"DropboxOAuth2Info.access_token"`), whose secret fields never serialize.

use crate::config::UploadersConfig;
use crate::instances::DestinationInstance;
use crate::oauth::secrets::{SecretError, SecretStore};
use crate::oauth::{OAuth2Info, OAuth2Token, OAuthInfo};
use serde_json::Value;
use std::collections::BTreeMap;
use sharex_l10n::{tr, uploaders as s};

/// Setting names that hold a credential, matched at any depth of an instance's settings.
pub const SECRET_KEYS: &[&str] = &[
    "SecretAccessKey",
    "UserAPIKey",
    "APIKey",
    "Password",
    "Passphrase",
    "PastePassword",
    "UserKey",
    "Auth_token",
    "B2ApplicationKey",
    "AzureStorageAccountAccessKey",
    "OwnCloudPassword",
    "SeafileAuthToken",
    "SeafileEncryptedLibraryPassword",
    "SeafileSharePassword",
    "ImmichAPIKey",
    "VgymeUserKey",
    "Paste_eeUserKey",
    "UpasteUserKey",
    "OneTimeSecretAPIKey",
    "PuushAPIKey",
    "MegaPassword",
    "MegaSessionID",
    "MegaMasterKey",
    "MediaFirePassword",
    "SendSpacePassword",
    "StreamablePassword",
    "SulAPIKey",
    "LocalhostrPassword",
    "EmailPassword",
    "FirebaseWebAPIKey",
    "YourlsSignature",
    "YourlsPassword",
    "PolrAPIKey",
    "ZeroWidthShortenerToken",
    "Client_Secret",
    "ConsumerSecret",
    "AuthToken",
    "UserToken",
];

const OAUTH2_KEYS: &[&str] = &[
    "ImgurOAuth2Info",
    "GistOAuth2Info",
    "DropboxOAuth2Info",
    "OneDriveV2OAuth2Info",
    "GoogleDriveOAuth2Info",
    "BoxOAuth2Info",
    "YouTubeOAuth2Info",
    "GoogleCloudStorageOAuth2Info",
];
const OAUTH1_KEYS: &[&str] = &["FlickrOAuthInfo"];

/// The `UploadersConfig` OAuth account keys an uploader signs in with.
pub fn oauth_keys_for(uploader: &str) -> &'static [&'static str] {
    match uploader {
        "Imgur" => &["ImgurOAuth2Info"],
        "Gist" => &["GistOAuth2Info"],
        "Dropbox" => &["DropboxOAuth2Info"],
        "OneDrive" => &["OneDriveV2OAuth2Info"],
        "GoogleDrive" => &["GoogleDriveOAuth2Info"],
        "Box" => &["BoxOAuth2Info"],
        "YouTube" => &["YouTubeOAuth2Info"],
        "GoogleCloudStorage" => &["GoogleCloudStorageOAuth2Info"],
        "Flickr" => &["FlickrOAuthInfo"],
        _ => &[],
    }
}

fn is_oauth_path(path: &str) -> bool {
    path.split_once('.').is_some_and(|(k, _)| OAUTH2_KEYS.contains(&k) || OAUTH1_KEYS.contains(&k))
}

fn oauth2_slot<'a>(cfg: &'a mut UploadersConfig, key: &str) -> Option<&'a mut Option<OAuth2Info>> {
    Some(match key {
        "ImgurOAuth2Info" => &mut cfg.imgur_oauth2_info,
        "GistOAuth2Info" => &mut cfg.gist_oauth2_info,
        "DropboxOAuth2Info" => &mut cfg.dropbox_oauth2_info,
        "OneDriveV2OAuth2Info" => &mut cfg.onedrive_v2_oauth2_info,
        "GoogleDriveOAuth2Info" => &mut cfg.google_drive_oauth2_info,
        "BoxOAuth2Info" => &mut cfg.box_oauth2_info,
        "YouTubeOAuth2Info" => &mut cfg.youtube_oauth2_info,
        "GoogleCloudStorageOAuth2Info" => &mut cfg.google_cloud_storage_oauth2_info,
        _ => return None,
    })
}

/// The in-memory account slot of an OAuth 2.0 `key`, for the instance refresh write-back.
pub(crate) fn oauth2_slot_mut<'a>(cfg: &'a mut UploadersConfig, key: &str) -> Option<&'a mut Option<OAuth2Info>> {
    oauth2_slot(cfg, key)
}

fn oauth2_ref<'a>(cfg: &'a UploadersConfig, key: &str) -> Option<&'a Option<OAuth2Info>> {
    Some(match key {
        "ImgurOAuth2Info" => &cfg.imgur_oauth2_info,
        "GistOAuth2Info" => &cfg.gist_oauth2_info,
        "DropboxOAuth2Info" => &cfg.dropbox_oauth2_info,
        "OneDriveV2OAuth2Info" => &cfg.onedrive_v2_oauth2_info,
        "GoogleDriveOAuth2Info" => &cfg.google_drive_oauth2_info,
        "BoxOAuth2Info" => &cfg.box_oauth2_info,
        "YouTubeOAuth2Info" => &cfg.youtube_oauth2_info,
        "GoogleCloudStorageOAuth2Info" => &cfg.google_cloud_storage_oauth2_info,
        _ => return None,
    })
}

fn oauth1_slot<'a>(cfg: &'a mut UploadersConfig, key: &str) -> Option<&'a mut Option<OAuthInfo>> {
    Some(match key {
        "FlickrOAuthInfo" => &mut cfg.flickr_oauth_info,
        _ => return None,
    })
}

pub(crate) fn oauth1_ref<'a>(cfg: &'a UploadersConfig, key: &str) -> Option<&'a Option<OAuthInfo>> {
    Some(match key {
        "FlickrOAuthInfo" => &cfg.flickr_oauth_info,
        _ => return None,
    })
}

/// The non-serializing OAuth secrets of the accounts `uploader` uses, read from the in-memory config.
pub fn config_oauth_secrets(uploader: &str, config: &UploadersConfig) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut put = |key: &str, field: &str, value: &str| {
        if !value.is_empty() {
            out.insert(format!("{key}.{field}"), value.to_string());
        }
    };
    for key in oauth_keys_for(uploader) {
        if let Some(Some(info)) = oauth2_ref(config, key) {
            put(key, "client_secret", &info.client_secret);
            if let Some(t) = &info.token {
                put(key, "access_token", &t.access_token);
                put(key, "refresh_token", &t.refresh_token);
            }
        }
        if let Some(Some(info)) = oauth1_ref(config, key) {
            put(key, "consumer_secret", &info.consumer_secret);
            put(key, "consumer_private_key", &info.consumer_private_key);
            put(key, "auth_secret", &info.auth_secret);
            put(key, "auth_verifier", &info.auth_verifier);
            put(key, "user_secret", &info.user_secret);
        }
    }
    out
}

/// What a sealed instance's settings show in place of a stored credential, so the settings can be edited and saved:
/// leave it to keep the credential, type a value to replace it, empty it to clear it. It is never sent as a credential.
pub const SEALED_MARKER: &str = "<stored securely>";

/// Names (case-insensitive, contains) of a custom uploader's headers, arguments and parameters that carry a credential.
const SENSITIVE_NAME_PARTS: &[&str] = &["authorization", "api-key", "api_key", "apikey", "token", "secret", "password", "passwd", "signature"];

fn is_sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SENSITIVE_NAME_PARTS.iter().any(|p| lower.contains(p))
}

/// The maps of a custom uploader whose sensitive entries are credentials.
fn is_custom_map(name: &str) -> bool {
    ["Headers", "Arguments", "Parameters"].iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Removes every credential from `settings` and returns them by path (non-empty ones only). The keys are removed, not
/// blanked: a settings merge over the legacy config then keeps the legacy value. Use this for an instance that has no
/// secret store (it falls back to the legacy account); a sealed instance's credentials go to its store with
/// [`store_settings_secrets`].
pub fn extract_instance_secrets(settings: &mut Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    walk(settings, "", false, &mut out);
    out
}

fn walk(value: &mut Value, prefix: &str, custom_map: bool, out: &mut BTreeMap<String, String>) {
    let Value::Object(map) = value else { return };
    let keys: Vec<String> = map.keys().cloned().collect();
    for k in keys {
        let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        // A name with a dot cannot be addressed by a dotted path; it stays where it is.
        let secret = !k.contains('.') && (SECRET_KEYS.contains(&k.as_str()) || (custom_map && is_sensitive_name(&k)));
        let Some(v) = map.get_mut(&k) else { continue };
        if secret {
            if let Value::String(text) = v {
                let text = std::mem::take(text);
                if !text.is_empty() && text != SEALED_MARKER {
                    out.insert(path, text);
                }
                map.remove(&k);
            }
        } else if v.is_object() {
            walk(v, &path, is_custom_map(&k), out);
        } else if let Value::Array(items) = v {
            // A list of accounts (`FTPAccountList`): each object is addressed by its index (`FTPAccountList.0.Password`).
            for (i, item) in items.iter_mut().enumerate() {
                walk(item, &format!("{path}.{i}"), false, out);
            }
        }
    }
}

/// The suffix of the store entry that holds the fingerprint of a list element (`FTPAccountList.0#id`).
const ID_SUFFIX: &str = "#id";

/// Who a list element is, for the fingerprint kept beside its secrets: an FTP account by `Protocol`, `Host`, `Port` and
/// `Username`; any other element by all of its scalar settings that are not credentials.
fn element_fingerprint(element: &Value) -> String {
    let Value::Object(map) = element else { return String::new() };
    let ftp_like = map.contains_key("Protocol") && map.contains_key("Host");
    let mut parts: Vec<String> = map
        .iter()
        .filter(|(k, v)| {
            !SECRET_KEYS.contains(&k.as_str())
                && !v.is_object()
                && !v.is_array()
                && (!ftp_like || ["Protocol", "Host", "Port", "Username"].contains(&k.as_str()))
        })
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    parts.sort();
    crate::crypto::sha256_hex(parts.join("\n").as_bytes())
}

/// The path of the list element a secret path (`FTPAccountList.1.Password`) belongs to, when its settings hold a list.
fn element_of(settings: &Value, path: &str) -> Option<String> {
    let mut cur = settings;
    let mut done = Vec::new();
    for part in path.split('.') {
        done.push(part);
        cur = match cur {
            Value::Array(items) => {
                let item = items.get(part.parse::<usize>().ok()?)?;
                return item.is_object().then(|| done.join("."));
            }
            Value::Object(map) => map.get(part)?,
            _ => return None,
        };
    }
    None
}

fn element_at<'a>(settings: &'a Value, element: &str) -> Option<&'a Value> {
    element.split('.').try_fold(settings, |cur, part| match cur {
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        Value::Object(map) => map.get(part),
        _ => None,
    })
}

fn set_path(settings: &mut Value, path: &str, value: String) {
    let mut cur = settings;
    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        if let Value::Array(items) = cur {
            // An index into a list of accounts; a list that is shorter than the path is left alone.
            let Some(item) = part.parse::<usize>().ok().and_then(|i| items.get_mut(i)) else { return };
            if last {
                *item = Value::String(value);
                return;
            }
            cur = item;
            continue;
        }
        if !cur.is_object() {
            return;
        }
        let map = cur.as_object_mut().unwrap();
        if last {
            map.insert(part.to_string(), Value::String(value));
            return;
        }
        // Settings that lack the list a stored `List.0.Password` belongs to are left alone: no `{ "0": ... }` is made.
        if !map.contains_key(part) && parts.peek().is_some_and(|next| next.parse::<usize>().is_ok()) {
            return;
        }
        cur = map.entry(part.to_string()).or_insert_with(|| Value::Object(Default::default()));
    }
}

/// The current settings of `uploader` with its credentials still inline, and the OAuth credentials that never
/// serialize with them. The caller seals both into a store ([`seal_instance`]) or strips them ([`strip_secrets`]).
pub fn snapshot_with_secrets_from_config(uploader: &str, config: &UploadersConfig) -> (Value, BTreeMap<String, String>) {
    (crate::instances::snapshot_settings_from_config(uploader, config), config_oauth_secrets(uploader, config))
}

/// Drops every credential from `settings` (an instance with no secret store uses the legacy account instead).
pub fn strip_secrets(settings: &mut Value) {
    extract_instance_secrets(settings);
}

/// The secret-store key of an instance.
pub fn instance_secret_key(uploader: &str, instance_id: &str) -> String {
    format!("instance:{}:{instance_id}", uploader.to_ascii_lowercase())
}

/// Stores `secrets` for an instance; `None` when there are none.
pub fn save_instance_secrets(
    store: &dyn SecretStore,
    uploader: &str,
    instance_id: &str,
    secrets: &BTreeMap<String, String>,
) -> Result<Option<String>, SecretError> {
    if secrets.is_empty() {
        return Ok(None);
    }
    let key = instance_secret_key(uploader, instance_id);
    let json = serde_json::to_string(secrets).map_err(|e| SecretError::Backend(e.to_string()))?;
    store.set(&key, &json)?;
    Ok(Some(key))
}

/// Loads an instance's secrets; entries that are not strings are read as their JSON text.
pub fn load_instance_secrets(store: &dyn SecretStore, secret_ref: Option<&str>) -> Result<BTreeMap<String, String>, SecretError> {
    let Some(key) = secret_ref else { return Ok(BTreeMap::new()) };
    let Some(raw) = store.get(key)? else { return Ok(BTreeMap::new()) };
    let value: Value = serde_json::from_str(&raw).map_err(|e| SecretError::Corrupted(e.to_string()))?;
    let Value::Object(map) = value else { return Ok(BTreeMap::new()) };
    Ok(map
        .into_iter()
        .map(|(k, v)| match v {
            Value::String(s) => (k, s),
            other => (k, other.to_string()),
        })
        .collect())
}

/// Moves the credentials of `settings` into the store and returns its key (`None` when nothing is stored any more).
///
/// The settings are the truth for what the user sees: a credential left as [`SEALED_MARKER`] is kept, one typed in
/// replaces the stored value, one emptied is cleared, and one whose key was deleted is dropped from the store. OAuth
/// credentials (`extra`, and stored paths under an OAuth account) are not in the settings and are kept as they are.
pub fn store_settings_secrets(
    store: &dyn SecretStore,
    uploader: &str,
    instance_id: &str,
    existing_ref: Option<&str>,
    settings: &mut Value,
    extra: Option<&BTreeMap<String, String>>,
) -> Result<Option<String>, SecretError> {
    let mut all = load_instance_secrets(store, existing_ref)?;
    let mut seen = std::collections::BTreeSet::new();
    seal_walk(settings, "", false, &mut all, &mut seen);
    // A credential whose key the user deleted is dropped from the store below. Nothing else of the legacy account
    // may show through: `try_apply_instance_to_config_with_secrets` blanks the flat-merge credentials first.
    all.retain(|path, _| seen.contains(path) || is_oauth_path(path));
    if let Some(extra) = extra {
        all.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    all.retain(|_, v| !v.is_empty());
    if all.is_empty() {
        // An instance that was sealed stays sealed with nothing in the store, so it never takes the legacy account's
        // credentials instead.
        return match existing_ref {
            Some(key) => {
                store.set(key, "{}")?;
                Ok(Some(key.to_string()))
            }
            None => Ok(None),
        };
    }
    save_instance_secrets(store, uploader, instance_id, &all)
}

fn seal_walk(
    value: &mut Value,
    prefix: &str,
    custom_map: bool,
    all: &mut BTreeMap<String, String>,
    seen: &mut std::collections::BTreeSet<String>,
) {
    let Value::Object(map) = value else { return };
    let keys: Vec<String> = map.keys().cloned().collect();
    for k in keys {
        let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        let secret = !k.contains('.') && (SECRET_KEYS.contains(&k.as_str()) || (custom_map && is_sensitive_name(&k)));
        let Some(v) = map.get_mut(&k) else { continue };
        if secret {
            let text = match v {
                Value::String(t) => std::mem::take(t),
                Value::Null => String::new(),
                _ => {
                    // Not text: leave it alone, and do not treat the stored credential as deleted.
                    seen.insert(path);
                    continue;
                }
            };
            seen.insert(path.clone());
            let shown = if text == SEALED_MARKER {
                // Kept: it shows the marker only while a value is stored.
                if all.contains_key(&path) { SEALED_MARKER } else { "" }
            } else if text.is_empty() {
                all.remove(&path);
                ""
            } else {
                all.insert(path, text);
                SEALED_MARKER
            };
            *v = Value::String(shown.to_string());
        } else if v.is_object() {
            seal_walk(v, &path, is_custom_map(&k), all, seen);
        } else if let Value::Array(items) = v {
            // A list of accounts. A secret is addressed by the element's index, and an index can come to hold another
            // account (one before it was deleted, the list was reordered), so each element's secrets are stored with a
            // fingerprint of who the element is. A marker whose fingerprint no longer matches is cleared and the stored
            // secret dropped: a password never moves to another account.
            for (i, item) in items.iter_mut().enumerate() {
                let element = format!("{path}.{i}");
                let id_key = format!("{element}{ID_SUFFIX}");
                let fp = element_fingerprint(item);
                if all.get(&id_key) != Some(&fp) {
                    let owned = format!("{element}.");
                    all.retain(|k, _| !k.starts_with(&owned));
                    all.remove(&id_key);
                }
                seal_walk(item, &element, false, all, seen);
                let owned = format!("{element}.");
                if all.keys().any(|k| k.starts_with(&owned)) {
                    all.insert(id_key.clone(), fp);
                    seen.insert(id_key);
                } else {
                    all.remove(&id_key);
                }
            }
        }
    }
}

/// Clears every [`SEALED_MARKER`] left in `value`, so a marker whose credential is missing is never sent.
fn scrub_markers(value: &mut Value) {
    match value {
        Value::String(s) if s == SEALED_MARKER => s.clear(),
        Value::Object(map) => map.values_mut().for_each(scrub_markers),
        Value::Array(items) => items.iter_mut().for_each(scrub_markers),
        _ => {}
    }
}

fn apply_oauth_slot(cfg: &mut UploadersConfig, base: &UploadersConfig, key: &str, obj: &Value, secrets: &BTreeMap<String, String>, sealed: bool) {
    let get = |field: &str| secrets.get(&format!("{key}.{field}")).cloned();
    if oauth2_slot(cfg, key).is_some() {
        let mut info: OAuth2Info = serde_json::from_value(obj.clone()).unwrap_or_default();
        // A sealed instance never takes anything from the legacy account, even with the same client ID.
        let base_info = oauth2_ref(base, key).and_then(|b| b.as_ref()).filter(|b| !sealed && b.client_id == info.client_id);
        if let Some(s) = get("Client_Secret").filter(|s| !s.is_empty()).or_else(|| get("client_secret")).or_else(|| base_info.map(|b| b.client_secret.clone()).filter(|s| !s.is_empty())) {
            info.client_secret = s;
        }
        let access = get("access_token").or_else(|| base_info.and_then(|b| b.token.as_ref().map(|t| t.access_token.clone())).filter(|s| !s.is_empty()));
        let refresh = get("refresh_token").or_else(|| base_info.and_then(|b| b.token.as_ref().map(|t| t.refresh_token.clone())).filter(|s| !s.is_empty()));
        if access.is_some() || refresh.is_some() {
            let token = info.token.get_or_insert_with(OAuth2Token::default);
            if let Some(a) = access {
                token.access_token = a;
            }
            if let Some(r) = refresh {
                token.refresh_token = r;
            }
            // A refreshed token's expiry is kept beside it (the settings JSON is not rewritten by an upload).
            if let Some(e) = get("expire_date").filter(|e| !e.is_empty()) {
                token.expire_date = Some(e);
            }
        }
        if let Some(slot) = oauth2_slot(cfg, key) {
            *slot = Some(info);
        }
    } else if oauth1_slot(cfg, key).is_some() {
        let mut info: OAuthInfo = serde_json::from_value(obj.clone()).unwrap_or_default();
        let base_info = oauth1_ref(base, key).and_then(|b| b.as_ref()).filter(|b| !sealed && b.consumer_key == info.consumer_key);
        let set = |field: &str, target: &mut String, from_base: Option<&String>| {
            if let Some(v) = get(field).or_else(|| from_base.cloned().filter(|s| !s.is_empty())) {
                *target = v;
            }
        };
        if let Some(v) = get("ConsumerSecret")
            .filter(|s| !s.is_empty())
            .or_else(|| get("consumer_secret"))
            .or_else(|| base_info.map(|b| b.consumer_secret.clone()).filter(|s| !s.is_empty()))
        {
            info.consumer_secret = v;
        }
        set("consumer_private_key", &mut info.consumer_private_key, base_info.map(|b| &b.consumer_private_key));
        set("auth_secret", &mut info.auth_secret, base_info.map(|b| &b.auth_secret));
        set("auth_verifier", &mut info.auth_verifier, base_info.map(|b| &b.auth_verifier));
        set("user_secret", &mut info.user_secret, base_info.map(|b| &b.user_secret));
        if let Some(v) = secrets.get(&format!("{key}.AuthToken")) {
            info.auth_token = v.clone();
        } else if let Some(b) = base_info.filter(|b| !b.auth_token.is_empty()) {
            info.auth_token = b.auth_token.clone();
        }
        if let Some(v) = secrets.get(&format!("{key}.UserToken")) {
            info.user_token = v.clone();
        } else if let Some(b) = base_info.filter(|b| !b.user_token.is_empty()) {
            info.user_token = b.user_token.clone();
        }
        if let Some(slot) = oauth1_slot(cfg, key) {
            *slot = Some(info);
        }
    }
}

/// Applies a destination instance on top of `base`, hydrating its secrets from `store` in memory only so each
/// instance (including two accounts of the same OAuth service) uploads with its own credentials.
///
/// Fails closed: an instance with a `secret_ref` whose credentials cannot be read gives an error. It never falls back to
/// the legacy account, which would upload to the wrong account without saying so. An instance with no `secret_ref`
/// (migrated without a store) uses the legacy account on purpose.
pub fn try_apply_instance_to_config_with_secrets(
    base: &UploadersConfig,
    instance: &DestinationInstance,
    store: Option<&dyn SecretStore>,
) -> Result<(UploadersConfig, Option<usize>), String> {
    let sealed = instance.secret_ref.is_some();
    let secrets = match (instance.secret_ref.as_deref(), store) {
        (None, _) => BTreeMap::new(),
        (Some(_), None) => {
            return Err(tr(s::DestinationInstance_Store_unavailable).replace("{0}", &instance.name));
        }
        (Some(key), Some(store)) => match store.get(key) {
            Ok(Some(_)) => load_instance_secrets(store, Some(key)).map_err(|e| tr(s::DestinationInstance_Credentials_unreadable).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?,
            Ok(None) => return Err(tr(s::DestinationInstance_Credentials_missing).replace("{0}", &instance.name)),
            Err(e) => return Err(tr(s::DestinationInstance_Credentials_unreadable).replace("{0}", &instance.name).replace("{1}", &e.to_string())),
        },
    };
    let mut inst = instance.clone();
    let mut oauth_secrets = BTreeMap::new();
    let all = secrets.clone();
    for (path, value) in secrets {
        if path.ends_with(ID_SUFFIX) {
            continue;
        }
        if is_oauth_path(&path) {
            oauth_secrets.insert(path, value);
        } else if let Some(element) = element_of(&inst.settings, &path) {
            // A secret of a list element is restored only to the element it was stored for. A store entry without a
            // fingerprint (written before they existed) matches nothing: the secret is not used.
            let fp = element_at(&inst.settings, &element).map(element_fingerprint);
            if fp.is_some() && all.get(&format!("{element}{ID_SUFFIX}")) == fp.as_ref() {
                set_path(&mut inst.settings, &path, value);
            }
        } else {
            set_path(&mut inst.settings, &path, value);
        }
    }
    scrub_markers(&mut inst.settings);
    // A sealed instance on the flat key-by-key merge never inherits a credential from the legacy account: blank them
    // in the base first, so a key the instance does not carry (deleted, or empty when sealed) stays empty.
    let blanked;
    let base = if sealed && uses_flat_merge(&inst.uploader) {
        blanked = blank_flat_credentials(base);
        &blanked
    } else {
        base
    };
    let (mut cfg, idx) = crate::instances::apply_instance_settings(base, &inst);
    // The settings merge round-trips the config through JSON, which drops OAuth secrets: restore every account
    // from `base`, then let the instance's own accounts replace the ones it carries.
    for key in OAUTH2_KEYS {
        if let (Some(slot), Some(b)) = (oauth2_slot(&mut cfg, key), oauth2_ref(base, key)) {
            *slot = b.clone();
        }
    }
    for key in OAUTH1_KEYS {
        if let (Some(slot), Some(b)) = (oauth1_slot(&mut cfg, key), oauth1_ref(base, key)) {
            *slot = b.clone();
        }
    }
    for key in oauth_keys_for(&inst.uploader) {
        if let Some(obj) = inst.settings.get(*key).filter(|v| v.is_object()) {
            apply_oauth_slot(&mut cfg, base, key, obj, &oauth_secrets, sealed);
        } else if sealed {
            // A sealed instance with no account of its own is signed out. It never uploads as the legacy account.
            if let Some(slot) = oauth2_slot(&mut cfg, key) {
                *slot = None;
            }
            if let Some(slot) = oauth1_slot(&mut cfg, key) {
                *slot = None;
            }
        }
    }
    // The settings merge rebuilds the config through JSON, which drops what legacy ShareX stored encrypted and could
    // not be read. Carry it from `base` for the values the instance takes from the legacy account; a sealed instance
    // takes none, and an instance's own settings replace the legacy values they cover.
    cfg.legacy_secrets = if sealed { Default::default() } else { base.legacy_secrets.clone() };
    let own_keys: Vec<String> = inst.settings.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    let whole = !uses_flat_merge(&inst.uploader);
    cfg.legacy_secrets.retain(|pointer| {
        let ours = crate::legacy_secrets::destination_of_pointer(pointer).is_some_and(|d| d.eq_ignore_ascii_case(&inst.uploader));
        let key = pointer.split('/').nth(1).unwrap_or_default();
        !(ours && (whole || own_keys.iter().any(|k| k == key)))
    });
    // A credential still encrypted (migrated from a file that could not be read here) or not entered again is
    // never sent, by any caller.
    if let Some(reason) = crate::legacy_secrets::refusal(&cfg, &inst.uploader) {
        return Err(format!("'{}': {reason}", instance.name));
    }
    Ok((cfg, idx))
}

/// [`try_apply_instance_to_config_with_secrets`] for callers that cannot report an error: an instance whose credentials
/// cannot be read gets a copy of `base` with that uploader's accounts cleared, so the upload is refused as
/// unconfigured instead of using another account.
pub fn apply_instance_to_config_with_secrets(
    base: &UploadersConfig,
    instance: &DestinationInstance,
    store: Option<&dyn SecretStore>,
) -> (UploadersConfig, Option<usize>) {
    match try_apply_instance_to_config_with_secrets(base, instance, store) {
        Ok(applied) => applied,
        Err(e) => {
            log::warn!("{e}");
            let mut cfg = base.clone();
            for key in oauth_keys_for(&instance.uploader) {
                if let Some(slot) = oauth2_slot(&mut cfg, key) {
                    *slot = None;
                }
                if let Some(slot) = oauth1_slot(&mut cfg, key) {
                    *slot = None;
                }
            }
            (cfg, None)
        }
    }
}

/// Moves an instance's credentials out of its settings into `store` and points `secret_ref` at them (R008 §3.9).
/// `extra` are credentials that never serialize with the settings (OAuth accounts). Credentials already stored for the
/// instance are kept unless a new non-empty value replaces them. The settings keep an empty value at each credential's
/// place, so the instance can never be filled in from another account.
pub fn seal_instance(
    store: &dyn SecretStore,
    instance: &mut DestinationInstance,
    extra: Option<&BTreeMap<String, String>>,
) -> Result<(), SecretError> {
    let existing = instance.secret_ref.clone();
    // Work on a copy: if the store fails, the instance (and any plaintext credential typed into it) is left exactly as
    // it was and the caller drops it, instead of a half-sealed instance staying in memory to be written later.
    let mut settings = instance.settings.clone();
    let secret_ref = store_settings_secrets(store, &instance.uploader, &instance.id, existing.as_deref(), &mut settings, extra)?;
    instance.settings = settings;
    instance.secret_ref = secret_ref;
    Ok(())
}

/// Whether any credential is still inline (non-empty) in `settings`: used on load and save and to pin R008 §3.9 in tests.
pub fn has_inline_secrets(settings: &Value) -> bool {
    let mut copy = settings.clone();
    !extract_instance_secrets(&mut copy).is_empty()
}

/// Uploaders whose settings merge key by key over the legacy config (see `apply_instance_settings`); every other
/// uploader replaces its whole settings struct, so nothing of the legacy account can show through.
const WHOLE_SETTINGS_UPLOADERS: &[&str] = &[
    "CustomUploader", "AmazonS3", "Lambda", "Pomf", "Pastebin", "PrivateBin", "ImageShack", "Flickr", "ImgFish",
    "Lithiio", "Plik", "Pushbullet", "SharedFolder", "FTP",
];

fn uses_flat_merge(uploader: &str) -> bool {
    !WHOLE_SETTINGS_UPLOADERS.iter().any(|u| u.eq_ignore_ascii_case(uploader))
}

/// A copy of `base` with every top-level credential field emptied (OAuth accounts are handled separately).
fn blank_flat_credentials(base: &UploadersConfig) -> UploadersConfig {
    if let Ok(Value::Object(mut map)) = serde_json::to_value(base) {
        for (k, v) in map.iter_mut() {
            if SECRET_KEYS.contains(&k.as_str()) && v.is_string() {
                *v = Value::String(String::new());
            }
        }
        if let Ok(mut cfg) = serde_json::from_value::<UploadersConfig>(Value::Object(map)) {
            // The task's text format never serializes: keep the one this upload was given.
            cfg.task_text_format = base.task_text_format.clone();
            // Nor does what uploads share so that each refresh token is used only once.
            cfg.refresh_coordinator = base.refresh_coordinator.clone();
            return cfg;
        }
    }
    base.clone()
}
