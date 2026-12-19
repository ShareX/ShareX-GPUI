//! Secret storage for OAuth tokens and uploader credentials (R008 §3.9).
//!
//! Secrets are kept out of `UploadersConfig.json`. [`PlatformSecretStore`] stores them in the native OS store
//! (Windows Credential Manager, macOS Keychain, Linux Secret Service) and automatically falls back to an
//! authenticated encrypted file ([`FileSecretStore`]) when the OS store is unavailable (for example on headless
//! Linux desktops without a Secret Service daemon, or on Windows for a secret over the Credential Manager size limit).
//!
//! On Windows the file is protected with DPAPI for the current user. On Linux and macOS its key is derived from the
//! machine and the environment, which keeps nothing from someone who can read the file: its `0600` mode does that.

use crate::crypto;
use crate::sys::{self, OsSecretError};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DEFAULT_SERVICE_NAME: &str = "ShareX";
const FILE_MAGIC: &str = "SHXSEC1";
/// A file whose payload the user's data protection (DPAPI) protects. Older builds refuse it as an unsupported version
/// instead of overwriting it.
const FILE_MAGIC_USER: &str = "SHXSEC2";
const KDF_USER: &str = "dpapi";
const USER_ENTROPY: &[u8] = b"ShareX-LocalSecretStore-v2";
const PBKDF2_ITERS: u32 = 100_000;

/// Errors returned by a [`SecretStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    Unavailable(String),
    Io(String),
    Corrupted(String),
    Backend(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(m) => write!(f, "secret store unavailable: {m}"),
            Self::Io(m) => write!(f, "secret store I/O error: {m}"),
            Self::Corrupted(m) => write!(f, "secret store data is corrupted or key mismatch: {m}"),
            Self::Backend(m) => write!(f, "secret store error: {m}"),
        }
    }
}

impl std::error::Error for SecretError {}

impl From<OsSecretError> for SecretError {
    fn from(err: OsSecretError) -> Self {
        match err {
            OsSecretError::Unavailable(m) => Self::Unavailable(m),
            OsSecretError::Backend(m) => Self::Backend(m),
        }
    }
}

/// Key-value secret store keeping credentials out of settings JSON files (R008 §3.9).
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, key: &str, value: &str) -> Result<(), SecretError>;
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// Canonical secret key for an OAuth 2.0 account or destination instance.
pub fn oauth2_secret_key(service: &str, instance_id: &str) -> String {
    format!("oauth2:{service}:{instance_id}")
}

/// Canonical secret key for an OAuth 1.0a account or destination instance.
pub fn oauth1_secret_key(service: &str, instance_id: &str) -> String {
    format!("oauth1:{service}:{instance_id}")
}

/// In-memory secret store for tests and `-sandbox` mode.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<BTreeMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.lock().map(|m| m.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        let guard = self.entries.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        Ok(guard.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        let mut guard = self.entries.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        guard.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let mut guard = self.entries.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        guard.remove(key);
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct EncryptedEnvelope {
    version: String,
    kdf: String,
    #[serde(default)]
    iterations: u32,
    #[serde(default)]
    salt: String,
    #[serde(default)]
    nonce: String,
    ciphertext: String,
    #[serde(default)]
    mac: String,
}

type Protect = fn(&[u8], &[u8]) -> Result<Vec<u8>, String>;

/// The operating system's data protection for the current user: DPAPI, or a stand-in in tests.
#[derive(Clone, Copy)]
struct UserProtection {
    protect: Protect,
    unprotect: Protect,
}

const DPAPI: UserProtection = UserProtection { protect: sys::dpapi_protect_with_entropy, unprotect: sys::dpapi_unprotect_with_entropy };

enum KeySource {
    RawKey([u8; 32]),
    Passphrase(String),
    /// Writes with the user's data protection; `legacy` only reads the files written before that.
    User { protection: UserProtection, legacy: [u8; 32] },
}

/// Authenticated encrypted file secret store (`Secrets.dat`), separate from `UploadersConfig.json`.
///
/// [`FileSecretStore::default_at`] protects the file with DPAPI on Windows. The other keys use Encrypt-then-MAC: a
/// SHA-256 CTR keystream with a fresh 16-byte CSPRNG nonce per save, authenticated by HMAC-SHA256 over the header
/// fields and ciphertext. Permissions are set to `0600` on Unix.
pub struct FileSecretStore {
    path: PathBuf,
    key_source: KeySource,
    lock: Mutex<()>,
}

impl FileSecretStore {
    /// Creates a store at `path`: protected by DPAPI for the current user on Windows, elsewhere by a key derived from
    /// the machine and the environment.
    pub fn default_at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let key = derive_local_key(&path);
        let key_source = if sys::HAS_DPAPI { KeySource::User { protection: DPAPI, legacy: key } } else { KeySource::RawKey(key) };
        Self { path, key_source, lock: Mutex::new(()) }
    }

    /// Rewrites a file written with the derived key so that the user's data protection protects it. `true` when it did.
    /// Nothing to do without data protection, without a file, or for a file already protected. On an error the file
    /// is left as it was.
    pub fn migrate(&self) -> Result<bool, SecretError> {
        let _guard = self.lock.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        if !matches!(self.key_source, KeySource::User { .. }) || !self.path.exists() {
            return Ok(false);
        }
        if self.read_envelope()?.version != FILE_MAGIC {
            return Ok(false);
        }
        let map = self.load_map()?;
        self.save_map(&map)?;
        Ok(true)
    }

    fn read_envelope(&self) -> Result<EncryptedEnvelope, SecretError> {
        let raw = std::fs::read_to_string(&self.path).map_err(|e| SecretError::Io(e.to_string()))?;
        serde_json::from_str(&raw).map_err(|e| SecretError::Corrupted(format!("invalid envelope: {e}")))
    }

    /// Creates a store in `<personal_folder>/Secrets.dat`.
    pub fn for_personal_folder(personal_folder: &Path) -> Self {
        Self::default_at(personal_folder.join("Secrets.dat"))
    }

    /// Creates a store protected by a caller-provided 32-byte key.
    #[cfg(test)]
    pub fn with_key(path: impl Into<PathBuf>, key: [u8; 32]) -> Self {
        Self { path: path.into(), key_source: KeySource::RawKey(key), lock: Mutex::new(()) }
    }

    /// Creates a store protected by a passphrase via PBKDF2-HMAC-SHA256 (suitable for portable encrypted export).
    pub fn with_passphrase(path: impl Into<PathBuf>, passphrase: impl Into<String>) -> Self {
        Self { path: path.into(), key_source: KeySource::Passphrase(passphrase.into()), lock: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_map(&self) -> Result<BTreeMap<String, String>, SecretError> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let env = self.read_envelope()?;
        if env.version == FILE_MAGIC_USER {
            let KeySource::User { protection, .. } = &self.key_source else {
                return Err(SecretError::Corrupted("the file is protected for a Windows user".into()));
            };
            let blob = base64::engine::general_purpose::STANDARD
                .decode(&env.ciphertext)
                .map_err(|e| SecretError::Corrupted(format!("bad ciphertext: {e}")))?;
            let plaintext = (protection.unprotect)(&blob, USER_ENTROPY).map_err(SecretError::Corrupted)?;
            return serde_json::from_slice(&plaintext).map_err(|e| SecretError::Corrupted(format!("invalid payload: {e}")));
        }
        if env.version != FILE_MAGIC {
            return Err(SecretError::Corrupted(format!("unsupported version '{}'", env.version)));
        }

        let b64 = base64::engine::general_purpose::STANDARD;
        let salt = b64.decode(&env.salt).map_err(|e| SecretError::Corrupted(format!("bad salt: {e}")))?;
        let nonce = b64.decode(&env.nonce).map_err(|e| SecretError::Corrupted(format!("bad nonce: {e}")))?;
        let ciphertext = b64.decode(&env.ciphertext).map_err(|e| SecretError::Corrupted(format!("bad ciphertext: {e}")))?;
        let tag = b64.decode(&env.mac).map_err(|e| SecretError::Corrupted(format!("bad mac: {e}")))?;

        let master = self.derive_master_key(&salt, env.iterations)?;
        let (enc_key, mac_key) = split_keys(&master);
        let expected_tag = compute_mac(&mac_key, &env.version, &env.kdf, env.iterations, &salt, &nonce, &ciphertext);
        if !crypto::constant_time_eq(&tag, &expected_tag) {
            return Err(SecretError::Corrupted("MAC verification failed".into()));
        }

        let plaintext = xor_sha256_ctr(&enc_key, &nonce, &ciphertext);
        serde_json::from_slice(&plaintext).map_err(|e| SecretError::Corrupted(format!("invalid payload: {e}")))
    }

    fn save_map(&self, map: &BTreeMap<String, String>) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            sharex_core::sys::create_dir_all_owner_only(parent).map_err(|e| SecretError::Io(e.to_string()))?;
        }
        let plaintext = serde_json::to_vec(map).map_err(|e| SecretError::Backend(e.to_string()))?;
        let env = match &self.key_source {
            KeySource::User { protection, .. } => seal_for_user(*protection, &plaintext)?,
            _ => self.seal_with_key(&plaintext)?,
        };
        let json = serde_json::to_string_pretty(&env).map_err(|e| SecretError::Backend(e.to_string()))?;

        // Atomic write via owner-only (`0600`) sibling temp file, on disk before it replaces the old one.
        let tmp = self.path.with_extension(format!("tmp.{}", crypto::random_alphanumeric(8)));
        let written = sharex_core::sys::write_owner_only(&tmp, json.as_bytes())
            .and_then(|()| std::fs::OpenOptions::new().write(true).open(&tmp)?.sync_all())
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        written.map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            SecretError::Io(e.to_string())
        })?;
        sharex_core::sys::set_owner_only_permissions(&self.path).map_err(|e| SecretError::Io(e.to_string()))?;
        Ok(())
    }

    fn seal_with_key(&self, plaintext: &[u8]) -> Result<EncryptedEnvelope, SecretError> {
        let salt = crypto::random_bytes(16);
        let nonce = crypto::random_bytes(16);
        let (kdf, iterations) = match &self.key_source {
            KeySource::Passphrase(_) => ("pbkdf2-hmac-sha256", PBKDF2_ITERS),
            _ => ("hkdf-sha256", 1),
        };
        let master = self.derive_master_key(&salt, iterations)?;
        let (enc_key, mac_key) = split_keys(&master);
        let ciphertext = xor_sha256_ctr(&enc_key, &nonce, plaintext);
        let tag = compute_mac(&mac_key, FILE_MAGIC, kdf, iterations, &salt, &nonce, &ciphertext);

        let b64 = base64::engine::general_purpose::STANDARD;
        Ok(EncryptedEnvelope {
            version: FILE_MAGIC.into(),
            kdf: kdf.into(),
            iterations,
            salt: b64.encode(&salt),
            nonce: b64.encode(&nonce),
            ciphertext: b64.encode(&ciphertext),
            mac: b64.encode(tag),
        })
    }

    fn derive_master_key(&self, salt: &[u8], iterations: u32) -> Result<[u8; 32], SecretError> {
        match &self.key_source {
            KeySource::RawKey(key) | KeySource::User { legacy: key, .. } => Ok(crypto::hmac_sha256(key, salt)),
            KeySource::Passphrase(pass) => {
                if iterations == 0 {
                    return Err(SecretError::Corrupted("zero PBKDF2 iterations".into()));
                }
                let key = crypto::pbkdf2_hmac_sha256(pass.as_bytes(), salt, iterations, 32);
                Ok(key.try_into().expect("PBKDF2 gives the 32 bytes asked for"))
            }
        }
    }
}

/// The envelope of `plaintext` under the user's data protection, checked to open again before anything is written, so a
/// file is never replaced by one that cannot be read.
fn seal_for_user(protection: UserProtection, plaintext: &[u8]) -> Result<EncryptedEnvelope, SecretError> {
    let blob = (protection.protect)(plaintext, USER_ENTROPY).map_err(SecretError::Backend)?;
    if (protection.unprotect)(&blob, USER_ENTROPY).map_err(SecretError::Backend)? != plaintext {
        return Err(SecretError::Backend("data protection did not give the secrets back".into()));
    }
    Ok(EncryptedEnvelope {
        version: FILE_MAGIC_USER.into(),
        kdf: KDF_USER.into(),
        iterations: 0,
        salt: String::new(),
        nonce: String::new(),
        ciphertext: base64::engine::general_purpose::STANDARD.encode(blob),
        mac: String::new(),
    })
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        let _guard = self.lock.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        Ok(self.load_map()?.remove(key))
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        let _guard = self.lock.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        let mut map = self.load_map()?;
        map.insert(key.to_string(), value.to_string());
        self.save_map(&map)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let _guard = self.lock.lock().map_err(|_| SecretError::Backend("lock poisoned".into()))?;
        let mut map = self.load_map()?;
        if map.remove(key).is_some() {
            self.save_map(&map)?;
        }
        Ok(())
    }
}

/// Platform secret store: uses the native OS store (Windows Credential Manager, macOS Keychain, Linux Secret Service)
/// and falls back transparently to [`FileSecretStore`] when the OS store is unavailable.
pub struct PlatformSecretStore {
    service: String,
    fallback: FileSecretStore,
}

impl PlatformSecretStore {
    pub fn new(service: impl Into<String>, fallback_path: impl Into<PathBuf>) -> Self {
        Self { service: service.into(), fallback: FileSecretStore::default_at(fallback_path) }
    }

    pub fn for_personal_folder(personal_folder: &Path) -> Self {
        Self::new(DEFAULT_SERVICE_NAME, personal_folder.join("Secrets.dat"))
    }

    /// [`FileSecretStore::migrate`] on the fallback file, for the app to run at startup (not in sandbox mode).
    pub fn migrate_fallback(&self) {
        match self.fallback.migrate() {
            Ok(true) => log::info!("Secrets.dat is now protected with the Windows data protection API"),
            Ok(false) => {}
            Err(e) => log::warn!("Secrets.dat was left as it was: {e}"),
        }
    }

    fn set_with_os(
        &self,
        key: &str,
        value: &str,
        os_set: impl FnOnce(&str, &str, &str) -> Result<(), OsSecretError>,
        os_delete: impl FnOnce(&str, &str) -> Result<(), OsSecretError>,
    ) -> Result<(), SecretError> {
        match os_set(&self.service, key, value) {
            Ok(()) => self.fallback.delete(key),
            Err(OsSecretError::Unavailable(_)) => {
                // The file first: if it cannot be written, the credential the OS store had is still there. Then that
                // credential goes, or `get` would keep returning it.
                self.fallback.set(key, value)?;
                match os_delete(&self.service, key) {
                    Ok(()) | Err(OsSecretError::Unavailable(_)) => Ok(()),
                    Err(e) => Err(e.into()),
                }
            }
            Err(e) => Err(e.into()),
        }
    }
}

impl SecretStore for PlatformSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        match sys::os_secret_get(&self.service, key) {
            Ok(Some(v)) => Ok(Some(v)),
            Ok(None) => self.fallback.get(key),
            Err(OsSecretError::Unavailable(_)) => self.fallback.get(key),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        self.set_with_os(key, value, sys::os_secret_set, sys::os_secret_delete)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let os_res = sys::os_secret_delete(&self.service, key);
        let fb_res = self.fallback.delete(key);
        match os_res {
            Ok(()) | Err(OsSecretError::Unavailable(_)) => fb_res,
            Err(e) => Err(e.into()),
        }
    }
}

fn split_keys(master: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let enc = crypto::hmac_sha256(master, b"sharex-secrets-enc-v1");
    let mac = crypto::hmac_sha256(master, b"sharex-secrets-mac-v1");
    (enc, mac)
}

fn compute_mac(mac_key: &[u8; 32], version: &str, kdf: &str, iterations: u32, salt: &[u8], nonce: &[u8], ct: &[u8]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(version.len() + kdf.len() + salt.len() + nonce.len() + ct.len() + 16);
    msg.extend_from_slice(version.as_bytes());
    msg.push(0);
    msg.extend_from_slice(kdf.as_bytes());
    msg.push(0);
    msg.extend_from_slice(&iterations.to_be_bytes());
    msg.extend_from_slice(&(salt.len() as u32).to_be_bytes());
    msg.extend_from_slice(salt);
    msg.extend_from_slice(&(nonce.len() as u32).to_be_bytes());
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(ct);
    crypto::hmac_sha256(mac_key, &msg)
}

fn xor_sha256_ctr(enc_key: &[u8; 32], nonce: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (counter, chunk) in (0_u64..).zip(data.chunks(32)) {
        let mut block_in = Vec::with_capacity(nonce.len() + 8);
        block_in.extend_from_slice(nonce);
        block_in.extend_from_slice(&counter.to_be_bytes());
        let keystream = crypto::hmac_sha256(enc_key, &block_in);
        for (&b, &k) in chunk.iter().zip(keystream.iter()) {
            out.push(b ^ k);
        }
    }
    out
}

fn derive_local_key(path: &Path) -> [u8; 32] {
    let mut material = Vec::new();
    material.extend_from_slice(b"ShareX-LocalSecretStore-v1\0");
    if let Ok(mid) = std::fs::read_to_string("/etc/machine-id") {
        material.extend_from_slice(mid.trim().as_bytes());
        material.push(0);
    }
    for var in ["USER", "USERNAME", "LOGNAME", "HOME", "USERPROFILE", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(var) {
            material.extend_from_slice(var.as_bytes());
            material.push(b'=');
            material.extend_from_slice(val.as_bytes());
            material.push(0);
        }
    }
    material.extend_from_slice(path.to_string_lossy().as_bytes());
    crypto::sha256(&material)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_secret_store_set_deletes_stale_fallback_when_os_store_succeeds() {
        let dir = std::env::temp_dir().join(format!("sharex-secrets-fb-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let store = PlatformSecretStore::new("ShareX-Test", dir.join("Secrets.dat"));

        // Seed a stale fallback entry via Unavailable.
        store
            .set_with_os("k1", "stale-secret", |_, _, _| Err(OsSecretError::Unavailable("no daemon".into())), |_, _| Ok(()))
            .unwrap();
        assert_eq!(store.fallback.get("k1").unwrap().as_deref(), Some("stale-secret"));

        // Backend error must propagate without mutating fallback.
        let err = store
            .set_with_os("k1", "new-secret", |_, _, _| Err(OsSecretError::Backend("locked".into())), |_, _| Ok(()))
            .unwrap_err();
        assert!(matches!(err, SecretError::Backend(_)));
        assert_eq!(store.fallback.get("k1").unwrap().as_deref(), Some("stale-secret"));

        // Once OS secret store succeeds, the stale fallback entry is deleted.
        store.set_with_os("k1", "new-secret", |_, _, _| Ok(()), |_, _| Ok(())).unwrap();
        assert_eq!(store.fallback.get("k1").unwrap(), None);

        // First-time OS write when no fallback file exists also succeeds.
        let missing_dir = dir.join("missing");
        let fresh_store = PlatformSecretStore::new("ShareX-Test", missing_dir.join("Secrets.dat"));
        fresh_store.set_with_os("k1", "new-secret", |_, _, _| Ok(()), |_, _| Ok(())).unwrap();

        // Failing fallback deletion propagates instead of silently succeeding.
        let corrupt_path = dir.join("CorruptSecrets.dat");
        std::fs::write(&corrupt_path, "not valid json").unwrap();
        let corrupt_store = PlatformSecretStore::new("ShareX-Test", &corrupt_path);
        let del_err = corrupt_store.set_with_os("k1", "new-secret", |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert!(matches!(del_err, SecretError::Corrupted(_)), "unexpected error: {del_err:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sharex-secrets-{name}-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Stands in for DPAPI: reversible, and bound to the entropy.
    fn fake_protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        Ok(entropy.iter().copied().chain(data.iter().map(|b| b ^ 0x5a)).collect())
    }

    fn fake_unprotect(blob: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
        let data = blob.strip_prefix(entropy).ok_or("wrong user")?;
        Ok(data.iter().map(|b| b ^ 0x5a).collect())
    }

    const FAKE: UserProtection = UserProtection { protect: fake_protect, unprotect: fake_unprotect };

    fn user_store(path: &Path, protection: UserProtection) -> FileSecretStore {
        FileSecretStore {
            path: path.to_path_buf(),
            key_source: KeySource::User { protection, legacy: derive_local_key(path) },
            lock: Mutex::new(()),
        }
    }

    /// A file as the builds before data protection wrote it.
    fn write_legacy(path: &Path, entries: &[(&str, &str)]) {
        let old = FileSecretStore::with_key(path, derive_local_key(path));
        for (key, value) in entries {
            old.set(key, value).unwrap();
        }
    }

    fn version(path: &Path) -> String {
        let env: EncryptedEnvelope = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        env.version
    }

    /// Migrates a legacy file with `protection` and checks that every secret survives and the derived key no longer
    /// opens it.
    fn migrates(protection: UserProtection) {
        let dir = temp_dir("migrate");
        let path = dir.join("Secrets.dat");
        let long = "t".repeat(4000);
        write_legacy(&path, &[("a", "first-fake-secret"), ("b", &long)]);
        let store = user_store(&path, protection);
        // Read before it is migrated.
        assert_eq!(store.get("a").unwrap().as_deref(), Some("first-fake-secret"));
        assert_eq!(version(&path), FILE_MAGIC);

        assert!(store.migrate().unwrap());
        assert_eq!(version(&path), FILE_MAGIC_USER);
        assert!(!store.migrate().unwrap(), "a second time has nothing to do");
        assert_eq!(store.get("a").unwrap().as_deref(), Some("first-fake-secret"));
        assert_eq!(store.get("b").unwrap().as_deref(), Some(long.as_str()));
        assert!(!std::fs::read_to_string(&path).unwrap().contains("first-fake-secret"));
        let derived = FileSecretStore::with_key(&path, derive_local_key(&path));
        assert!(matches!(derived.get("a"), Err(SecretError::Corrupted(_))));
        assert!(derived.set("c", "x").is_err(), "an older build must not overwrite it");

        store.set("c", "third-fake-secret").unwrap();
        store.delete("a").unwrap();
        assert_eq!(store.get("a").unwrap(), None);
        assert_eq!(store.get("b").unwrap().as_deref(), Some(long.as_str()));
        assert_eq!(store.get("c").unwrap().as_deref(), Some("third-fake-secret"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp file is left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_secrets_file_with_a_derived_key_is_migrated_without_losing_a_secret() {
        migrates(FAKE);
    }

    #[test]
    fn dpapi_protects_and_migrates_the_secrets_file() {
        if !sys::HAS_DPAPI {
            return;
        }
        migrates(DPAPI);
        // The entropy keeps the blob closed to the no-entropy call that reads values of imported settings files.
        let blob = sys::dpapi_protect_with_entropy(b"fake", USER_ENTROPY).unwrap();
        assert_eq!(sys::dpapi_unprotect(&blob), None);
        let dir = temp_dir("default");
        let store = FileSecretStore::default_at(dir.join("Secrets.dat"));
        store.set("k", "fake-secret").unwrap();
        assert_eq!(version(&dir.join("Secrets.dat")), FILE_MAGIC_USER);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_secrets_file_is_left_alone_when_it_cannot_be_migrated() {
        let dir = temp_dir("keep");
        let path = dir.join("Secrets.dat");
        write_legacy(&path, &[("a", "fake-secret")]);
        let before = std::fs::read(&path).unwrap();
        // Data protection fails, or gives back something else.
        let refuses = UserProtection { protect: |_, _| Err("no master key".into()), ..FAKE };
        let garbles = UserProtection { unprotect: |_, _| Ok(Vec::new()), ..FAKE };
        for protection in [refuses, garbles] {
            let store = user_store(&path, protection);
            assert!(store.migrate().is_err());
            assert!(store.set("b", "other").is_err(), "the weak format is not written instead");
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!(store.get("a").unwrap().as_deref(), Some("fake-secret"));
        }
        // The derived key does not open it (another environment).
        let other = FileSecretStore { path: path.clone(), key_source: KeySource::User { protection: FAKE, legacy: [7; 32] }, lock: Mutex::new(()) };
        assert!(matches!(other.migrate(), Err(SecretError::Corrupted(_))));
        assert!(other.set("b", "other").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_os_credential_is_deleted_only_after_the_file_holds_the_new_value() {
        let dir = temp_dir("order");
        let too_big = |_: &str, _: &str, _: &str| Err(OsSecretError::Unavailable("too big".into()));
        let corrupt = dir.join("Corrupt.dat");
        std::fs::write(&corrupt, "not json").unwrap();
        let store = PlatformSecretStore::new("ShareX-Test", &corrupt);
        assert!(store.set_with_os("k", "v", too_big, |_, _| panic!("the old credential must stay")).is_err());

        let store = PlatformSecretStore::new("ShareX-Test", dir.join("Secrets.dat"));
        let deleted = std::cell::Cell::new(false);
        store
            .set_with_os("k", "v", too_big, |_, _| {
                assert_eq!(store.fallback.get("k").unwrap().as_deref(), Some("v"));
                deleted.set(true);
                Ok(())
            })
            .unwrap();
        assert!(deleted.get());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
