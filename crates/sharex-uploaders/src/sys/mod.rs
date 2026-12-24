//! Platform-specific primitives for `sharex-uploaders` (CSPRNG, file permissions, OS secret stores and reading
//! values legacy ShareX saved with the Windows data protection API).
//! All `cfg(target_os)` code in this crate lives under `src/sys/`.

use std::sync::{Arc, Mutex, OnceLock};

pub mod lock;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod sspi;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix_ntauth;
#[cfg(target_os = "windows")]
mod windows;

/// Whether this platform provides the Windows Data Protection API (`CryptProtectData` / `CryptUnprotectData`).
pub const HAS_DPAPI: bool = cfg!(target_os = "windows");

/// Error returned by the native OS secret store backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsSecretError {
    /// No OS secret store is available in this environment (e.g. headless Linux without Secret Service).
    Unavailable(String),
    /// The OS secret store is present but returned an error.
    Backend(String),
}

impl std::fmt::Display for OsSecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "OS secret store unavailable: {msg}"),
            Self::Backend(msg) => write!(f, "OS secret store error: {msg}"),
        }
    }
}

impl std::error::Error for OsSecretError {}

/// Fills `buf` with cryptographically secure random bytes from the OS CSPRNG.
pub fn os_random(buf: &mut [u8]) -> std::io::Result<()> {
    Ok(getrandom::fill(buf)?)
}

/// `len` cryptographically secure random bytes from the OS CSPRNG, written straight into the new buffer.
pub fn os_random_vec(len: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    let filled = getrandom::fill_uninit(&mut out.spare_capacity_mut()[..len])?.len();
    // SAFETY: `fill_uninit` initialised the first `filled` bytes of the spare capacity.
    unsafe { out.set_len(filled) };
    Ok(out)
}

/// The proxy the operating system's settings give for the request URL `target`, as `http://host:port`, or none to go
/// direct: on Windows the user's Internet Options (auto-detection, setup script, manual proxy and bypass list), read
/// through WinHTTP as .NET reads them for the C# app. Elsewhere none: .NET reads the environment variables there,
/// which the caller already did (on macOS .NET also reads the system configuration; not done yet, #136).
pub fn system_proxy(target: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    return windows::system_proxy(target);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target;
        None
    }
}

/// An NTLM or Negotiate sign-in to a proxy: SSPI on Windows (as .NET uses it there), and NTLMv2 / SPNEGO plus
/// dynamically loaded GSSAPI (`libgssapi_krb5` / `GSS.framework`) on Linux and macOS (#1638).
pub(crate) struct NtAuth {
    #[cfg(target_os = "windows")]
    inner: sspi::NtAuth,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    inner: unix_ntauth::NtAuth,
}

impl NtAuth {
    /// Whether this platform signs in with NTLM and Negotiate.
    pub(crate) const AVAILABLE: bool = cfg!(any(target_os = "windows", target_os = "linux", target_os = "macos"));

    /// A sign-in with `package` ("NTLM" or "Negotiate") to the proxy `host`, with `credentials` (user name and
    /// password, including `DOMAIN\user` or `user@domain`) or, when `None`, the logged-on user's credentials.
    pub(crate) fn new(package: &str, host: &str, credentials: Option<(&str, &str)>) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            // `HTTP/<canonical name>`, as .NET names a proxy it signs in to; an IP address stays as it is.
            let name = if host.parse::<std::net::IpAddr>().is_ok() { host.to_string() } else { sspi::canonical_name(host).unwrap_or_else(|| host.to_string()) };
            let credentials = credentials.map(|(user, password)| (user, "", password));
            sspi::NtAuth::new(package, &format!("HTTP/{name}"), credentials).map(|inner| Self { inner })
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            unix_ntauth::NtAuth::new(package, host, credentials).map(|inner| Self { inner })
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            let _ = (package, host, credentials);
            Err("NTLM and Negotiate are not spoken on this platform".into())
        }
    }

    /// The next token for the proxy, given its last challenge token (empty to start): `Ok(None)` when there is
    /// nothing more to send.
    pub(crate) fn step(&mut self, challenge: &[u8]) -> Result<Option<Vec<u8>>, String> {
        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
        return self.inner.step(challenge);
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        {
            let _ = challenge;
            Ok(None)
        }
    }

    /// Whether the sign-in is finished on this side.
    pub(crate) fn is_complete(&self) -> bool {
        #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
        return self.inner.is_complete();
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        true
    }
}

/// The secret store the operating system offers, or the one the tests set instead of it (#1817).
///
/// The keys are the service and the account the secret is kept under, as the operating system's store has them.
pub trait OsSecrets: Send + Sync {
    /// The secret of `account` in `service`, or none when the store does not hold it.
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, OsSecretError>;
    /// Puts `secret` in the store, replacing the one that was there.
    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), OsSecretError>;
    /// Removes the secret of `account` from the store. Removing what is not there is not an error.
    fn delete(&self, service: &str, account: &str) -> Result<(), OsSecretError>;
}

/// The secret store the tests set instead of the operating system's one.
static TEST_SECRETS: OnceLock<Mutex<Option<Arc<dyn OsSecrets>>>> = OnceLock::new();

/// Sets the secret store the tests use instead of the operating system's one, so that the values a settings file keeps
/// out of itself can be checked on a machine without a Keychain (#1817). `None` puts the operating system's store back.
/// Only the tests call this: the app and the command line never do.
pub fn set_test_secret_store(store: Option<Arc<dyn OsSecrets>>) {
    let slot = TEST_SECRETS.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = store;
}

/// Whether the tests set a secret store of their own.
pub fn has_test_secret_store() -> bool {
    TEST_SECRETS.get().and_then(|s| s.lock().ok()).is_some_and(|s| s.is_some())
}

/// The secret store the tests set, if any.
fn test_secret_store() -> Option<Arc<dyn OsSecrets>> {
    TEST_SECRETS.get()?.lock().ok()?.clone()
}

/// Reads a secret from the native OS secret store.
pub fn os_secret_get(service: &str, account: &str) -> Result<Option<String>, OsSecretError> {
    if let Some(store) = test_secret_store() {
        return store.get(service, account);
    }
    #[cfg(target_os = "windows")]
    return windows::secret_get(service, account);
    #[cfg(target_os = "macos")]
    return macos::secret_get(service, account);
    #[cfg(target_os = "linux")]
    return linux::secret_get(service, account);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account);
        Err(OsSecretError::Unavailable("unsupported operating system".into()))
    }
}

/// Stores or replaces a secret in the native OS secret store.
pub fn os_secret_set(service: &str, account: &str, secret: &str) -> Result<(), OsSecretError> {
    if let Some(store) = test_secret_store() {
        return store.set(service, account, secret);
    }
    #[cfg(target_os = "windows")]
    return windows::secret_set(service, account, secret);
    #[cfg(target_os = "macos")]
    return macos::secret_set(service, account, secret);
    #[cfg(target_os = "linux")]
    return linux::secret_set(service, account, secret);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account, secret);
        Err(OsSecretError::Unavailable("unsupported operating system".into()))
    }
}

/// Deletes a secret from the native OS secret store (idempotent if absent).
pub fn os_secret_delete(service: &str, account: &str) -> Result<(), OsSecretError> {
    if let Some(store) = test_secret_store() {
        return store.delete(service, account);
    }
    #[cfg(target_os = "windows")]
    return windows::secret_delete(service, account);
    #[cfg(target_os = "macos")]
    return macos::secret_delete(service, account);
    #[cfg(target_os = "linux")]
    return linux::secret_delete(service, account);
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (service, account);
        Err(OsSecretError::Unavailable("unsupported operating system".into()))
    }
}

/// Decrypts a Windows data protection API (DPAPI) blob for the current user, as legacy ShareX's `DPAPI.Decrypt` does
/// (no entropy). `None` off Windows, where DPAPI does not exist, and when Windows refuses the blob (it was made by
/// another user or on another computer).
pub fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    return windows::dpapi_unprotect(blob);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = blob;
        None
    }
}

/// Encrypts `data` with DPAPI for the current user, as legacy ShareX's `DPAPI.Encrypt` does. `None` off Windows,
/// where DPAPI does not exist.
pub fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    return windows::dpapi_protect(data);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = data;
        None
    }
}

/// DPAPI for the current user with `entropy`, for ShareX's own files. An error off Windows.
pub fn dpapi_protect_with_entropy(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "windows")]
    return windows::dpapi_protect_with_entropy(data, entropy).map_err(|e| format!("CryptProtectData failed (Win32 error {e})"));
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (data, entropy);
        Err("DPAPI exists only on Windows".into())
    }
}

/// Opens a blob of [`dpapi_protect_with_entropy`]. An error off Windows.
pub fn dpapi_unprotect_with_entropy(blob: &[u8], entropy: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "windows")]
    return windows::dpapi_unprotect_with_entropy(blob, entropy).map_err(|e| format!("CryptUnprotectData failed (Win32 error {e})"));
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (blob, entropy);
        Err("DPAPI exists only on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::NtAuth;

    /// NTLM and Negotiate are spoken on Windows (SSPI), Linux, and macOS (NTLMv2/SPNEGO + dynamic GSSAPI, #1638).
    #[test]
    fn ntlm_and_negotiate_are_spoken_on_desktop_platforms() {
        assert_eq!(NtAuth::AVAILABLE, cfg!(any(target_os = "windows", target_os = "linux", target_os = "macos")));
        if NtAuth::AVAILABLE {
            let secret = crate::crypto::random_alphanumeric(12);
            assert!(NtAuth::new("NTLM", "proxy.example", Some(("user", &secret))).is_ok());
            // An address: for a name Windows looks for the Kerberos server of its domain, which takes 20 seconds to fail.
            assert!(NtAuth::new("Negotiate", "127.0.0.1", Some(("user", &secret))).is_ok());
        }
    }
}
