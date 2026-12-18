//! MEGA file uploader (`ShareX.UploadersLib/FileUploaders/Mega.cs`):
//! chunked AES-128-CTR + CBC-MAC file encryption, attribute/key encryption,
//! `X-Hashcash` proof-of-work verification, v1/v2 account login (including RSA
//! session decryption), and folder listing.

use crate::UploadData;
use crate::config::{MegaFolderInfo, UploadersConfig};
use crate::crypto;
use crate::http::{self, Body, Job, Method};
use crate::result::UploadResult;
use crate::url;
use sharex_l10n::{tr, uploaders as s};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

pub const MEGA_API_URL: &str = "https://g.api.mega.co.nz/cs";
pub const MEGA_PUBLIC_FILE_URL: &str = "https://mega.nz/file/";

const INITIAL_CHUNK_SIZE: usize = 128 * 1024;
const MAXIMUM_CHUNK_SIZE: usize = 1024 * 1024;
const UPLOAD_TOKEN_LENGTH: usize = 36;

/// Derived password key and user hash for MEGA v1 or v2 login (`MegaAuthenticationInfo`).
#[derive(Clone, PartialEq, Eq)]
pub struct MegaAuthenticationInfo {
    pub password_key: [u8; 16],
    pub user_hash: String,
}

impl std::fmt::Debug for MegaAuthenticationInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MegaAuthenticationInfo")
            .field("password_key", &"<redacted>")
            .field("user_hash", &crate::oauth::redact_str(&self.user_hash))
            .finish()
    }
}

/// Authenticated MEGA session credentials returned by [`login`].
#[derive(Clone, PartialEq, Eq)]
pub struct MegaSessionInfo {
    pub session_id: String,
    pub master_key: String,
}

impl std::fmt::Debug for MegaSessionInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MegaSessionInfo")
            .field("session_id", &crate::oauth::redact_str(&self.session_id))
            .field("master_key", &crate::oauth::redact_str(&self.master_key))
            .finish()
    }
}

/// Uploads `data` to MEGA using `config.mega_session_id`, `config.mega_master_key`, and optional folder.
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_at(job, config, data, file_name, MEGA_API_URL, MEGA_PUBLIC_FILE_URL)
}

/// Testable entry point targeting a custom MEGA API URL and public file URL prefix.
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    api_url: &str,
    public_file_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let session_id = config.mega_session_id.trim();
    let master_key_bytes = match crypto::base64url_decode(&config.mega_master_key) {
        Ok(bytes) if bytes.len() == 16 => {
            let mut key = [0u8; 16];
            key.copy_from_slice(&bytes);
            key
        }
        _ => {
            result.errors.push(tr(s::Mega_Login_required).into());
            return result;
        }
    };
    if session_id.is_empty() {
        result.errors.push(tr(s::Mega_Login_required).into());
        return result;
    }

    let client = MegaClient::new(api_url, Some(session_id.to_string()));
    let folder_id = config.mega_selected_folder.id.trim();
    let target_node_id = if folder_id.is_empty() {
        match client.get_root_node_id(job) {
            Ok(id) => id,
            Err(e) => {
                result.errors.push(e);
                return result;
            }
        }
    } else {
        folder_id.to_string()
    };

    let file_size = data.len();
    let upload_url = match client.get_upload_url(job, file_size) {
        Ok(u) => u,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };

    let mut cipher = MegaFileCipher::new();
    let mut completion_handle: Option<String> = None;
    let mut upload_position: u64 = 0;
    // One `ProgressManager(fileSize)` across the chunks, reporting only when it says so.
    let mut progress = http::ProgressManager::new(file_size, Instant::now());
    let chunk_job = job.without_progress();

    for chunk_size in chunk_sizes(data.len() as usize) {
        if job.is_cancelled() {
            return result;
        }
        let mut chunk = if chunk_size > 0 {
            let mut buf = match data.read_range(upload_position, chunk_size as u64) {
                Ok(buf) => buf,
                Err(e) => {
                    result.errors.push(e.to_string());
                    return result;
                }
            };
            cipher.encrypt_chunk(&mut buf);
            buf
        } else {
            Vec::new()
        };

        let chunk_url = format!("{upload_url}/{upload_position}");
        let resp = match http::send(
            &chunk_job,
            Method::Post,
            &chunk_url,
            &[],
            Body::Bytes(std::mem::take(&mut chunk), Some("application/octet-stream".into())),
        ) {
            Ok(r) => r,
            Err(e) => {
                if !job.is_cancelled() {
                    result.errors.push(tr(s::Mega_Upload_rejected).replace("{0}", &e.to_string()));
                }
                return result;
            }
        };

        let trimmed = resp.text.trim();
        if let Ok(code) = trimmed.parse::<i64>()
            && code < 0
        {
            result.errors.push(mega_api_error_message(code));
            return result;
        }
        if !resp.is_success() {
            result.errors.push(tr(s::Mega_Chunk_failed).replace("{0}", &resp.status.to_string()));
            return result;
        }

        if resp.bytes.len() == UPLOAD_TOKEN_LENGTH {
            completion_handle = Some(crypto::base64url_encode(&resp.bytes));
        } else if !resp.bytes.is_empty() {
            result
                .errors
                .push(tr(s::Mega_Invalid_upload_token).replace("{0}", &resp.bytes.len().to_string()));
            return result;
        }

        upload_position += chunk_size as u64;
        if file_size > 0 {
            progress.report(job, chunk_size as u64);
        }
    }

    let Some(completion_handle) = completion_handle.filter(|h| !h.trim().is_empty()) else {
        result.errors.push(tr(s::Mega_No_completion_handle).into());
        return result;
    };

    let full_file_key = cipher.create_full_file_key();
    let encrypted_attributes = match encrypt_attributes(file_name, &cipher.file_key) {
        Ok(b) => b,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    let encrypted_file_key = match crypto::aes128_ecb_transform(&master_key_bytes, &full_file_key, true) {
        Ok(b) => b,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };

    let create_node_req = json!({
        "a": "p",
        "t": target_node_id,
        "n": [{
            "h": completion_handle,
            "t": 0,
            "a": crypto::base64url_encode(&encrypted_attributes),
            "k": crypto::base64url_encode(&encrypted_file_key),
        }]
    });
    let create_node_resp = match client.send_api_request(job, &create_node_req, true) {
        Ok(v) => v,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };

    let node_id = create_node_resp
        .get("f")
        .and_then(|f| f.get(0))
        .and_then(|n| n.get("h"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let Some(node_id) = node_id else {
        result.errors.push(tr(s::Mega_No_node_handle).into());
        return result;
    };

    let public_handle_resp = match client.send_api_request(job, &json!({ "a": "l", "n": node_id }), true) {
        Ok(v) => v,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    let Some(public_handle) = public_handle_resp.as_str().filter(|s| !s.trim().is_empty()) else {
        result.errors.push(tr(s::Mega_No_public_handle).into());
        return result;
    };

    result.response = create_node_resp.to_string();
    result.url = format!("{public_file_url}{public_handle}#{}", crypto::base64url_encode(&full_file_key));
    result.is_success = true;
    result
}

/// Signs in to a MEGA v1 or v2 account (`Mega.LoginAsync`).
pub fn login(job: &Job, email: &str, password: &str, two_factor_code: Option<&str>) -> Result<MegaSessionInfo, String> {
    login_at(job, email, password, two_factor_code, MEGA_API_URL)
}

/// Testable MEGA login targeting a custom API endpoint.
pub fn login_at(
    job: &Job,
    email: &str,
    password: &str,
    two_factor_code: Option<&str>,
    api_url: &str,
) -> Result<MegaSessionInfo, String> {
    let email = email.trim();
    let client = MegaClient::new(api_url, None);

    let pre_login = client.send_api_request(job, &json!({ "a": "us0", "user": email }), false)?;
    let account_version = pre_login.get("v").and_then(Value::as_i64).unwrap_or(0) as i32;
    let salt = pre_login.get("s").and_then(Value::as_str);
    let auth = create_authentication_info(email, password, account_version, salt)?;

    let mut req = json!({
        "a": "us",
        "user": email,
        "uh": auth.user_hash,
    });
    if let Some(mfa) = two_factor_code.map(str::trim).filter(|s| !s.is_empty()) {
        req["mfa"] = Value::String(mfa.to_string());
    }

    let login_resp = client.send_api_request(job, &req, false)?;
    let enc_k = login_resp
        .get("k")
        .and_then(Value::as_str)
        .ok_or_else(|| tr(s::Mega_No_master_key).to_string())?;
    let master_key_vec = crypto::aes128_ecb_transform(&auth.password_key, &crypto::base64url_decode(enc_k)?, false)?;
    if master_key_vec.len() != 16 {
        return Err(tr(s::Mega_Invalid_master_key).into());
    }
    let mut master_key = [0u8; 16];
    master_key.copy_from_slice(&master_key_vec);

    let session_id = if let Some(csid) = login_resp.get("csid").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        let privk_str = login_resp
            .get("privk")
            .and_then(Value::as_str)
            .ok_or_else(|| tr(s::Mega_No_private_key).to_string())?;
        let privk = crypto::base64url_decode(privk_str)?;
        decrypt_session_id(csid, &privk, &master_key)?
    } else {
        let tsid = login_resp.get("tsid").and_then(Value::as_str).unwrap_or("");
        if !validate_temporary_session_id(tsid, &master_key) {
            return Err(tr(s::Mega_Invalid_login_session).into());
        }
        tsid.to_string()
    };

    Ok(MegaSessionInfo {
        session_id,
        master_key: crypto::base64url_encode(&master_key),
    })
}

/// Lists child folders under `parent_id` (or the Cloud Drive root when `parent_id` is `None`/empty).
pub fn get_folders(job: &Job, session_id: &str, master_key_b64: &str, parent_id: Option<&str>) -> Result<Vec<MegaFolderInfo>, String> {
    get_folders_at(job, session_id, master_key_b64, parent_id, MEGA_API_URL)
}

/// Testable folder listing targeting a custom MEGA API endpoint.
pub fn get_folders_at(
    job: &Job,
    session_id: &str,
    master_key_b64: &str,
    parent_id: Option<&str>,
    api_url: &str,
) -> Result<Vec<MegaFolderInfo>, String> {
    let session_id = session_id.trim();
    let master_key_vec = crypto::base64url_decode(master_key_b64)?;
    if session_id.is_empty() || master_key_vec.len() != 16 {
        return Err(tr(s::Mega_Login_required).into());
    }
    let mut master_key = [0u8; 16];
    master_key.copy_from_slice(&master_key_vec);

    let client = MegaClient::new(api_url, Some(session_id.to_string()));
    let resp = client.send_api_request(job, &json!({ "a": "f", "c": 1 }), true)?;
    let nodes = resp.get("f").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);

    let resolved_parent = match parent_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => nodes
            .iter()
            .find(|n| n.get("t").and_then(Value::as_i64) == Some(2))
            .and_then(|n| n.get("h"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| tr(s::Mega_No_root_folder).to_string())?,
    };

    let mut folders: Vec<MegaFolderInfo> = nodes
        .iter()
        .filter(|n| {
            n.get("t").and_then(Value::as_i64) == Some(1)
                && n.get("p").and_then(Value::as_str) == Some(resolved_parent.as_str())
        })
        .filter_map(|n| {
            let id = n.get("h").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?.to_string();
            let name = decrypt_node_name(n, &master_key).unwrap_or_default();
            Some(MegaFolderInfo { id, name })
        })
        .collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    Ok(folders)
}

/// Computes the MEGA proof-of-work `X-Hashcash` response token (`Mega.GenerateHashcashToken`).
pub fn generate_hashcash_token(challenge: &str, job: &Job) -> Result<String, String> {
    let parts: Vec<&str> = challenge.split(':').collect();
    if parts.len() < 4 || parts[0] != "1" {
        return Err(tr(s::Mega_Invalid_pow_challenge).into());
    }
    let easiness: u8 = parts[1]
        .parse()
        .map_err(|_| tr(s::Mega_Invalid_pow_challenge).to_string())?;
    let token_text = parts[3];
    let token = crypto::base64url_decode(token_text)
        .map_err(|_| tr(s::Mega_Invalid_pow_token).to_string())?;
    const TOKEN_LENGTH: usize = 48;
    const PREFIX_LENGTH: usize = 4;
    const REPEAT_COUNT: usize = 262_144;
    if token.len() != TOKEN_LENGTH {
        return Err(tr(s::Mega_Invalid_pow_token).into());
    }

    let token_area_len = REPEAT_COUNT * TOKEN_LENGTH;
    let mut buffer = vec![0u8; PREFIX_LENGTH + token_area_len];
    buffer[PREFIX_LENGTH..PREFIX_LENGTH + TOKEN_LENGTH].copy_from_slice(&token);
    let mut filled = TOKEN_LENGTH;
    while filled < token_area_len {
        let copy_len = filled.min(token_area_len - filled);
        buffer.copy_within(PREFIX_LENGTH..PREFIX_LENGTH + copy_len, PREFIX_LENGTH + filled);
        filled += copy_len;
    }

    let threshold = ((((easiness & 63) as u32) << 1) + 1) << (((easiness >> 6) as u32) * 7 + 3);
    for nonce in 0u32..=u32::MAX {
        if job.is_cancelled() {
            return Err("cancelled".into());
        }
        buffer[0..4].copy_from_slice(&nonce.to_be_bytes());
        let hash = crypto::sha256(&buffer);
        let first_word = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
        if first_word <= threshold {
            return Ok(format!("1:{token_text}:{}", crypto::base64url_encode(&buffer[..PREFIX_LENGTH])));
        }
    }
    Err(tr(s::Mega_Pow_failed).into())
}

/// Derives MEGA v1 or v2 authentication credentials (`Mega.CreateAuthenticationInfo`).
pub fn create_authentication_info(
    email: &str,
    password: &str,
    account_version: i32,
    salt: Option<&str>,
) -> Result<MegaAuthenticationInfo, String> {
    let password_bytes = password_to_bytes(password);
    if account_version == 2
        && let Some(salt_str) = salt.filter(|s| !s.trim().is_empty())
    {
        let salt_bytes = crypto::base64url_decode(salt_str)?;
        let derived = crypto::pbkdf2_hmac_sha512(&password_bytes, &salt_bytes, 100_000, 32);
        let mut password_key = [0u8; 16];
        password_key.copy_from_slice(&derived[..16]);
        return Ok(MegaAuthenticationInfo {
            password_key,
            user_hash: crypto::base64url_encode(&derived[16..32]),
        });
    }
    if account_version == 1 {
        let password_key = prepare_legacy_password_key(&password_bytes);
        let user_hash = create_legacy_user_hash(&email.to_lowercase(), &password_key);
        return Ok(MegaAuthenticationInfo { password_key, user_hash });
    }
    Err(tr(s::Mega_Account_version_unsupported).replace("{0}", &account_version.to_string()))
}

/// Converts a MEGA password into 4-byte-padded Latin-1 bytes (`Mega.PasswordToBytes`).
pub fn password_to_bytes(password: &str) -> Vec<u8> {
    let chars: Vec<u8> = password.encode_utf16().map(|u| u as u8).collect();
    let padded_len = (chars.len() + 3) & !3;
    let mut out = vec![0u8; padded_len];
    out[..chars.len()].copy_from_slice(&chars);
    out
}

fn prepare_legacy_password_key(password_bytes: &[u8]) -> [u8; 16] {
    let mut password_key: [u8; 16] = [
        0x93, 0xC4, 0x67, 0xE3, 0x7D, 0xB0, 0xC7, 0xA4,
        0xD1, 0xBE, 0x3F, 0x81, 0x01, 0x52, 0xCB, 0x56,
    ];
    let mut round_keys_list = Vec::new();
    let mut offset = 0;
    while offset < password_bytes.len() {
        let mut key = [0u8; 16];
        let take = (password_bytes.len() - offset).min(16);
        key[..take].copy_from_slice(&password_bytes[offset..offset + take]);
        round_keys_list.push(crypto::aes128_expand(&key));
        offset += 16;
    }
    for _ in 0..65_536 {
        for rk in &round_keys_list {
            password_key = crypto::aes128_encrypt_block_expanded(rk, &password_key);
        }
    }
    password_key
}

fn create_legacy_user_hash(email_lower: &str, password_key: &[u8; 16]) -> String {
    let mut hash = [0u8; 16];
    for (idx, &b) in email_lower.as_bytes().iter().enumerate() {
        hash[idx % 16] ^= b;
    }
    let rk = crypto::aes128_expand(password_key);
    for _ in 0..16_384 {
        hash = crypto::aes128_encrypt_block_expanded(&rk, &hash);
    }
    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&hash[0..4]);
    out[4..8].copy_from_slice(&hash[8..12]);
    crypto::base64url_encode(&out)
}

/// Decrypts a MEGA RSA-encrypted session ID (`Mega.DecryptSessionID`).
pub fn decrypt_session_id(
    encrypted_session_id: &str,
    encrypted_private_key: &[u8],
    account_master_key: &[u8; 16],
) -> Result<String, String> {
    let padded_len = encrypted_private_key.len().div_ceil(16) * 16;
    let mut padded = vec![0u8; padded_len];
    padded[..encrypted_private_key.len()].copy_from_slice(encrypted_private_key);
    let private_key = crypto::aes128_ecb_transform(account_master_key, &padded, false)?;

    let mut offset = 0;
    let p = read_mpi(&private_key, &mut offset)?;
    let q = read_mpi(&private_key, &mut offset)?;
    let d = read_mpi(&private_key, &mut offset)?;
    let _ = read_mpi(&private_key, &mut offset)?;

    let encrypted_session_bytes = crypto::base64url_decode(encrypted_session_id)?;
    let mut session_offset = 0;
    let encrypted_session = read_mpi(&encrypted_session_bytes, &mut session_offset)?;
    let modulus = crypto::mul_be(p, q);
    let decrypted = crypto::mod_pow_be(encrypted_session, d, &modulus)?;
    if decrypted.len() < 43 {
        return Err(tr(s::Mega_Invalid_encrypted_session).into());
    }
    Ok(crypto::base64url_encode(&decrypted[..43]))
}

/// Validates a MEGA temporary session ID (`Mega.ValidateTemporarySessionID`).
pub fn validate_temporary_session_id(temporary_session_id: &str, account_master_key: &[u8; 16]) -> bool {
    if temporary_session_id.trim().is_empty() {
        return false;
    }
    let Ok(session_bytes) = crypto::base64url_decode(temporary_session_id) else {
        return false;
    };
    if session_bytes.len() != 32 {
        return false;
    }
    let Ok(challenge) = crypto::aes128_ecb_transform(account_master_key, &session_bytes[16..32], false) else {
        return false;
    };
    crypto::constant_time_eq(&session_bytes[..16], &challenge)
}

fn read_mpi<'a>(data: &'a [u8], offset: &mut usize) -> Result<&'a [u8], String> {
    if *offset + 2 > data.len() {
        return Err(tr(s::Mega_Invalid_mpi).into());
    }
    let bit_length = (data[*offset] as usize) * 256 + (data[*offset + 1] as usize);
    let byte_length = bit_length.div_ceil(8);
    *offset += 2;
    if byte_length == 0 || *offset + byte_length > data.len() {
        return Err(tr(s::Mega_Invalid_mpi).into());
    }
    let slice = &data[*offset..*offset + byte_length];
    *offset += byte_length;
    Ok(slice)
}

/// Encrypts MEGA node attributes `"MEGA{\"n\":\"...\"}"` with zero-padded AES-128-CBC (zero IV).
pub fn encrypt_attributes(file_name: &str, file_key: &[u8; 16]) -> Result<Vec<u8>, String> {
    let payload = format!("MEGA{}", json!({ "n": file_name }));
    let mut data = payload.into_bytes();
    let padded_len = data.len().div_ceil(16) * 16;
    data.resize(padded_len, 0);
    crypto::aes128_cbc_encrypt_nopad(file_key, &[0u8; 16], &data)
}

fn decrypt_node_name(node: &Value, master_key: &[u8; 16]) -> Option<String> {
    let enc_attr = node.get("a").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?;
    let key_data = node.get("k").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?;
    let attr_bytes = crypto::base64url_decode(enc_attr).ok()?;
    if attr_bytes.is_empty() || !attr_bytes.len().is_multiple_of(16) {
        return None;
    }

    for entry in key_data.split('/') {
        let encoded_key = entry.split_once(':').map(|(_, k)| k).unwrap_or(entry);
        let Ok(enc_key) = crypto::base64url_decode(encoded_key) else { continue };
        if enc_key.len() != 16 {
            continue;
        }
        let Ok(folder_key_vec) = crypto::aes128_ecb_transform(master_key, &enc_key, false) else { continue };
        let mut folder_key = [0u8; 16];
        folder_key.copy_from_slice(&folder_key_vec);
        let Ok(decrypted) = crypto::aes128_cbc_decrypt_nopad(&folder_key, &[0u8; 16], &attr_bytes) else { continue };
        let Ok(text) = std::str::from_utf8(&decrypted) else { continue };
        let text = text.trim_end_matches('\0');
        let Some(json_part) = text.strip_prefix("MEGA") else { continue };
        if let Ok(v) = serde_json::from_str::<Value>(json_part)
            && let Some(name) = v.get("n").and_then(Value::as_str)
        {
            return Some(name.to_string());
        }
    }
    None
}

/// Computes MEGA's progressive chunk schedule: 128 KiB, 256 KiB, ..., capped at 1 MiB.
pub fn chunk_sizes(file_size: usize) -> Vec<usize> {
    if file_size == 0 {
        return vec![0];
    }
    let mut out = Vec::new();
    let mut remaining = file_size;
    let mut chunk = INITIAL_CHUNK_SIZE;
    while remaining > 0 {
        let current = chunk.min(remaining);
        out.push(current);
        remaining -= current;
        chunk = (chunk + INITIAL_CHUNK_SIZE).min(MAXIMUM_CHUNK_SIZE);
    }
    out
}

/// Chunked AES-128-CTR + CBC-MAC cipher matching `Mega.MegaFileCipher`.
pub struct MegaFileCipher {
    round_keys: [[u8; 16]; 11],
    file_mac: [u8; 16],
    counter: u64,
    pub file_key: [u8; 16],
    pub iv: [u8; 8],
    pub meta_mac: [u8; 8],
}

impl Default for MegaFileCipher {
    fn default() -> Self {
        Self::new()
    }
}

impl MegaFileCipher {
    pub fn new() -> Self {
        let key_bytes = crypto::random_bytes(16);
        let iv_bytes = crypto::random_bytes(8);
        let mut file_key = [0u8; 16];
        let mut iv = [0u8; 8];
        file_key.copy_from_slice(&key_bytes);
        iv.copy_from_slice(&iv_bytes);
        Self::with_key_and_iv(file_key, iv)
    }

    pub fn with_key_and_iv(file_key: [u8; 16], iv: [u8; 8]) -> Self {
        let round_keys = crypto::aes128_expand(&file_key);
        Self {
            round_keys,
            file_mac: [0u8; 16],
            counter: 0,
            file_key,
            iv,
            meta_mac: [0u8; 8],
        }
    }

    /// Encrypts one chunk in-place with AES-128-CTR and updates the MEGA chunk/file CBC-MAC.
    pub fn encrypt_chunk(&mut self, data: &mut [u8]) {
        let mut chunk_mac = [0u8; 16];
        chunk_mac[0..8].copy_from_slice(&self.iv);
        chunk_mac[8..16].copy_from_slice(&self.iv);

        let mut offset = 0;
        while offset < data.len() {
            let block_len = (data.len() - offset).min(16);
            let mut plain_block = [0u8; 16];
            plain_block[..block_len].copy_from_slice(&data[offset..offset + block_len]);

            let mut counter_block = [0u8; 16];
            counter_block[0..8].copy_from_slice(&self.iv);
            counter_block[8..16].copy_from_slice(&self.counter.to_be_bytes());
            self.counter += 1;
            let key_stream = crypto::aes128_encrypt_block_expanded(&self.round_keys, &counter_block);

            for i in 0..16 {
                chunk_mac[i] ^= plain_block[i];
            }
            chunk_mac = crypto::aes128_encrypt_block_expanded(&self.round_keys, &chunk_mac);

            for i in 0..block_len {
                data[offset + i] = plain_block[i] ^ key_stream[i];
            }
            offset += 16;
        }

        for i in 0..16 {
            self.file_mac[i] ^= chunk_mac[i];
        }
        self.file_mac = crypto::aes128_encrypt_block_expanded(&self.round_keys, &self.file_mac);

        for i in 0..4 {
            self.meta_mac[i] = self.file_mac[i] ^ self.file_mac[i + 4];
            self.meta_mac[i + 4] = self.file_mac[i + 8] ^ self.file_mac[i + 12];
        }
    }

    /// Produces the 32-byte MEGA full file key (`k0^iv || k1^mac || iv || mac`).
    pub fn create_full_file_key(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..8 {
            out[i] = self.file_key[i] ^ self.iv[i];
            out[i + 16] = self.iv[i];
        }
        for i in 8..16 {
            out[i] = self.file_key[i] ^ self.meta_mac[i - 8];
            out[i + 16] = self.meta_mac[i - 8];
        }
        out
    }
}

/// Maps MEGA numeric API error codes to their user-facing messages (`MegaApiException.GetErrorMessage`).
pub fn mega_api_error_message(code: i64) -> String {
    match code {
        -3 => tr(s::Mega_Api_temporary_error).into(),
        -4 => tr(s::Mega_Api_rate_limited).into(),
        -9 => tr(s::Mega_Api_not_found).into(),
        -11 => tr(s::Mega_Api_access_denied).into(),
        -14 => tr(s::Mega_Api_key_rejected).into(),
        -15 => tr(s::Mega_Api_session_expired).into(),
        -16 => tr(s::Mega_Api_account_blocked).into(),
        -17 => tr(s::Mega_Api_quota_exceeded).into(),
        -18 => tr(s::Mega_Api_unavailable).into(),
        -26 => tr(s::Mega_Api_two_factor_required).into(),
        -27 => tr(s::Mega_Api_two_factor_invalid).into(),
        -29 => tr(s::Mega_Api_pow_required).into(),
        _ => tr(s::Mega_Api_error).replace("{0}", &code.to_string()),
    }
}

struct MegaClient {
    api_url: String,
    session_id: Option<String>,
    sequence_number: AtomicI64,
}

impl MegaClient {
    fn new(api_url: &str, session_id: Option<String>) -> Self {
        let seed = fastrand::i32(1..i32::MAX) as i64;
        Self {
            api_url: api_url.to_string(),
            session_id,
            sequence_number: AtomicI64::new(seed),
        }
    }

    fn get_root_node_id(&self, job: &Job) -> Result<String, String> {
        let resp = self.send_api_request(job, &json!({ "a": "f", "c": 1 }), true)?;
        resp.get("f")
            .and_then(Value::as_array)
            .and_then(|nodes| nodes.iter().find(|n| n.get("t").and_then(Value::as_i64) == Some(2)))
            .and_then(|n| n.get("h"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| tr(s::Mega_No_root_folder).to_string())
    }

    fn get_upload_url(&self, job: &Job, file_size: u64) -> Result<String, String> {
        let resp = self.send_api_request(
            job,
            &json!({ "a": "u", "ssl": 2, "v": 3, "s": file_size }),
            true,
        )?;
        resp.get("p")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|u| u.trim_end_matches('/').to_string())
            .ok_or_else(|| tr(s::Mega_No_upload_url).to_string())
    }

    fn send_api_request(&self, job: &Job, request: &Value, include_session: bool) -> Result<Value, String> {
        let req_id = self.sequence_number.fetch_add(1, Ordering::Relaxed) + 1;
        let mut req_url = format!("{}?id={req_id}", self.api_url);
        if include_session
            && let Some(sid) = self.session_id.as_deref().filter(|s| !s.trim().is_empty())
        {
            req_url.push_str("&sid=");
            req_url.push_str(&url::url_encode(sid, false));
        }

        let payload = Value::Array(vec![request.clone()]).to_string().into_bytes();
        let meta_job = job.without_progress();
        let mut hashcash: Option<String> = None;

        for attempt in 0..2 {
            let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
            if let Some(hc) = &hashcash {
                headers.push(("X-Hashcash".to_string(), hc.clone()));
            }
            let resp = http::send(
                &meta_job,
                Method::Post,
                &req_url,
                &headers,
                Body::json(payload.clone()),
            )
            .map_err(|e| tr(s::Mega_Request_failed).replace("{0}", &e.to_string()))?;

            if resp.status == 402 {
                let challenge = resp.header("X-Hashcash").unwrap_or("");
                if attempt > 0 || challenge.trim().is_empty() {
                    return Err(tr(s::Mega_Pow_failed).into());
                }
                hashcash = Some(generate_hashcash_token(challenge, job)?);
                continue;
            }

            if !resp.is_success() {
                return Err(tr(s::Mega_Http_status).replace("{0}", &resp.status.to_string()));
            }
            if resp.text.trim().is_empty() {
                return Err(tr(s::Mega_Empty_response).into());
            }

            let parsed: Value = serde_json::from_str(&resp.text).map_err(|_| {
                let cmd = request.get("a").and_then(Value::as_str).unwrap_or("unknown");
                if resp.text.trim_start().starts_with('<') {
                    tr(s::Mega_Returned_html).replace("{0}", cmd)
                } else {
                    tr(s::Mega_Returned_payload).replace("{0}", &resp.text.len().to_string()).replace("{1}", cmd)
                }
            })?;

            let mut token = match parsed {
                Value::Array(mut arr) => {
                    if arr.is_empty() {
                        return Err(tr(s::Mega_Empty_response).into());
                    }
                    arr.remove(0)
                }
                other => other,
            };
            if let Value::Object(mut map) = token {
                if let Some(res) = map.remove("result") {
                    token = res;
                } else {
                    token = Value::Object(map);
                }
            }
            if let Some(code) = token.as_i64()
                && code < 0
            {
                return Err(mega_api_error_message(code));
            }
            return Ok(token);
        }

        Err(tr(s::Mega_Pow_failed).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mega_auth_and_session_debug_redact_secrets() {
        let auth = MegaAuthenticationInfo {
            password_key: [0xAB; 16],
            user_hash: "SECRET_USER_HASH".into(),
        };
        let auth_dbg = format!("{auth:?}");
        assert!(!auth_dbg.contains("171"), "{auth_dbg}");
        assert!(!auth_dbg.contains("SECRET_USER_HASH"), "{auth_dbg}");
        assert!(auth_dbg.contains("<redacted>"), "{auth_dbg}");

        let session = MegaSessionInfo {
            session_id: "SECRET_SESSION_ID".into(),
            master_key: "SECRET_MASTER_KEY".into(),
        };
        let session_dbg = format!("{session:?}");
        assert!(!session_dbg.contains("SECRET_SESSION_ID"), "{session_dbg}");
        assert!(!session_dbg.contains("SECRET_MASTER_KEY"), "{session_dbg}");
        assert!(session_dbg.contains("<redacted>"), "{session_dbg}");
    }
}
