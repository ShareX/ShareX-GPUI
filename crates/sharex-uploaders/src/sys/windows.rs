//! Windows Credential Manager (`advapi32`), DPAPI (`crypt32`) and the user's
//! proxy settings (`winhttp`).

use super::OsSecretError;
use std::ffi::c_void;
use std::ptr;

const CRED_TYPE_GENERIC: u32 = 1;
const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
const CRED_MAX_CREDENTIAL_BLOB_SIZE: usize = 2560;
const ERROR_NOT_FOUND: u32 = 1168;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[repr(C)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[repr(C)]
struct CredentialW {
    flags: u32,
    cred_type: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: FileTime,
    credential_blob_size: u32,
    credential_blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CredReadW(target_name: *const u16, cred_type: u32, flags: u32, credential: *mut *mut CredentialW) -> i32;
    fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
    fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
    fn CredFree(buffer: *mut c_void);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
}

/// `CRYPT_INTEGER_BLOB` (`DATA_BLOB`).
#[repr(C)]
struct DataBlob {
    size: u32,
    data: *mut u8,
}

/// `CRYPTPROTECT_UI_FORBIDDEN`: fail rather than show a prompt.
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptUnprotectData(
        data_in: *const DataBlob,
        description: *mut *mut u16,
        entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt: *const c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
    fn CryptProtectData(
        data_in: *const DataBlob,
        description: *const u16,
        entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt: *const c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

unsafe fn volatile_zero(ptr: *mut u8, len: usize) {
    for i in 0..len {
        // Volatile, so the clearing of memory about to be freed is not optimised away.
        unsafe { std::ptr::write_volatile(ptr.add(i), 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Copies the bytes of a blob DPAPI allocated, then clears it (it may hold a decrypted password) and frees it with
/// `LocalFree`.
fn take_blob(out: DataBlob) -> Vec<u8> {
    if out.data.is_null() {
        return Vec::new();
    }
    let len = out.size as usize;
    let bytes = unsafe { std::slice::from_raw_parts(out.data, len) }.to_vec();
    if len > 0 {
        unsafe { volatile_zero(out.data, len) };
    }
    unsafe { LocalFree(out.data.cast()) };
    bytes
}

/// `ProtectedData.Unprotect(blob, null, scope)`: no entropy, as ShareX's `DPAPI.Decrypt` calls it. The scope
/// (current user or local machine) is recorded in the blob, so it needs no flag here. `None` when DPAPI refuses it
/// (another user or computer, or not a DPAPI blob).
pub fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    unprotect(blob, None).ok()
}

/// [`dpapi_unprotect`] for a blob made with `entropy`; the error is the Win32 error code.
pub fn dpapi_unprotect_with_entropy(blob: &[u8], entropy: &[u8]) -> Result<Vec<u8>, u32> {
    unprotect(blob, Some(entropy))
}

fn blob_of(data: &[u8]) -> Result<DataBlob, u32> {
    let size = u32::try_from(data.len()).map_err(|_| ERROR_INVALID_PARAMETER)?;
    Ok(DataBlob { size, data: data.as_ptr().cast_mut() })
}

fn unprotect(blob: &[u8], entropy: Option<&[u8]>) -> Result<Vec<u8>, u32> {
    let input = blob_of(blob)?;
    let entropy = entropy.map(blob_of).transpose()?;
    let entropy = entropy.as_ref().map_or(ptr::null(), ptr::from_ref);
    let mut out = DataBlob { size: 0, data: ptr::null_mut() };
    let ok = unsafe {
        CryptUnprotectData(&input, ptr::null_mut(), entropy, ptr::null_mut(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
    };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok(take_blob(out))
}

/// `ProtectedData.Protect(data, null, DataProtectionScope.CurrentUser)`, as ShareX's `DPAPI.Encrypt` calls it: no
/// entropy, the current user. The port saves the values C# marks `[JsonEncrypt]` this way, so C# ShareX can read the
/// file. `None` when DPAPI refuses it.
pub fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    protect(data, None).ok()
}

/// [`dpapi_protect`] with `entropy`, so the blob is not opened by the no-entropy call that reads `[JsonEncrypt]`
/// values. The error is the Win32 error code.
pub fn dpapi_protect_with_entropy(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, u32> {
    protect(data, Some(entropy))
}

fn protect(data: &[u8], entropy: Option<&[u8]>) -> Result<Vec<u8>, u32> {
    let input = blob_of(data)?;
    let entropy = entropy.map(blob_of).transpose()?;
    let entropy = entropy.as_ref().map_or(ptr::null(), ptr::from_ref);
    let mut out = DataBlob { size: 0, data: ptr::null_mut() };
    let ok = unsafe {
        CryptProtectData(&input, ptr::null(), entropy, ptr::null_mut(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
    };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok(take_blob(out))
}

/// `s` as a NUL-terminated UTF-16 string for Win32 calls.
pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn target(service: &str, account: &str) -> Vec<u16> {
    wide(&format!("{service}:{account}"))
}

pub fn secret_get(service: &str, account: &str) -> Result<Option<String>, OsSecretError> {
    let target_w = target(service, account);
    let mut cred_ptr: *mut CredentialW = ptr::null_mut();
    let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_NOT_FOUND {
            return Ok(None);
        }
        return Err(OsSecretError::Backend(format!("CredReadW failed (Win32 error {err})")));
    }
    let result = unsafe {
        let cred = &*cred_ptr;
        let len = cred.credential_blob_size as usize;
        let bytes = if cred.credential_blob.is_null() || len == 0 {
            Vec::new()
        } else {
            let copied = std::slice::from_raw_parts(cred.credential_blob, len).to_vec();
            volatile_zero(cred.credential_blob, len);
            copied
        };
        CredFree(cred_ptr.cast());
        String::from_utf8(bytes).map_err(|e| {
            let msg = format!("stored credential is not valid UTF-8: {}", e.utf8_error());
            let mut raw = e.into_bytes();
            if !raw.is_empty() {
                volatile_zero(raw.as_mut_ptr(), raw.len());
            }
            OsSecretError::Backend(msg)
        })
    };
    result.map(Some)
}

pub fn secret_set(service: &str, account: &str, secret: &str) -> Result<(), OsSecretError> {
    if secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE {
        // An earlier smaller credential stays until `PlatformSecretStore` has written the new value to its file.
        return Err(OsSecretError::Unavailable(format!(
            "secret exceeds Credential Manager limit ({} > {CRED_MAX_CREDENTIAL_BLOB_SIZE} bytes)",
            secret.len()
        )));
    }
    let mut target_w = target(service, account);
    let mut user_w = wide(account);
    let mut blob = secret.as_bytes().to_vec();
    let blob_len = blob.len() as u32;

    let cred = CredentialW {
        flags: 0,
        cred_type: CRED_TYPE_GENERIC,
        target_name: target_w.as_mut_ptr(),
        comment: ptr::null_mut(),
        last_written: FileTime { low_date_time: 0, high_date_time: 0 },
        credential_blob_size: blob_len,
        credential_blob: if blob.is_empty() { ptr::null_mut() } else { blob.as_mut_ptr() },
        persist: CRED_PERSIST_LOCAL_MACHINE,
        attribute_count: 0,
        attributes: ptr::null_mut(),
        target_alias: ptr::null_mut(),
        user_name: user_w.as_mut_ptr(),
    };

    let ok = unsafe { CredWriteW(&cred, 0) };
    let err = if ok == 0 { Some(unsafe { GetLastError() }) } else { None };
    if !blob.is_empty() {
        unsafe { volatile_zero(blob.as_mut_ptr(), blob.len()) };
    }
    match err {
        Some(err) => Err(OsSecretError::Backend(format!("CredWriteW failed (Win32 error {err})"))),
        None => Ok(()),
    }
}

pub fn secret_delete(service: &str, account: &str) -> Result<(), OsSecretError> {
    let target_w = target(service, account);
    let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_NOT_FOUND {
            return Ok(());
        }
        return Err(OsSecretError::Backend(format!("CredDeleteW failed (Win32 error {err})")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// The system proxy, as .NET's `HttpWindowsProxy` reads it for the C# app's automatic proxy method.

/// `WINHTTP_CURRENT_USER_IE_PROXY_CONFIG`.
#[repr(C)]
struct IeProxyConfig {
    auto_detect: i32,
    auto_config_url: *mut u16,
    proxy: *mut u16,
    proxy_bypass: *mut u16,
}

/// `WINHTTP_AUTOPROXY_OPTIONS`.
#[repr(C)]
struct AutoProxyOptions {
    flags: u32,
    auto_detect_flags: u32,
    auto_config_url: *const u16,
    reserved1: *mut c_void,
    reserved2: u32,
    auto_logon_if_challenged: i32,
}

/// `WINHTTP_PROXY_INFO`.
#[repr(C)]
struct ProxyInfo {
    access_type: u32,
    proxy: *mut u16,
    proxy_bypass: *mut u16,
}

const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;
const WINHTTP_ACCESS_TYPE_NAMED_PROXY: u32 = 3;
const WINHTTP_AUTOPROXY_AUTO_DETECT: u32 = 0x1;
const WINHTTP_AUTOPROXY_CONFIG_URL: u32 = 0x2;
const WINHTTP_AUTO_DETECT_TYPE_DHCP: u32 = 0x1;
const WINHTTP_AUTO_DETECT_TYPE_DNS_A: u32 = 0x2;
const ERROR_WINHTTP_LOGIN_FAILURE: u32 = 12015;
const ERROR_WINHTTP_AUTODETECTION_FAILED: u32 = 12180;

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpGetIEProxyConfigForCurrentUser(config: *mut IeProxyConfig) -> i32;
    fn WinHttpOpen(agent: *const u16, access_type: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> *mut c_void;
    fn WinHttpGetProxyForUrl(session: *mut c_void, url: *const u16, options: *mut AutoProxyOptions, info: *mut ProxyInfo) -> i32;
}

/// Reads a string WinHTTP allocated, and frees it with `GlobalFree`.
fn take_global_string(p: *mut u16) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
    unsafe { GlobalFree(p.cast()) };
    Some(s)
}

/// The user's Internet Options proxy settings (`WinInetProxyHelper`), or none when WinHTTP can't read them.
fn internet_proxy_config() -> Option<crate::system_proxy::InternetProxyConfig> {
    let mut raw = IeProxyConfig { auto_detect: 0, auto_config_url: ptr::null_mut(), proxy: ptr::null_mut(), proxy_bypass: ptr::null_mut() };
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut raw) } == 0 {
        return None;
    }
    Some(crate::system_proxy::InternetProxyConfig {
        auto_detect: raw.auto_detect != 0,
        auto_config_url: take_global_string(raw.auto_config_url),
        proxy: take_global_string(raw.proxy),
        bypass: take_global_string(raw.proxy_bypass),
    })
}

/// The WinHTTP session the auto settings are evaluated in, opened once, so WinHTTP keeps its cache of the detected
/// script between requests. Held as an address: the handle is only passed back to WinHTTP, which is thread-safe.
fn proxy_session() -> Option<*mut c_void> {
    static SESSION: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let handle = *SESSION.get_or_init(|| {
        let agent = wide("ShareX");
        unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, ptr::null(), ptr::null(), 0) as usize }
    });
    (handle != 0).then_some(handle as *mut c_void)
}

/// When auto-detection last failed: .NET doesn't try it again for two minutes (`RecentAutoDetectionInterval`), as
/// each attempt can take seconds.
static AUTO_DETECT_FAILED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// What the auto settings say for `target` (`WinInetProxyHelper.GetProxyForUrl`): `Some(None)` to go direct,
/// `Some(Some(list))` for a proxy list, `None` when they gave no answer (no script, or it failed).
fn auto_proxy_for(config: &crate::system_proxy::InternetProxyConfig, target: &str) -> Option<Option<String>> {
    let session = proxy_session()?;
    let config_url = config.auto_config_url.as_deref().filter(|u| !u.is_empty()).map(wide);
    let mut flags = 0;
    if config_url.is_some() {
        flags |= WINHTTP_AUTOPROXY_CONFIG_URL;
    }
    let recently_failed = AUTO_DETECT_FAILED.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(120));
    if config.auto_detect && !recently_failed {
        flags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
    }
    if flags == 0 {
        return None;
    }
    let url = wide(target);
    // First without sending the user's credentials to the script's server, then with them if it asks.
    for auto_logon in [0, 1] {
        let mut options = AutoProxyOptions {
            flags,
            auto_detect_flags: if flags & WINHTTP_AUTOPROXY_AUTO_DETECT != 0 { WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A } else { 0 },
            auto_config_url: config_url.as_ref().map_or(ptr::null(), |u| u.as_ptr()),
            reserved1: ptr::null_mut(),
            reserved2: 0,
            auto_logon_if_challenged: auto_logon,
        };
        let mut info = ProxyInfo { access_type: 0, proxy: ptr::null_mut(), proxy_bypass: ptr::null_mut() };
        if unsafe { WinHttpGetProxyForUrl(session, url.as_ptr(), &mut options, &mut info) } != 0 {
            let proxy = take_global_string(info.proxy);
            let _ = take_global_string(info.proxy_bypass);
            return Some(if info.access_type == WINHTTP_ACCESS_TYPE_NAMED_PROXY { proxy.filter(|p| !p.trim().is_empty()) } else { None });
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_WINHTTP_AUTODETECTION_FAILED
            && flags & WINHTTP_AUTOPROXY_AUTO_DETECT != 0
            && let Ok(mut failed) = AUTO_DETECT_FAILED.lock()
        {
            *failed = Some(std::time::Instant::now());
        }
        if err != ERROR_WINHTTP_LOGIN_FAILURE {
            break;
        }
    }
    None
}

/// The proxy the user's Internet Options give for `target` (`HttpWindowsProxy.GetProxy`), as `http://host:port`, or
/// none to go direct: the auto settings (detection, then the setup script) first, then, when they give no answer,
/// the manual proxy and its bypass list.
pub fn system_proxy(target: &str) -> Option<String> {
    let config = internet_proxy_config()?;
    if config.auto_settings_used()
        && let Some(answer) = auto_proxy_for(&config, target)
    {
        let https = target.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
        let (insecure, secure) = crate::system_proxy::parse_proxy_list(&answer?);
        return if https { secure } else { insecure };
    }
    config.manual_proxy_for(target)
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    use crate::system_proxy::InternetProxyConfig;
    use std::io::{Read, Write};

    #[test]
    fn reads_the_internet_options() {
        assert!(internet_proxy_config().is_some(), "WinHTTP reads the current user's settings");
        // Whatever this machine's settings are, the answer is a proxy URL or direct.
        if let Some(p) = system_proxy("https://example.com/") {
            assert!(p.starts_with("http://"), "{p}");
        }
    }

    #[test]
    fn a_setup_script_picks_the_proxy_per_url() {
        // A PAC script served from a local socket, as a setup script URL in Internet Options names it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let script = "function FindProxyForURL(url, host) { if (host == \"direct.example\") return \"DIRECT\"; return \"PROXY pac-proxy.example:3128\"; }";
            // WinHTTP may fetch the script more than once (once per evaluation, or again with credentials).
            listener.set_nonblocking(false).unwrap();
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}", script.len());
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        let config = InternetProxyConfig { auto_config_url: Some(format!("http://127.0.0.1:{port}/proxy.pac")), ..Default::default() };
        assert_eq!(auto_proxy_for(&config, "https://upload.example/x"), Some(Some("pac-proxy.example:3128".to_string())));
        assert_eq!(auto_proxy_for(&config, "https://direct.example/x"), Some(None));
        drop(server);
    }
}
