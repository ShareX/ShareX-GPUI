//! Built-in text uploaders (`ShareX.UploadersLib/TextUploaders`): Pastebin, Paste2, Slexy, Paste.ee,
//! uPaste, OneTimeSecret, Pastie, and PrivateBin.

use crate::config::{PastebinExpiration, PastebinPrivacy, PastebinSettings, PrivateBinSettings, UploadersConfig, de_null_default};
use crate::crypto;
use crate::http::{self, Body, Job, Method, Multipart};
use crate::result::UploadResult;
use crate::url;
use base64::Engine as _;
use serde::Deserialize;
use sharex_l10n::{tr, uploaders as s};

pub const PASTEBIN_LOGIN_URL: &str = "https://pastebin.com/api/api_login.php";
pub const PASTEBIN_POST_URL: &str = "https://pastebin.com/api/api_post.php";
pub const PASTEBIN_RAW_BASE: &str = "https://pastebin.com/raw/";
pub const PASTE2_URL: &str = "https://paste2.org/";
pub const SLEXY_URL: &str = "http://slexy.org/index.php/submit";
pub const PASTE_EE_URL: &str = "https://api.paste.ee/v1/pastes";
pub const UPASTE_URL: &str = "https://upaste.me/api/v2/paste";
pub const ONETIMESECRET_API_URL: &str = "https://onetimesecret.com/api/v1/share";
pub const ONETIMESECRET_SHARE_BASE: &str = "https://onetimesecret.com/secret/";
pub const PASTIE_URL: &str = "http://pastie.org/pastes";

use crate::http::basic_auth_header;

fn is_http_url(u: &str) -> bool {
    let lower = u.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

// ---- Pastebin (`Pastebin.cs`) ----

/// Logs in to Pastebin to obtain a `UserKey` (`Pastebin.LoginAsync`).
pub fn pastebin_login(job: &Job, errors: &mut Vec<String>, api_key: &str, settings: &mut PastebinSettings) -> bool {
    pastebin_login_at(job, errors, api_key, settings, PASTEBIN_LOGIN_URL)
}

pub fn pastebin_login_at(
    job: &Job,
    errors: &mut Vec<String>,
    api_key: &str,
    settings: &mut PastebinSettings,
    endpoint: &str,
) -> bool {
    let username = settings.username.clone().unwrap_or_default();
    let password = settings.password.clone().unwrap_or_default();
    if !username.is_empty() && !password.is_empty() {
        let form = Multipart::new(vec![
            ("api_dev_key".into(), api_key.to_string()),
            ("api_user_name".into(), username),
            ("api_user_password".into(), password),
        ]);
        if let Some(resp) = http::request(job, errors, Method::Post, endpoint, &[], Body::Multipart(form))
            && resp.is_success()
        {
            let trimmed = resp.text.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("Bad API request")
                && !crate::legacy_secrets::is_protected(trimmed)
            {
                settings.user_key = Some(trimmed.to_string());
                return true;
            }
        }
    }
    settings.user_key = None;
    errors.push(tr(s::Pastebin_Login_failed).to_string());
    false
}

fn pastebin_privacy_code(privacy: PastebinPrivacy) -> &'static str {
    match privacy {
        PastebinPrivacy::Public => "0",
        PastebinPrivacy::Unlisted => "1",
        PastebinPrivacy::Private => "2",
    }
}

fn pastebin_expiration_code(exp: PastebinExpiration) -> &'static str {
    match exp {
        PastebinExpiration::N => "N",
        PastebinExpiration::M10 => "10M",
        PastebinExpiration::H1 => "1H",
        PastebinExpiration::D1 => "1D",
        PastebinExpiration::W1 => "1W",
        PastebinExpiration::W2 => "2W",
        PastebinExpiration::M1 => "1M",
    }
}

/// Uploads text to Pastebin (`Pastebin.UploadTextCoreAsync`). Pastebin's own text format wins; the task's is used
/// only when that is empty (`PastebinTextUploaderService.CreateUploader`).
pub fn pastebin(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    let api_key = crate::api_keys::PASTEBIN_KEY;
    pastebin_to(job, config, api_key, text, PASTEBIN_POST_URL, PASTEBIN_RAW_BASE)
}

/// [`pastebin`] against another endpoint.
pub fn pastebin_to(job: &Job, config: &UploadersConfig, api_key: &str, text: &str, endpoint: &str, raw_base_url: &str) -> UploadResult {
    pastebin_upload_at(job, &config.pastebin_settings, api_key, &config.task_text_format, text, endpoint, raw_base_url)
}

pub fn pastebin_upload_at(
    job: &Job,
    settings: &PastebinSettings,
    api_key: &str,
    default_text_format: &str,
    text: &str,
    endpoint: &str,
    raw_base_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let text_format = settings
        .text_format
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(default_text_format);
    let mut args = vec![
        ("api_dev_key".into(), api_key.to_string()),
        ("api_option".into(), "paste".into()),
        ("api_paste_code".into(), text.to_string()),
        ("api_paste_name".into(), settings.title.clone().unwrap_or_default()),
        ("api_paste_format".into(), text_format.to_string()),
        ("api_paste_private".into(), pastebin_privacy_code(settings.exposure).into()),
        ("api_paste_expire_date".into(), pastebin_expiration_code(settings.expiration).into()),
    ];
    if let Some(user_key) = settings.user_key.as_deref().filter(|k| !k.is_empty()) {
        args.push(("api_user_key".into(), user_key.to_string()));
    }
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &[], Body::Multipart(Multipart::new(args))) else {
        return result;
    };
    let trimmed = resp.text.trim().to_string();
    if !resp.is_success() {
        return result;
    }
    result.response = trimmed.clone();
    if is_http_url(&trimmed) {
        result.is_success = true;
        result.url = if settings.raw_url {
            let id = url::remove_query(&trimmed).trim_end_matches('/').rsplit('/').next().unwrap_or("");
            url::combine(raw_base_url, id)
        } else {
            trimmed
        };
    } else if !trimmed.is_empty() {
        result.errors.push(trimmed);
    }
    result
}

// ---- Paste2 (`Paste2.cs`) ----

/// Uploads text to Paste2 (`Paste2.UploadTextCoreAsync`) in the task's text format
/// (`Paste2TextUploaderService.CreateUploader`).
pub fn paste2(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    paste2_to(job, config, text, PASTE2_URL)
}

/// [`paste2`] against another endpoint.
pub fn paste2_to(job: &Job, config: &UploadersConfig, text: &str, endpoint: &str) -> UploadResult {
    paste2_upload_at(job, text, &config.task_text_format, "", endpoint)
}

pub fn paste2_upload_at(job: &Job, text: &str, text_format: &str, description: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let form = Multipart::new(vec![
        ("code".into(), text.to_string()),
        ("lang".into(), text_format.to_string()),
        ("description".into(), description.to_string()),
        ("parent".into(), String::new()),
    ]);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &[], Body::Multipart(form)) else {
        return result;
    };
    result.set_response(&resp);
    if resp.is_success() {
        result.is_success = true;
        result.url = resp.url;
    }
    result
}

// ---- Slexy (`Slexy.cs`) ----

#[derive(Clone, Debug)]
pub struct SlexySettings {
    pub text_format: String,
    pub author: String,
    pub is_private: bool,
    pub description: String,
    pub line_numbers: bool,
    pub expiration: String,
}

impl Default for SlexySettings {
    fn default() -> Self {
        Self {
            text_format: "text".into(),
            author: String::new(),
            is_private: true,
            description: String::new(),
            line_numbers: true,
            expiration: "2592000".into(),
        }
    }
}

/// Uploads text to Slexy (`Slexy.UploadTextCoreAsync`) in the task's text format
/// (`SlexyTextUploaderService.CreateUploader`).
pub fn slexy(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    slexy_to(job, config, text, SLEXY_URL)
}

/// [`slexy`] against another endpoint.
pub fn slexy_to(job: &Job, config: &UploadersConfig, text: &str, endpoint: &str) -> UploadResult {
    let settings = SlexySettings { text_format: config.task_text_format.clone(), ..Default::default() };
    slexy_upload_at(job, text, &settings, endpoint)
}

pub fn slexy_upload_at(job: &Job, text: &str, settings: &SlexySettings, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let form = Multipart::new(vec![
        ("raw_paste".into(), text.to_string()),
        ("author".into(), settings.author.clone()),
        ("comment".into(), String::new()),
        ("desc".into(), settings.description.clone()),
        ("expire".into(), settings.expiration.clone()),
        ("language".into(), settings.text_format.clone()),
        ("linenumbers".into(), if settings.line_numbers { "1" } else { "0" }.into()),
        ("permissions".into(), if settings.is_private { "1" } else { "0" }.into()),
        ("submit".into(), "Submit Paste".into()),
        ("tabbing".into(), "true".into()),
        ("tabtype".into(), "real".into()),
    ]);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &[], Body::Multipart(form)) else {
        return result;
    };
    result.set_response(&resp);
    if resp.is_success() {
        result.is_success = true;
        result.url = resp.url;
    }
    result
}

// ---- Paste.ee (`Paste_ee.cs`) ----

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct PasteEeResponse {
    #[serde(deserialize_with = "de_null_default")]
    link: String,
}

/// Uploads text to Paste.ee (`Paste_ee.UploadTextCoreAsync`).
pub fn paste_ee(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    paste_ee_upload_at(job, config, text, PASTE_EE_URL)
}

pub fn paste_ee_upload_at(job: &Job, config: &UploadersConfig, text: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let api_key = if !config.paste_ee_user_key.trim().is_empty() {
        config.paste_ee_user_key.trim()
    } else {
        crate::api_keys::PASTE_EE_KEY
    };
    if api_key.is_empty() {
        result.errors.push(tr(s::Common_API_key_is_missing).to_string());
        return result;
    }
    if text.is_empty() {
        return result;
    }
    let payload = serde_json::json!({
        "encrypted": config.paste_ee_encrypt_paste,
        "description": "",
        "expiration": "never",
        "sections": [{
            "name": "",
            "syntax": "autodetect",
            "contents": text,
        }],
    })
    .to_string()
    .into_bytes();
    let headers = [("X-Auth-Token".to_string(), api_key.to_string())];
    let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        endpoint,
        &headers,
        Body::json(payload),
    ) else {
        return result;
    };
    result.set_response(&resp);
    if !resp.is_success() {
        return result;
    }
    if let Ok(parsed) = serde_json::from_str::<PasteEeResponse>(&resp.text)
        && !parsed.link.is_empty()
    {
        result.is_success = true;
        result.url = parsed.link;
    }
    result
}

// ---- uPaste (`Upaste.cs`) ----

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct UpastePaste {
    #[serde(deserialize_with = "de_null_default")]
    link: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct UpasteResponse {
    paste: Option<UpastePaste>,
    #[serde(deserialize_with = "de_null_default")]
    error: String,
    #[serde(deserialize_with = "de_null_default")]
    status: String,
}

/// Uploads text to uPaste (`Upaste.UploadTextCoreAsync`).
pub fn upaste(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    upaste_upload_at(job, config, text, UPASTE_URL)
}

pub fn upaste_upload_at(job: &Job, config: &UploadersConfig, text: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let mut headers = Vec::new();
    if !config.upaste_user_key.is_empty() {
        headers.push(("Authorization".into(), format!("Bearer {}", config.upaste_user_key)));
    }
    let form = Multipart::new(vec![
        ("paste".into(), text.to_string()),
        ("privacy".into(), if config.upaste_is_public { "0" } else { "1" }.into()),
        ("expire".into(), "0".into()),
    ]);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &headers, Body::Multipart(form)) else {
        return result;
    };
    result.set_response(&resp);
    if !resp.is_success() {
        return result;
    }
    if let Ok(parsed) = serde_json::from_str::<UpasteResponse>(&resp.text) {
        if parsed.status.eq_ignore_ascii_case("success")
            && let Some(link) = parsed.paste.map(|p| p.link).filter(|l| !l.is_empty())
        {
            result.is_success = true;
            result.url = link;
        } else if !parsed.error.is_empty() {
            result.errors.push(parsed.error);
        }
    }
    result
}

// ---- OneTimeSecret (`OneTimeSecret.cs`) ----

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct OneTimeSecretResponse {
    #[serde(deserialize_with = "de_null_default")]
    secret_key: String,
    #[serde(deserialize_with = "de_null_default")]
    message: String,
}

/// Uploads text to OneTimeSecret (`OneTimeSecret.UploadTextCoreAsync`).
pub fn one_time_secret(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    one_time_secret_upload_at(job, config, text, ONETIMESECRET_API_URL, ONETIMESECRET_SHARE_BASE)
}

pub fn one_time_secret_upload_at(
    job: &Job,
    config: &UploadersConfig,
    text: &str,
    endpoint: &str,
    share_base_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let mut headers = Vec::new();
    if !config.one_time_secret_api_username.is_empty() && !config.one_time_secret_api_key.is_empty() {
        headers.push(basic_auth_header(&config.one_time_secret_api_username, &config.one_time_secret_api_key));
    }
    let form = Multipart::new(vec![("secret".into(), text.to_string())]);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &headers, Body::Multipart(form)) else {
        return result;
    };
    result.set_response(&resp);
    if !resp.is_success() {
        return result;
    }
    if let Ok(parsed) = serde_json::from_str::<OneTimeSecretResponse>(&resp.text) {
        if !parsed.secret_key.is_empty() {
            result.is_success = true;
            result.url = url::combine(share_base_url, &parsed.secret_key);
        } else if !parsed.message.is_empty() {
            result.errors.push(parsed.message);
        }
    }
    result
}

// ---- Pastie (`Pastie.cs`) ----

/// Uploads text to Pastie (`Pastie.UploadTextCoreAsync`).
pub fn pastie(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    pastie_upload_at(job, config, text, PASTIE_URL)
}

pub fn pastie_upload_at(job: &Job, config: &UploadersConfig, text: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let body = Body::form(&[
        ("paste[body]".into(), text.to_string()),
        ("paste[restricted]".into(), if config.pastie_is_public { "0" } else { "1" }.into()),
        ("paste[authorization]".into(), "burger".into()),
    ]);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &[], body) else {
        return result;
    };
    result.set_response(&resp);
    if resp.is_success() {
        result.is_success = true;
        result.url = resp.url;
    }
    result
}

// ---- PrivateBin (`PrivateBin.cs`) ----

const PRIVATE_BIN_ITERATIONS: u32 = 100_000;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct PrivateBinResponse {
    status: i32,
    #[serde(deserialize_with = "de_null_default")]
    id: String,
    #[serde(deserialize_with = "de_null_default")]
    url: String,
    #[serde(rename = "deletetoken", deserialize_with = "de_null_default")]
    delete_token: String,
    #[serde(deserialize_with = "de_null_default")]
    message: String,
}

/// Uploads client-encrypted text to PrivateBin (`PrivateBin.UploadTextCoreAsync`).
pub fn private_bin(job: &Job, config: &UploadersConfig, text: &str) -> UploadResult {
    private_bin_upload_at(job, &config.private_bin_settings, text)
}

pub fn private_bin_upload_at(job: &Job, settings: &PrivateBinSettings, text: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }

    let base_url = if settings.custom_url.trim().is_empty() {
        "https://privatebin.net/"
    } else {
        settings.custom_url.trim()
    };

    let key_bytes = crypto::random_bytes(32);
    let public_decryption_key = crypto::base58_encode(&key_bytes);
    let iv_vec = crypto::random_bytes(16);
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&iv_vec);
    let salt = crypto::random_bytes(8);

    let mut pass_bytes = key_bytes;
    if !settings.paste_password.is_empty() {
        pass_bytes.extend_from_slice(settings.paste_password.as_bytes());
    }
    let derived = crypto::pbkdf2_hmac_sha256(&pass_bytes, &salt, PRIVATE_BIN_ITERATIONS, 32);
    let mut aes_key = [0u8; 32];
    aes_key.copy_from_slice(&derived);

    let plain_json = serde_json::json!({ "paste": text }).to_string();
    let encrypted = crypto::aes256_cbc_encrypt(&aes_key, &iv, plain_json.as_bytes());
    let ct = base64::engine::general_purpose::STANDARD.encode(encrypted);

    let adata = serde_json::json!([
        [
            base64::engine::general_purpose::STANDARD.encode(iv),
            base64::engine::general_purpose::STANDARD.encode(&salt),
            PRIVATE_BIN_ITERATIONS,
            256,
            128,
            "aes",
            "cbc",
            "none",
        ],
        settings.format.description(),
        0,
        if settings.burn_after_reading { 1 } else { 0 },
    ]);
    let payload = serde_json::json!({
        "adata": adata,
        "meta": {
            "expire": settings.expiration.description(),
        },
        "v": 2,
        "ct": ct,
    })
    .to_string()
    .into_bytes();

    let mut headers = vec![("X-Requested-With".to_string(), "JSONHttpRequest".to_string())];
    if let (Some(user), Some(pass)) = (
        settings.username.as_deref().filter(|s| !s.is_empty()),
        settings.password.as_deref().filter(|s| !s.is_empty()),
    ) {
        headers.push(basic_auth_header(user, pass));
    }

    let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        base_url,
        &headers,
        Body::json(payload),
    ) else {
        return result;
    };
    result.set_response(&resp);

    if resp.is_success() {
        if let Ok(parsed) = serde_json::from_str::<PrivateBinResponse>(&resp.text) {
            if parsed.status == 0 {
                result.is_success = true;
                result.url = format!("{}#{public_decryption_key}", url::combine(base_url, &parsed.url));
                result.deletion_url = url::with_query(
                    base_url,
                    &[("pasteid".into(), parsed.id), ("deletetoken".into(), parsed.delete_token)],
                );
            } else if !parsed.message.is_empty() {
                result.errors.push(parsed.message);
            }
        }
    } else if resp.status == 401 {
        result.errors.push(tr(s::PrivateBin_Server_requires_authorization).to_string());
    }
    result
}
