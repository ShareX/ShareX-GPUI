//! Built-in file uploaders (`ShareX.UploadersLib/FileUploaders`, UP-26):
//! Puush, MediaFire, SendSpace, ImgFish, Streamable, s-ul, LobFile (Lithiio),
//! transfer.sh, Plik, Pushbullet (file push), and Hostr (Localhostr).

use crate::UploadData;
use crate::config::{AccountType, ImgFishSettings, PlikSettings, PushbulletDevice, PushbulletSettings, UploadersConfig};
use crate::crypto;
use crate::http::{self, Body, Job, Method, Multipart, Progress};
use crate::result::UploadResult;
use crate::services::invalid_config;
use crate::url;
use serde_json::{Value, json};
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};
use std::time::{Duration, Instant};

pub const PUUSH_API_URL: &str = "https://puush.me/api";
pub const MEDIAFIRE_API_URL: &str = "https://www.mediafire.com/api/";
pub const SENDSPACE_API_URL: &str = "http://api.sendspace.com/rest/";
pub const IMGFISH_UPLOAD_URL: &str = "https://img.fish/up";
pub const STREAMABLE_API_HOST: &str = "https://api.streamable.com";
pub const SUL_HOST: &str = "https://s-ul.eu";
pub const LOBFILE_API_URL: &str = "https://lobfile.com/api/v3";
pub const TRANSFERSH_URL: &str = "https://transfer.sh";
pub const PUSHBULLET_API_URL: &str = "https://api.pushbullet.com/v2";
pub const PUSHBULLET_WWW_PUSHES_URL: &str = "https://www.pushbullet.com/pushes";
pub const HOSTR_UPLOAD_URL: &str = "https://api.hostr.co/file";

use crate::http::basic_auth_header;

/// Sends a file as `multipart/form-data` (`SendRequestFile`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn send_file(
    job: &Job,
    result: &mut UploadResult,
    url: &str,
    headers: &[(String, String)],
    form_name: &str,
    file_name: &str,
    data: UploadData,
    args: Vec<(String, String)>,
) -> bool {
    let body = Body::Multipart(Multipart::new(args).file(form_name, file_name, data));
    match http::request(job, &mut result.errors, Method::Post, url, headers, body) {
        Some(r) => {
            result.is_success = result.record_response(r);
            result.is_success
        }
        None => false,
    }
}

pub(crate) fn sleep_cancellable(job: &Job, delay: Duration) -> bool {
    if delay.is_zero() {
        return !job.is_cancelled();
    }
    let start = Instant::now();
    while start.elapsed() < delay {
        if job.is_cancelled() {
            return false;
        }
        let remain = delay.saturating_sub(start.elapsed());
        std::thread::sleep(remain.min(Duration::from_millis(50)));
    }
    !job.is_cancelled()
}

fn json_str_ci<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for &k in keys {
        if let Some(s) = v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Some(s);
        }
    }
    None
}

fn json_bool_ci(v: &Value, keys: &[&str]) -> Option<bool> {
    for &k in keys {
        if let Some(b) = v.get(k).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

// ---- Puush (`Puush.cs`) ----

pub fn puush(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    puush_at(job, &config.puush_api_key, data, file_name, PUUSH_API_URL)
}

pub fn puush_at(job: &Job, api_key: &str, data: UploadData, file_name: &str, api_base: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if api_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Puush")));
        return result;
    }
    let args = vec![
        ("k".to_string(), api_key.to_string()),
        ("z".to_string(), http::user_agent()),
    ];
    let upload_url = url::combine(api_base, "up");
    if !send_file(job, &mut result, &upload_url, &[], "f", file_name, data, args) {
        return result;
    }
    let values: Vec<&str> = result.response.trim().split(',').collect();
    if !values.is_empty() {
        let status = values[0].trim().parse::<i32>().unwrap_or(-2);
        if status < 0 {
            let msg = match status {
                -1 => tr(s::Puush_Authentication_failure),
                -3 => tr(s::Puush_Checksum_error),
                -4 => tr(s::Puush_Insufficient_account_storage),
                _ => tr(s::Puush_Connection_error),
            };
            result.errors.push(msg.into());
            result.is_success = false;
        } else if values.len() > 1 {
            result.url = values[1].trim().to_string();
        }
    }
    result
}

/// Logs in to Puush (`Puush.LoginAsync`) and returns the account API key.
pub fn puush_login(job: &Job, email: &str, password: &str) -> Option<String> {
    puush_login_at(job, email, password, PUUSH_API_URL)
}

pub fn puush_login_at(job: &Job, email: &str, password: &str, api_base: &str) -> Option<String> {
    let args = vec![
        ("e".to_string(), email.to_string()),
        ("p".to_string(), password.to_string()),
        ("z".to_string(), http::user_agent()),
    ];
    let mut errors = Vec::new();
    let resp = http::request(&job.without_progress(), &mut errors, Method::Post, &url::combine(api_base, "auth"), &[], Body::Multipart(Multipart::new(args)))?;
    if !resp.is_success() {
        return None;
    }
    let values: Vec<&str> = resp.text.trim().split(',').collect();
    if values.len() > 1 && values[0].trim().parse::<i32>().is_ok_and(|st| st >= 0) {
        let key = values[1].trim();
        if !key.is_empty() && !crate::legacy_secrets::is_protected(key) {
            return Some(key.to_string());
        }
    }
    None
}

/// Deletes a file on Puush (`Puush.DeleteFileAsync`).
pub fn puush_delete_at(job: &Job, api_key: &str, id: &str, api_base: &str) -> bool {
    let args = vec![
        ("k".to_string(), api_key.to_string()),
        ("i".to_string(), id.to_string()),
        ("z".to_string(), http::user_agent()),
    ];
    let mut errors = Vec::new();
    let Some(resp) = http::request(&job.without_progress(), &mut errors, Method::Post, &url::combine(api_base, "del"), &[], Body::Multipart(Multipart::new(args))) else {
        return false;
    };
    resp.is_success()
        && resp
            .text
            .lines()
            .next()
            .and_then(|line| line.trim().parse::<i32>().ok())
            .is_some_and(|st| st >= 0)
}

// ---- MediaFire (`MediaFire.cs`) ----

pub fn mediafire(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let app_id = crate::api_keys::MEDIAFIRE_APP_ID;
    let api_key = crate::api_keys::MEDIAFIRE_API_KEY;
    mediafire_at(
        job,
        config,
        data,
        file_name,
        app_id,
        api_key,
        MEDIAFIRE_API_URL,
        Duration::from_secs(1),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn mediafire_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    app_id: &str,
    api_key: &str,
    api_url: &str,
    poll_interval: Duration,
) -> UploadResult {
    let mut result = UploadResult::default();
    if config.media_fire_username.is_empty() || config.media_fire_password.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("MediaFire")));
        return result;
    }

    let api_base = if api_url.ends_with('/') { api_url.to_string() } else { format!("{api_url}/") };
    let meta_job = job.without_progress();

    // Step 1: get_session_token.php
    let init_sig = crypto::sha1_hex(
        format!("{}{}{}{}", config.media_fire_username, config.media_fire_password, app_id, api_key).as_bytes(),
    );
    let token_args = vec![
        ("email".into(), config.media_fire_username.clone()),
        ("password".into(), config.media_fire_password.clone()),
        ("application_id".into(), app_id.to_string()),
        ("token_version".into(), "2".into()),
        ("response_format".into(), "json".into()),
        ("signature".into(), init_sig),
    ];
    let Some(token_resp) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Post,
        &format!("{api_base}user/get_session_token.php"),
        &[],
        Body::Multipart(Multipart::new(token_args)),
    ) else {
        return result;
    };
    if !token_resp.is_success() {
        return result;
    }
    let Some(token_inner) = mediafire_extract_response(&token_resp.text, &mut result.errors) else {
        return result;
    };
    let Some(session_token) = token_inner.get("session_token").and_then(Value::as_str).map(str::to_string) else {
        result.errors.push(tr(s::MediaFire_Invalid_response).into());
        return result;
    };
    let Some(signature_time) = token_inner.get("time").and_then(Value::as_str).map(str::to_string) else {
        result.errors.push(tr(s::MediaFire_Invalid_response).into());
        return result;
    };
    let Some(mut signature_key) = token_inner.get("secret_key").and_then(Value::as_i64) else {
        result.errors.push(tr(s::MediaFire_Invalid_response).into());
        return result;
    };

    // Step 2: upload/simple.php
    let upload_path = NameParser::parse_with(NameParserType::Url, &config.media_fire_path);
    let mut upload_args = vec![
        ("session_token".into(), session_token.clone()),
        ("path".into(), upload_path),
        ("response_format".into(), "json".into()),
    ];
    let upload_sig = mediafire_signature(signature_key, &signature_time, "upload/simple.php", &upload_args);
    upload_args.push(("signature".into(), upload_sig));
    let upload_url = url::with_query(&format!("{api_base}upload/simple.php"), &upload_args);
    if !send_file(job, &mut result, &upload_url, &[], "Filedata", file_name, data, Vec::new()) {
        return result;
    }
    let Some(upload_inner) = mediafire_extract_response(&result.response, &mut result.errors) else {
        result.is_success = false;
        return result;
    };
    if upload_inner.get("new_key").and_then(Value::as_str) == Some("yes") {
        signature_key = mediafire_next_key(signature_key);
    }
    let doupload = upload_inner.get("doupload");
    let upload_result_code = doupload.and_then(|d| d.get("result")).and_then(Value::as_i64);
    let upload_key = doupload.and_then(|d| d.get("key")).and_then(Value::as_str).map(str::to_string);
    let Some(upload_key) = upload_key.filter(|_| upload_result_code == Some(0)) else {
        result.errors.push(tr(s::MediaFire_Invalid_response).into());
        result.is_success = false;
        return result;
    };

    // Step 3: upload/poll_upload.php
    loop {
        if job.is_cancelled() {
            result.is_success = false;
            return result;
        }
        let mut poll_args = vec![
            ("session_token".into(), session_token.clone()),
            ("key".into(), upload_key.clone()),
            ("filename".into(), file_name.to_string()),
            ("response_format".into(), "json".into()),
        ];
        let poll_sig = mediafire_signature(signature_key, &signature_time, "upload/poll_upload.php", &poll_args);
        poll_args.push(("signature".into(), poll_sig));
        let Some(poll_resp) = http::request(
            &meta_job,
            &mut result.errors,
            Method::Post,
            &format!("{api_base}upload/poll_upload.php"),
            &[],
            Body::Multipart(Multipart::new(poll_args)),
        ) else {
            result.is_success = false;
            return result;
        };
        if !poll_resp.is_success() {
            result.is_success = false;
            return result;
        }
        let Some(poll_inner) = mediafire_extract_response(&poll_resp.text, &mut result.errors) else {
            result.is_success = false;
            return result;
        };
        if poll_inner.get("new_key").and_then(Value::as_str) == Some("yes") {
            signature_key = mediafire_next_key(signature_key);
        }
        let Some(du) = poll_inner.get("doupload") else {
            result.errors.push(tr(s::MediaFire_Invalid_response).into());
            result.is_success = false;
            return result;
        };
        let Some(du_result) = du.get("result").and_then(Value::as_i64) else {
            result.errors.push(tr(s::MediaFire_Invalid_response).into());
            result.is_success = false;
            return result;
        };
        let Some(status) = du.get("status").and_then(Value::as_i64) else {
            result.errors.push(tr(s::MediaFire_Invalid_response).into());
            result.is_success = false;
            return result;
        };
        let fileerror = du.get("fileerror").and_then(Value::as_i64);
        if du_result != 0 || fileerror.is_some() {
            let desc = du
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| tr(s::Common_Unknown_error));
            result.errors.push(tr(s::MediaFire_Could_not_upload_file).replace("{0}", desc));
            result.is_success = false;
            return result;
        }
        if status == 99 {
            let Some(quickkey) = du.get("quickkey").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                result.errors.push(tr(s::MediaFire_Invalid_response).into());
                result.is_success = false;
                return result;
            };
            let mut link = url::combine("http://www.mediafire.com/view", quickkey);
            if config.media_fire_use_long_link
                && let Some(fname) = du.get("filename").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                link = url::combine(&link, &url::url_encode(fname, false));
            }
            result.url = link;
            result.is_success = true;
            return result;
        }
        if !sleep_cancellable(job, poll_interval) {
            result.is_success = false;
            return result;
        }
    }
}

fn mediafire_extract_response(text: &str, errors: &mut Vec<String>) -> Option<Value> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    let inner = parsed.get("response")?.clone();
    if inner.get("result").and_then(Value::as_str) != Some("Success") {
        let msg = inner
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr(s::Common_Unknown_error));
        errors.push(tr(s::MediaFire_Could_not_upload_file).replace("{0}", msg));
        return None;
    }
    Some(inner)
}

fn mediafire_signature(secret_key: i64, signature_time: &str, suffix: &str, args: &[(String, String)]) -> String {
    let key_mod = secret_key % 256;
    let query = if args.is_empty() {
        format!("/api/{suffix}")
    } else {
        let joined: Vec<String> = args.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("/api/{suffix}?{}", joined.join("&"))
    };
    crypto::md5_hex(format!("{key_mod}{signature_time}{query}").as_bytes())
}

fn mediafire_next_key(secret_key: i64) -> i64 {
    (secret_key.wrapping_mul(16_807)) % 2_147_483_647
}

// ---- SendSpace (`SendSpace.cs`, `SendSpaceManager.cs`) ----

pub fn sendspace(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let api_key = crate::api_keys::SENDSPACE_KEY;
    sendspace_at(job, config, data, file_name, api_key, SENDSPACE_API_URL)
}

#[derive(Debug, Clone)]
struct SendSpaceUploadInfo {
    url: String,
    max_file_size: String,
    upload_identifier: String,
    extra_info: String,
}

pub fn sendspace_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    api_key: &str,
    api_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    if config.send_space_account_type == AccountType::User
        && (config.send_space_username.is_empty() || config.send_space_password.is_empty())
    {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("SendSpace")));
        return result;
    }

    let meta_job = job.without_progress();
    let upload_info = if config.send_space_account_type == AccountType::User {
        // 1. auth.createToken
        let token_args = vec![
            ("method".into(), "auth.createToken".into()),
            ("api_key".into(), api_key.to_string()),
            ("api_version".into(), "1.0".into()),
            ("app_version".into(), "1.0".into()),
            ("response_format".into(), "xml".into()),
        ];
        let Some(token_resp) = http::request(&meta_job, &mut result.errors, Method::Post, api_url, &[], Body::Multipart(Multipart::new(token_args))) else {
            return result;
        };
        let Some(token) = sendspace_parse_result(&token_resp.text, &mut result.errors, |root| {
            xml_child_text(root, "token")
        }) else {
            if result.errors.is_empty() {
                result.errors.push(tr(s::SendSpace_Token_is_missing).into());
            }
            return result;
        };

        // 2. auth.login with md5(token + md5(password))
        let pw_hash = crypto::md5_hex(config.send_space_password.as_bytes());
        let tokened_pw = crypto::md5_hex(format!("{token}{pw_hash}").as_bytes());
        let login_args = vec![
            ("method".into(), "auth.login".into()),
            ("token".into(), token),
            ("user_name".into(), config.send_space_username.clone()),
            ("tokened_password".into(), tokened_pw),
        ];
        let Some(login_resp) = http::request(&meta_job, &mut result.errors, Method::Post, api_url, &[], Body::Multipart(Multipart::new(login_args))) else {
            return result;
        };
        let Some(session_key) = sendspace_parse_result(&login_resp.text, &mut result.errors, |root| {
            xml_child_text(root, "session_key")
        }) else {
            if result.errors.is_empty() {
                result.errors.push(tr(s::SendSpace_Session_key_is_missing).into());
            }
            return result;
        };

        // 3. upload.getInfo
        let info_args = vec![
            ("method".into(), "upload.getInfo".into()),
            ("session_key".into(), session_key),
            ("speed_limit".into(), "0".into()),
        ];
        let Some(info_resp) = http::request(&meta_job, &mut result.errors, Method::Get, &url::with_query(api_url, &info_args), &[], Body::None) else {
            return result;
        };
        sendspace_parse_result(&info_resp.text, &mut result.errors, sendspace_parse_upload_info)
    } else {
        // Anonymous: anonymous.uploadGetInfo
        let info_args = vec![
            ("method".into(), "anonymous.uploadGetInfo".into()),
            ("speed_limit".into(), "0".into()),
            ("api_key".into(), api_key.to_string()),
            ("api_version".into(), "1.0".into()),
            ("app_version".into(), "1.0".into()),
        ];
        let Some(info_resp) = http::request(&meta_job, &mut result.errors, Method::Get, &url::with_query(api_url, &info_args), &[], Body::None) else {
            return result;
        };
        sendspace_parse_result(&info_resp.text, &mut result.errors, sendspace_parse_upload_info)
    };

    let Some(upload_info) = upload_info else {
        if result.errors.is_empty() {
            result.errors.push(tr(s::SendSpace_Upload_information_is_missing).into());
        }
        return result;
    };

    let upload_args = vec![
        ("MAX_FILE_SIZE".into(), upload_info.max_file_size),
        ("UPLOAD_IDENTIFIER".into(), upload_info.upload_identifier),
        ("extra_info".into(), upload_info.extra_info),
    ];
    if !send_file(job, &mut result, &upload_info.url, &[], "userfile", file_name, data, upload_args) {
        return result;
    }

    if result.response.starts_with("upload_status=ok") {
        if let Some(file_id) = extract_sendspace_file_id(&result.response) {
            result.url = format!("http://www.sendspace.com/file/{file_id}");
        }
    } else if let Ok(doc) = roxmltree::Document::parse(&result.response) {
        let root = doc.root_element();
        if xml_child_text(root, "status").as_deref() == Some("ok") {
            if let Some(dl) = xml_child_text(root, "download_url") {
                result.url = dl;
            }
            if let Some(del) = xml_child_text(root, "delete_url") {
                result.deletion_url = del;
            }
        }
    }
    result
}

fn sendspace_parse_result<T>(
    xml: &str,
    errors: &mut Vec<String>,
    extract: impl FnOnce(roxmltree::Node<'_, '_>) -> Option<T>,
) -> Option<T> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "result" {
        return None;
    }
    let method = root.attribute("method").unwrap_or("");
    let status = root.attribute("status").unwrap_or("");
    if status == "fail" {
        if let Some(err_node) = root.children().find(|n| n.is_element() && n.tag_name().name() == "error") {
            let code = err_node.attribute("code").unwrap_or("");
            let text = err_node.attribute("text").unwrap_or("");
            errors.push(
                tr(s::SendSpace_Error_details)
                    .replace("{0}", code)
                    .replace("{1}", method)
                    .replace("{2}", text),
            );
        }
        return None;
    }
    extract(root)
}

fn sendspace_parse_upload_info(root: roxmltree::Node<'_, '_>) -> Option<SendSpaceUploadInfo> {
    let upload = root.children().find(|n| n.is_element() && n.tag_name().name() == "upload")?;
    let url = upload.attribute("url")?.to_string();
    if url.is_empty() {
        return None;
    }
    Some(SendSpaceUploadInfo {
        url,
        max_file_size: upload.attribute("max_file_size").unwrap_or("").to_string(),
        upload_identifier: upload.attribute("upload_identifier").unwrap_or("").to_string(),
        extra_info: upload.attribute("extra_info").unwrap_or("").to_string(),
    })
}

fn xml_child_text(parent: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    parent
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

fn extract_sendspace_file_id(response: &str) -> Option<&str> {
    let idx = response.find("file_id=")?;
    let rest = &response[idx + "file_id=".len()..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let id = &rest[..end];
    (!id.is_empty()).then_some(id)
}

// ---- ImgFish (`ImgFish.cs`) ----

pub fn imgfish(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    imgfish_at(job, &config.img_fish_settings, data, file_name, IMGFISH_UPLOAD_URL)
}

pub fn imgfish_at(
    job: &Job,
    settings: &ImgFishSettings,
    data: UploadData,
    file_name: &str,
    upload_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    if !(ImgFishSettings::MIN_FILE_ID_LENGTH..=ImgFishSettings::MAX_FILE_ID_LENGTH).contains(&settings.file_id_length) {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("ImgFish")));
        return result;
    }
    let args = vec![("length".to_string(), settings.file_id_length.to_string())];
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    if !settings.api_key.trim().is_empty() {
        headers.push(("x-api-key".to_string(), settings.api_key.clone()));
    }
    if !send_file(job, &mut result, upload_url, &headers, "file", file_name, data, args) {
        return result;
    }
    match serde_json::from_str::<Value>(&result.response) {
        Ok(v) => {
            if let Some(err) = json_str_ci(&v, &["error"]) {
                result.errors.push(err.to_string());
                result.is_success = false;
            } else if let Some(link) = json_str_ci(&v, &["link"]) {
                result.url = link.to_string();
                if let Some(destroy) = json_str_ci(&v, &["destroy"]) {
                    result.deletion_url = destroy.to_string();
                }
            } else {
                result.errors.push(tr(s::Common_Unknown_error).into());
                result.is_success = false;
            }
        }
        Err(_) => {
            result.errors.push(tr(s::Common_Unknown_error).into());
            result.is_success = false;
        }
    }
    result
}

// ---- Streamable (`Streamable.cs`) ----

pub fn streamable(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    streamable_at(job, config, data, file_name, STREAMABLE_API_HOST, Duration::from_secs(1))
}

pub fn streamable_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    host: &str,
    poll_interval: Duration,
) -> UploadResult {
    let mut result = UploadResult::default();
    if config.streamable_username.is_empty() || config.streamable_password.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Streamable")));
        return result;
    }
    let headers = vec![basic_auth_header(&config.streamable_username, &config.streamable_password)];
    let upload_url = url::combine(host, "upload");
    if !send_file(job, &mut result, &upload_url, &headers, "file", file_name, data, Vec::new()) {
        return result;
    }

    let shortcode = serde_json::from_str::<Value>(&result.response)
        .ok()
        .and_then(|v| json_str_ci(&v, &["shortcode", "Shortcode"]).map(str::to_string));
    let Some(shortcode) = shortcode else {
        result.errors.push(tr(s::Streamable_Could_not_create_video).into());
        result.is_success = false;
        return result;
    };

    let meta_job = job.without_progress();
    let started = Instant::now();
    if let Some(progress_fn) = &job.progress {
        progress_fn(Progress { position: 0, length: 100, speed: 0.0, elapsed: Duration::ZERO });
    }

    let status_url = url::combine(&url::combine(host, "videos"), &shortcode);
    while !job.is_cancelled() {
        let Some(resp) = http::request(&meta_job, &mut result.errors, Method::Get, &status_url, &[], Body::None) else {
            result.is_success = false;
            return result;
        };
        if !resp.is_success() {
            result.is_success = false;
            return result;
        }
        let Ok(v) = serde_json::from_str::<Value>(&resp.text) else {
            result.errors.push(tr(s::Streamable_Could_not_create_video).into());
            result.is_success = false;
            return result;
        };
        let status = v.get("status").and_then(Value::as_i64).unwrap_or(0);
        if status > 2 {
            let msg = json_str_ci(&v, &["message"]).unwrap_or_else(|| tr(s::Common_Unknown_error));
            result.errors.push(msg.to_string());
            result.is_success = false;
            return result;
        }
        if status == 2 {
            if let Some(progress_fn) = &job.progress {
                progress_fn(Progress { position: 100, length: 100, speed: 0.0, elapsed: started.elapsed() });
            }
            result.is_success = true;
            let direct = v
                .get("files")
                .and_then(|f| f.get("mp4"))
                .and_then(|m| json_str_ci(m, &["url"]));
            let chosen = if config.streamable_use_direct_url {
                direct.or_else(|| json_str_ci(&v, &["url"]))
            } else {
                json_str_ci(&v, &["url"])
            };
            if let Some(link) = chosen {
                result.url = force_https_prefix(link);
            }
            return result;
        }
        if let Some(progress_fn) = &job.progress {
            let pct = v.get("percent").and_then(Value::as_u64).unwrap_or(0).min(100);
            progress_fn(Progress { position: pct, length: 100, speed: 0.0, elapsed: started.elapsed() });
        }
        if !sleep_cancellable(job, poll_interval) {
            result.is_success = false;
            return result;
        }
    }
    result.is_success = false;
    result
}

fn force_https_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url::fix_prefix(trimmed)
    }
}

// ---- s-ul (`Sul.cs`) ----

pub fn sul(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    sul_at(job, &config.sul_api_key, data, file_name, SUL_HOST)
}

pub fn sul_at(job: &Job, api_key: &str, data: UploadData, file_name: &str, host: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if api_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Sul")));
        return result;
    }
    let args = vec![
        ("wizard".to_string(), "true".to_string()),
        ("key".to_string(), api_key.to_string()),
        ("client".to_string(), "sharex-native".to_string()),
    ];
    let upload_url = url::combine(host, "api/v1/upload");
    if !send_file(job, &mut result, &upload_url, &[], "file", file_name, data, args) {
        return result;
    }
    let parsed = serde_json::from_str::<Value>(&result.response).ok();
    let protocol = parsed.as_ref().and_then(|v| json_str_ci(v, &["protocol"])).unwrap_or("");
    let domain = parsed.as_ref().and_then(|v| json_str_ci(v, &["domain"])).unwrap_or("");
    let file = parsed.as_ref().and_then(|v| json_str_ci(v, &["filename"])).unwrap_or("");
    let extension = parsed.as_ref().and_then(|v| json_str_ci(v, &["extension"])).unwrap_or("");
    let error = parsed.as_ref().and_then(|v| json_str_ci(v, &["error"])).unwrap_or("");

    if !error.is_empty() || protocol.is_empty() {
        if error.is_empty() {
            result.errors.push(tr(s::Sul_Generic_error_contact_support).into());
        } else {
            result.errors.push(error.to_string());
        }
        result.is_success = false;
    } else {
        result.url = format!("{protocol}{domain}/{file}{extension}");
        result.deletion_url = url::combine(host, &format!("delete.php?key={api_key}&file={file}"));
    }
    result
}

// ---- LobFile / Lithiio (`LobFile.cs`) ----

pub fn lobfile(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    lobfile_at(job, &config.lithiio_settings.user_api_key, data, file_name, LOBFILE_API_URL)
}

pub fn lobfile_at(job: &Job, api_key: &str, data: UploadData, file_name: &str, api_base: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if api_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Lithiio")));
        return result;
    }
    let args = vec![("api_key".to_string(), api_key.to_string())];
    let upload_url = url::combine(api_base, "upload");
    if !send_file(job, &mut result, &upload_url, &[], "file", file_name, data, args) {
        return result;
    }
    if let Ok(v) = serde_json::from_str::<Value>(&result.response) {
        if json_bool_ci(&v, &["success", "Success"]).unwrap_or(false) {
            if let Some(u) = json_str_ci(&v, &["url", "URL"]) {
                result.url = u.to_string();
            }
        } else {
            let err = json_str_ci(&v, &["error", "Error"]).unwrap_or_else(|| tr(s::Common_Unknown_error));
            result.errors.push(err.to_string());
            result.is_success = false;
        }
    }
    result
}

/// Fetches a LobFile API key from email & password (`LobFile.FetchAPIKeyAsync`).
pub fn lobfile_fetch_api_key_at(job: &Job, email: &str, password: &str, api_base: &str) -> Result<String, String> {
    let args = vec![
        ("email".to_string(), email.to_string()),
        ("password".to_string(), password.to_string()),
    ];
    let mut errors = Vec::new();
    let resp = http::request(&job.without_progress(), &mut errors, Method::Post, &url::combine(api_base, "fetch-api-key"), &[], Body::Multipart(Multipart::new(args)))
        .ok_or_else(|| errors.join("\n"))?;
    let v: Value = serde_json::from_str(&resp.text).map_err(|e| e.to_string())?;
    if json_bool_ci(&v, &["success", "Success"]).unwrap_or(false) {
        json_str_ci(&v, &["api_key", "API_Key"])
            .filter(|k| !crate::legacy_secrets::is_protected(k))
            .map(str::to_string)
            .ok_or_else(|| tr(s::Common_Unknown_error).to_string())
    } else {
        Err(json_str_ci(&v, &["error", "Error"]).unwrap_or_else(|| tr(s::Common_Unknown_error)).to_string())
    }
}

// ---- transfer.sh (`Transfersh.cs`) ----

pub fn transfersh(job: &Job, data: UploadData, file_name: &str) -> UploadResult {
    transfersh_at(job, data, file_name, TRANSFERSH_URL)
}

pub fn transfersh_at(job: &Job, data: UploadData, file_name: &str, upload_url: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if send_file(job, &mut result, upload_url, &[], "file", file_name, data, Vec::new()) {
        result.url = result.response.trim().to_string();
    }
    result
}

// ---- Plik (`Plik.cs`, `PlikSettings.cs`) ----

pub fn plik(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    plik_at(job, &config.plik_settings, data, file_name)
}

/// Converts Plik's `(ttl_unit, ttl)` pair to seconds (`Plik.GetMultiplyIndex` + `* 60`).
/// `ttl_unit`: `0` = days, `1` = hours, `2` = minutes, `3` = never (`-1`).
pub fn plik_ttl_seconds(ttl_unit: i32, ttl: f64) -> i64 {
    let factor = match ttl_unit {
        0 => 60.0 * 24.0,
        1 => 60.0,
        2 => 1.0,
        3 => return -1,
        _ => 1.0,
    };
    (factor * ttl * 60.0).round() as i64
}

pub fn plik_at(job: &Job, settings: &PlikSettings, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let base_url = settings.url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        result.errors.push(tr(s::Plik_Host_is_empty).into());
        return result;
    }
    if settings.api_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Plik")));
        return result;
    }

    let mut headers = vec![("X-PlikToken".to_string(), settings.api_key.clone())];
    let mut meta_req = json!({
        "ttl": plik_ttl_seconds(settings.ttl_unit, settings.ttl),
        "removable": settings.removable,
        "oneShot": settings.one_shot,
        "files": {
            "0": {
                "fileName": file_name,
                "fileType": http::mime_type(file_name),
                "fileSize": data.len(),
            }
        }
    });
    if settings.has_comment {
        meta_req["comments"] = Value::String(settings.comment.clone());
    }
    if settings.is_secured {
        meta_req["login"] = Value::String(settings.login.clone());
        meta_req["password"] = Value::String(settings.password.clone());
    }

    let meta_job = job.without_progress();
    let Some(meta_resp) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Post,
        &format!("{base_url}/upload"),
        &headers,
        Body::json(meta_req.to_string()),
    ) else {
        return result;
    };
    if !meta_resp.is_success() {
        return result;
    }
    let Ok(meta) = serde_json::from_str::<Value>(&meta_resp.text) else {
        result.errors.push(tr(s::Common_Unknown_error).into());
        return result;
    };
    let Some(upload_id) = json_str_ci(&meta, &["id"]).map(str::to_string) else {
        result.errors.push(tr(s::Common_Unknown_error).into());
        return result;
    };
    let upload_token = json_str_ci(&meta, &["uploadToken"]).unwrap_or("");
    if !upload_token.is_empty() {
        headers.push(("x-uploadtoken".to_string(), upload_token.to_string()));
    }
    let first_file = meta
        .get("files")
        .and_then(Value::as_object)
        .and_then(|m| m.values().next());
    let Some(file_id) = first_file.and_then(|f| json_str_ci(f, &["id"])).map(str::to_string) else {
        result.errors.push(tr(s::Common_Unknown_error).into());
        return result;
    };
    let act_file_name = first_file
        .and_then(|f| json_str_ci(f, &["fileName"]))
        .unwrap_or(file_name)
        .to_string();

    // The name as the server registered it, encoded: a `#` or `?` in it would otherwise end the path.
    let file_url = format!("{base_url}/file/{upload_id}/{file_id}/{}", url::url_encode(&act_file_name, false));
    if !send_file(job, &mut result, &file_url, &headers, "file", file_name, data, Vec::new()) {
        return result;
    }
    result.url = file_url;
    result
}

// ---- Pushbullet file uploader (`Pushbullet.cs`) ----

pub fn pushbullet(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    pushbullet_at(job, &config.pushbullet_settings, data, file_name, PUSHBULLET_API_URL, PUSHBULLET_WWW_PUSHES_URL)
}

pub fn pushbullet_at(
    job: &Job,
    settings: &PushbulletSettings,
    data: UploadData,
    file_name: &str,
    api_base: &str,
    www_pushes_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    if settings.user_api_key.is_empty() {
        result.errors.push(tr(s::Common_API_key_is_missing).into());
        return result;
    }
    let Some(device) = settings.current_device() else {
        result.errors.push(tr(s::Pushbullet_No_device_selected).into());
        return result;
    };
    let device_key = device.key.as_deref().unwrap_or("");
    if device_key.is_empty() {
        result.errors.push(tr(s::Pushbullet_Device_key_is_missing).into());
        return result;
    }

    let headers = vec![basic_auth_header(&settings.user_api_key, "")];
    let meta_job = job.without_progress();

    // Step 1: /upload-request
    let req_args = vec![("file_name".to_string(), file_name.to_string())];
    let Some(req_resp) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Post,
        &url::combine(api_base, "upload-request"),
        &headers,
        Body::Multipart(Multipart::new(req_args)),
    ) else {
        return result;
    };
    if !req_resp.is_success() {
        return result;
    }
    let Ok(file_info) = serde_json::from_str::<Value>(&req_resp.text) else {
        result.errors.push(tr(s::Common_Unknown_error).into());
        return result;
    };
    let Some(upload_url) = json_str_ci(&file_info, &["upload_url"]).map(str::to_string) else {
        result.errors.push(tr(s::Common_Unknown_error).into());
        return result;
    };
    let file_url = json_str_ci(&file_info, &["file_url"]).unwrap_or("").to_string();
    let file_type = json_str_ci(&file_info, &["file_type"]).unwrap_or("").to_string();

    let mut s3_args = Vec::new();
    if let Some(d) = file_info.get("data").and_then(Value::as_object) {
        for key in ["awsaccesskeyid", "acl", "key", "signature", "policy", "content-type"] {
            if let Some(val) = d.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()) {
                s3_args.push((key.to_string(), val.to_string()));
            }
        }
    }

    // Step 2: upload file bytes to pre-signed upload_url
    if !send_file(job, &mut result, &upload_url, &[], "file", file_name, data, s3_args) {
        return result;
    }

    // Step 3: /pushes
    let push_args = vec![
        ("file_name".to_string(), file_name.to_string()),
        ("device_iden".to_string(), device_key.to_string()),
        ("type".to_string(), "file".to_string()),
        ("file_url".to_string(), file_url),
        ("body".to_string(), "Sent via ShareX".to_string()),
        ("file_type".to_string(), file_type),
    ];
    let Some(push_resp) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Post,
        &url::combine(api_base, "pushes"),
        &headers,
        Body::Multipart(Multipart::new(push_args)),
    ) else {
        result.is_success = false;
        return result;
    };
    if !push_resp.is_success() {
        result.is_success = false;
        return result;
    }
    if let Ok(push) = serde_json::from_str::<Value>(&push_resp.text)
        && let Some(iden) = json_str_ci(&push, &["iden"])
    {
        result.url = format!("{www_pushes_url}?push_iden={iden}");
    }
    result
}

/// Fetches Pushbullet devices with non-empty nicknames (`Pushbullet.GetDeviceListAsync`).
pub fn pushbullet_get_devices(job: &Job, user_api_key: &str) -> Result<Vec<PushbulletDevice>, String> {
    pushbullet_get_devices_at(job, user_api_key, PUSHBULLET_API_URL)
}

pub fn pushbullet_get_devices_at(job: &Job, user_api_key: &str, api_base: &str) -> Result<Vec<PushbulletDevice>, String> {
    if user_api_key.is_empty() {
        return Err(tr(s::Common_API_key_is_missing).into());
    }
    let headers = vec![basic_auth_header(user_api_key, "")];
    let mut errors = Vec::new();
    let resp = http::request(&job.without_progress(), &mut errors, Method::Get, &url::combine(api_base, "devices"), &headers, Body::None)
        .ok_or_else(|| errors.join("\n"))?;
    if !resp.is_success() {
        return Err(errors.join("\n"));
    }
    let v: Value = serde_json::from_str(&resp.text).map_err(|e| e.to_string())?;
    let devices = v
        .get("devices")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|d| {
                    let nickname = json_str_ci(d, &["nickname"])?.to_string();
                    let iden = json_str_ci(d, &["iden"]).map(str::to_string);
                    Some(PushbulletDevice { key: iden, name: Some(nickname) })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(devices)
}

// ---- Hostr / Localhostr (`Hostr.cs`) ----

pub fn hostr(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    hostr_at(job, config, data, file_name, HOSTR_UPLOAD_URL)
}

pub fn hostr_at(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str, upload_url: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if config.localhostr_email.is_empty() || config.localhostr_password.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Localhostr")));
        return result;
    }
    let headers = vec![basic_auth_header(&config.localhostr_email, &config.localhostr_password)];
    if !send_file(job, &mut result, upload_url, &headers, "file", file_name, data, Vec::new()) {
        return result;
    }
    if let Ok(v) = serde_json::from_str::<Value>(&result.response) {
        if config.localhostr_direct_url && v.get("direct").is_some_and(Value::is_object) {
            let id = json_str_ci(&v, &["id"]).unwrap_or("");
            let name = json_str_ci(&v, &["name"]).unwrap_or("");
            if !id.is_empty() && !name.is_empty() {
                result.url = format!("http://hostr.co/file/{id}/{name}");
            }
            if let Some(thumb) = v.get("direct").and_then(|d| json_str_ci(d, &["150x"])) {
                result.thumbnail_url = thumb.to_string();
            }
        } else if let Some(href) = json_str_ci(&v, &["href"]) {
            result.url = href.to_string();
        }
    }
    result
}
