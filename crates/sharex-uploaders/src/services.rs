//! The built-in uploaders this port has: Imgur, Pomf, Uguu, Hastebin, the shared folder, the URL shorteners
//! without accounts or with a self-hosted server, and custom uploaders.

use crate::UploadData;
use crate::config::{LocalhostAccount, PushbulletSettings, UploadersConfig};
use crate::custom::{CustomUploaderBody, CustomUploaderDestinationType, Input, Interaction};
use crate::http::{self, Body, Job, Method, Multipart};
use crate::result::UploadResult;
use crate::url;
use serde_json::Value;
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};
use std::path::Path;
use std::sync::Arc;

fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Whether a flag is set: `true`, or the `"true"` or `1` that some servers write, which Json.NET takes for a `bool`.
fn is_true(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => s.trim().eq_ignore_ascii_case("true"),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => false,
    }
}

/// An integer, also as text (`"100"`).
fn integer(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// A non-empty string field of a JSON object.
pub(crate) fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub fn imgur(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    crate::imgur::upload(job, config, data, file_name)
}

/// A Pomf-compatible host (`Pomf`).
pub fn pomf(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(upload_url) = config.pomf_uploader.upload_url.clone().filter(|u| !u.is_empty()) else {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Pomf")));
        return result;
    };
    if send_file(job, &mut result, &upload_url, &[], "files[]", file_name, data, Vec::new())
        && let Some(response) = json(&result.response)
    {
        let success = response.get("success").is_some_and(is_true);
        if let Some(url) = response.get("files").and_then(|f| f.get(0)).and_then(|f| str_at(f, "url")).filter(|_| success) {
            let result_url = config.pomf_uploader.result_url.clone().unwrap_or_default();
            result.url = if !url::has_prefix(url) && !result_url.is_empty() { url::combine(&url::fix_prefix(&result_url), url) } else { url.to_string() };
        }
    }
    result
}

pub fn uguu(job: &Job, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if send_file(job, &mut result, "https://uguu.se/upload.php?output=text", &[], "files[]", file_name, data, Vec::new()) {
        result.url = result.response.trim().to_string();
    }
    result
}

use crate::crypto::{unix_now_secs, utc_parts};
use crate::file_hosts::send_file;
use crate::http::basic_auth_header;

/// Uploads to ownCloud / Nextcloud over WebDAV and optionally creates an OCS v1 public share link (`OwnCloud`).
pub fn owncloud(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if config.own_cloud_host.is_empty() {
        result.errors.push(tr(s::OwnCloud_Host_is_empty).into());
        return result;
    }
    if config.own_cloud_username.is_empty() || config.own_cloud_password.is_empty() {
        result.errors.push(tr(s::OwnCloud_Credentials_are_empty).into());
        return result;
    }
    let dir = if config.own_cloud_path.is_empty() { "/" } else { config.own_cloud_path.as_str() };
    let path = url::combine(dir, file_name);
    // The folder's other characters are escaped as the request is sent; these two would end the path.
    let encoded_dir = dir.replace('#', "%23").replace('?', "%3F");
    let encoded_path = url::combine(&encoded_dir, &url::url_encode(file_name, false));
    let upload_url = url::fix_prefix(&url::combine(&url::combine(&config.own_cloud_host, "remote.php/webdav"), &encoded_path));
    let headers = vec![basic_auth_header(&config.own_cloud_username, &config.own_cloud_password), ("OCS-APIREQUEST".into(), "true".into())];
    let body = Body::Stream { data, content_type: Some(http::mime_type(file_name)) };
    let Some(r) = http::request(job, &mut result.errors, Method::Put, &upload_url, &headers, body) else {
        return result;
    };
    result.is_success = result.record_response(r);
    if !result.is_success {
        return result;
    }
    if !config.own_cloud_create_share {
        result.is_url_expected = false;
        return result;
    }

    let mut args = vec![
        ("path".to_string(), path.clone()),
        ("shareType".to_string(), "3".to_string()),
        ("permissions".to_string(), "1".to_string()),
    ];
    if config.own_cloud_auto_expire {
        if config.own_cloud_expiry_time == 0 {
            result.errors.push(tr(s::OwnCloud_Auto_expire_time_is_invalid).into());
            result.is_success = false;
            return result;
        }
        let Some(expire_secs) = unix_now_secs().checked_add((config.own_cloud_expiry_time as i64).saturating_mul(86_400)) else {
            result.errors.push(tr(s::OwnCloud_Auto_expire_time_is_invalid).into());
            result.is_success = false;
            return result;
        };
        let (year, month, day, ..) = utc_parts(expire_secs);
        args.push(("expireDate".to_string(), format!("{year}-{month}-{day}")));
    }
    let share_url = url::fix_prefix(&url::combine(&config.own_cloud_host, "ocs/v1.php/apps/files_sharing/api/v1/shares?format=json"));
    let share_job = job.without_progress();
    let Some(sr) = http::request(&share_job, &mut result.errors, Method::Post, &share_url, &headers, Body::Multipart(Multipart::new(args))) else {
        result.is_success = false;
        return result;
    };
    if let Some(v) = json(&sr.text) {
        let ocs = v.get("ocs");
        let meta = ocs.and_then(|o| o.get("meta"));
        let statuscode = meta.and_then(|m| m.get("statuscode")).and_then(integer).unwrap_or(0);
        if statuscode == 100 {
            if let Some(mut link) = ocs.and_then(|o| o.get("data")).and_then(|d| str_at(d, "url")).map(str::to_string) {
                if config.own_cloud_use_preview_links && sharex_core::files::is_image_file(Path::new(&path)) {
                    link.push_str("/preview");
                } else if config.own_cloud_direct_link {
                    link.push_str(if config.own_cloud_81_compatibility { "/download" } else { "&download" });
                    if config.own_cloud_append_file_name_to_url {
                        link = url::combine(&link, &url::url_encode(file_name, false));
                    }
                }
                result.url = link;
            }
        } else if let Some(meta) = meta {
            let status = str_at(meta, "status").unwrap_or_default();
            let message = str_at(meta, "message").unwrap_or_default();
            result.errors.push(
                tr(s::OwnCloud_Error_details)
                    .replace("{0}", status)
                    .replace("{1}", &statuscode.to_string())
                    .replace("{2}", message),
            );
            result.is_success = false;
        }
    }
    result
}

/// Uploads to Seafile via `/repos/{id}/upload-link/` and optionally creates a shareable link (`Seafile`).
pub fn seafile(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if config.seafile_api_url.is_empty() {
        result.errors.push(tr(s::Seafile_API_URL_is_empty).into());
        return result;
    }
    if config.seafile_auth_token.is_empty() {
        result.errors.push(tr(s::Seafile_Authentication_token_is_empty).into());
        return result;
    }
    if config.seafile_repo_id.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Seafile")));
        return result;
    }
    let path = if config.seafile_path.is_empty() {
        "/".to_string()
    } else if config.seafile_path.ends_with('/') {
        config.seafile_path.clone()
    } else {
        format!("{}/", config.seafile_path)
    };
    let api_base = url::fix_prefix(&config.seafile_api_url);
    let headers = vec![("Authorization".to_string(), format!("Token {}", config.seafile_auth_token))];
    let link_url = url::combine(&api_base, &format!("repos/{}/upload-link/?format=json", config.seafile_repo_id));
    let meta_job = job.without_progress();
    let Some(link_resp) = http::request(&meta_job, &mut result.errors, Method::Get, &link_url, &headers, Body::None) else {
        return result;
    };
    if !link_resp.is_success() {
        return result;
    }
    let upload_url = link_resp.text.trim().trim_matches('"').to_string();
    if upload_url.is_empty() {
        return result;
    }

    let args = vec![("filename".to_string(), file_name.to_string()), ("parent_dir".to_string(), path.clone())];
    if !send_file(job, &mut result, &upload_url, &headers, "file", file_name, data, args) {
        return result;
    }
    if !config.seafile_create_shareable_url || config.seafile_is_library_encrypted {
        result.is_url_expected = false;
        return result;
    }

    let share_endpoint = url::combine(&api_base, &format!("repos/{}/file/shared-link/", config.seafile_repo_id));
    let mut share_args = vec![("p".to_string(), format!("{path}{file_name}")), ("share_type".to_string(), "download".to_string())];
    if !config.seafile_share_password.is_empty() {
        share_args.push(("password".to_string(), config.seafile_share_password.clone()));
    }
    if config.seafile_share_days_to_expire > 0 {
        share_args.push(("expire".to_string(), config.seafile_share_days_to_expire.to_string()));
    }
    let Some(sr) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Put,
        &share_endpoint,
        &headers,
        Body::form(&share_args),
    ) else {
        result.is_success = false;
        return result;
    };
    if let Some(location) = sr.header("Location") {
        let mut share_link = location.to_string();
        if config.seafile_create_shareable_url_raw {
            share_link = url::with_query(&share_link, &[("raw".into(), "1".into())]);
        }
        result.url = share_link;
    }
    result
}

/// Normalizes an Immich server URL to its asset upload endpoint (`Immich.GetUploadURL`).
pub fn immich_upload_url(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with("/api/assets") {
        trimmed.to_string()
    } else if lower.ends_with("/api") {
        url::combine(trimmed, "assets")
    } else {
        url::combine(trimmed, "api/assets")
    }
}

/// Normalizes an Immich server URL to its web root (`Immich.GetWebURL`).
pub fn immich_web_url(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with("/api/assets") {
        trimmed[..trimmed.len() - 11].to_string()
    } else if lower.ends_with("/api") {
        trimmed[..trimmed.len() - 4].to_string()
    } else {
        trimmed.to_string()
    }
}

/// Uploads to Immich via `/api/assets` and optionally creates a shared link via `/api/shared-links` (`Immich`).
pub fn immich(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let url_ok = {
        let lower = config.immich_url.trim().to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    };
    if !url_ok || config.immich_api_key.trim().is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Immich")));
        return result;
    }
    let (y, mo, d, h, mi, sec, _) = utc_parts(unix_now_secs());
    let timestamp = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{sec:02}Z");
    let device_asset_id = format!("ShareX-{:016x}{:016x}", fastrand::u64(..), fastrand::u64(..));
    let args = vec![
        ("deviceAssetId".to_string(), device_asset_id),
        ("deviceId".to_string(), "ShareX".to_string()),
        ("fileCreatedAt".to_string(), timestamp.clone()),
        ("fileModifiedAt".to_string(), timestamp),
        ("isFavorite".to_string(), "false".to_string()),
        ("filename".to_string(), file_name.to_string()),
    ];
    let headers = vec![("Accept".to_string(), "application/json".to_string()), ("x-api-key".to_string(), config.immich_api_key.clone())];
    let upload_url = immich_upload_url(&config.immich_url);
    if !send_file(job, &mut result, &upload_url, &headers, "assetData", file_name, data, args) {
        return result;
    }
    let asset_id = json(&result.response).and_then(|v| str_at(&v, "id").or_else(|| str_at(&v, "Id")).map(str::to_string));
    let Some(asset_id) = asset_id.filter(|id| !id.trim().is_empty()) else {
        result.is_success = false;
        return result;
    };
    let web_url = immich_web_url(&config.immich_url);
    if config.immich_auto_create_shareable_link {
        let share_url = url::combine(&web_url, "api/shared-links");
        let body = serde_json::json!({
            "type": "INDIVIDUAL",
            "assetIds": [asset_id],
            "allowUpload": false,
            "allowDownload": true,
            "showMetadata": config.immich_show_metadata,
        })
        .to_string();
        let share_job = job.without_progress();
        if let Some(sr) = http::request(&share_job, &mut result.errors, Method::Post, &share_url, &headers, Body::json(body)) {
            let key = json(&sr.text).and_then(|v| str_at(&v, "key").or_else(|| str_at(&v, "Key")).map(str::to_string));
            if let Some(key) = key.filter(|k| !k.trim().is_empty()) {
                result.url = url::combine(&web_url, &format!("share/{key}"));
                result.is_success = true;
            } else {
                result.is_success = false;
            }
        } else {
            result.is_success = false;
        }
    } else {
        result.url = url::combine(&web_url, &format!("photos/{asset_id}"));
    }
    result
}

pub fn hastebin(job: &Job, config: &UploadersConfig, text: &str, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if text.is_empty() {
        return result;
    }
    let domain = if config.hastebin_custom_domain.is_empty() { "https://hastebin.com".to_string() } else { config.hastebin_custom_domain.clone() };
    let response = http::request(job, &mut result.errors, Method::Post, &url::combine(&domain, "documents"), &[], Body::Bytes(text.as_bytes().to_vec(), None));
    let Some(response) = response.filter(|r| r.is_success()) else { return result };
    result.set_response(&response);
    result.is_success = true;
    if let Some(key) = json(&response.text).as_ref().and_then(|v| str_at(v, "key").map(str::to_string)) {
        let mut url = url::combine(&domain, &key);
        let mut syntax = config.hastebin_syntax_highlighting.clone();
        if config.hastebin_use_file_extension {
            let ext = sharex_core::files::file_name_extension(file_name);
            if !ext.is_empty() && !ext.eq_ignore_ascii_case("txt") {
                syntax = ext.to_lowercase();
            }
        }
        if !syntax.is_empty() {
            url.push('.');
            url.push_str(&syntax);
        }
        result.url = url;
    }
    result
}

/// Expands `%ProgramFiles%`-style variables and `~` (`FileHelpers.ExpandFolderVariables`).
fn expand_folder(path: &str) -> String {
    sharex_core::paths::expand_folder_variables(path)
}

/// A folder as what follows `file://` in its URL, as `new Uri(folder).AbsoluteUri` has it: `/C:/Shots`, `/home/me`, and
/// `server/share` for a network share.
fn local_file_path(folder: &str) -> String {
    let folder = folder.replace('\\', "/");
    if let Some(share) = folder.strip_prefix("//") {
        return url::url_encode(share, true);
    }
    let path = format!("/{}", folder.trim_start_matches('/'));
    let encoded = url::url_encode(&path, true);
    if path.as_bytes().get(2) == Some(&b':') { encoded.replacen("%3A", ":", 1) } else { encoded }
}

impl LocalhostAccount {
    fn root(&self) -> &str {
        self.localhost_root.as_deref().unwrap_or("")
    }

    /// The sub folder as it is on disk. C# makes it with the URL parser, which put `a b` into a folder named `a%20b`.
    fn sub_folder(&self) -> String {
        let folder = self.sub_folder_path.as_deref().unwrap_or("").replace("%host", &expand_folder(self.root()));
        NameParser::parse_with(NameParserType::FilePath, &folder)
    }

    fn remote_protocol(&self) -> &'static str {
        match self.other.get("RemoteProtocol").and_then(Value::as_str).unwrap_or("http") {
            "https" => "https://",
            "file" => "file://",
            "ftp" => "ftp://",
            "ftps" => "ftps://",
            "sftp" => "sftp://",
            _ => "http://",
        }
    }

    /// The home path with the account's port after its host, unless it names one. C# puts the port after the whole path.
    fn with_port(&self, home: &str) -> String {
        let (host, rest) = home.split_at(home.find('/').unwrap_or(home.len()));
        // The colons inside the brackets of an IPv6 address are not a port's.
        let named = host.rsplit(']').next().is_some_and(|after| after.contains(':'));
        if named || matches!(self.port, 0 | 80) { home.to_string() } else { format!("{host}:{}{rest}", self.port) }
    }

    /// `GetLocalhostPath`.
    pub fn local_path(&self, file_name: &str) -> Option<std::path::PathBuf> {
        (!self.root().is_empty()).then(|| Path::new(&expand_folder(self.root())).join(self.sub_folder()).join(file_name))
    }

    /// `GetUriPath`.
    pub fn uri(&self, file_name: &str) -> String {
        if self.root().is_empty() {
            return String::new();
        }
        let name = if self.http_home_path_no_extension { Path::new(file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { file_name.to_string() };
        let name = url::url_encode(&name, false);
        let sub = url::url_encode(&self.sub_folder(), true);
        let mut home = self.http_home_path.clone().unwrap_or_default();
        let mut auto_add = self.http_home_path_auto_add_sub_folder_path;
        if let Some(h) = home.strip_prefix('@') {
            home = h.to_string();
            auto_add = false;
        }
        let home = url::remove_prefix(&home);
        // URL encoded by the parser. C# encodes it again, `%` signs and the port's colon included.
        let home = NameParser::parse_with(NameParserType::Url, &home.replace("%host", &expand_folder(self.root())));
        let (mut path, protocol) = if home.is_empty() {
            (local_file_path(&expand_folder(self.root())), "file://")
        } else {
            (self.with_port(&home), self.remote_protocol())
        };
        if auto_add {
            path = url::combine(&path, &sub);
        }
        path = url::combine(&path, &name);
        if !path.starts_with(protocol) {
            path = format!("{protocol}{path}");
        }
        path
    }
}

/// `TransferData`: copies `reader` to `writer`, reporting the progress. `false` when the job was cancelled.
fn copy_reporting(job: &Job, length: u64, reader: &mut impl std::io::Read, writer: &mut impl std::io::Write) -> std::io::Result<bool> {
    let mut progress = http::ProgressManager::new(length, std::time::Instant::now());
    let mut buffer = vec![0u8; http::buffer_size()];
    loop {
        if job.is_cancelled() {
            return Ok(false);
        }
        match reader.read(&mut buffer)? {
            0 => return Ok(true),
            read => {
                writer.write_all(&buffer[..read])?;
                progress.report(job, read as u64);
            }
        }
    }
}

/// Copies the file to a shared folder (`SharedFolderUploader`).
pub fn shared_folder(job: &Job, account: Option<&LocalhostAccount>, data: &UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(account) = account else {
        result.errors.push(tr(s::SharedFolder_No_account).into());
        return result;
    };
    let Some(path) = account.local_path(file_name) else {
        result.errors.push(tr(s::SharedFolder_No_localhost_root).into());
        return result;
    };
    if job.is_cancelled() {
        return result;
    }
    let written = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
        // The file is in the shared folder already: writing it onto itself would empty it.
        if data.is_file_at(&path) {
            return Ok(true);
        }
        let mut reader = data.reader()?;
        let mut file = std::fs::File::create(&path)?;
        let copied = copy_reporting(job, data.len(), &mut reader, &mut file);
        if !matches!(copied, Ok(true)) {
            // Part of the file is no use to anyone.
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
        copied
    });
    match written {
        Ok(false) => {}
        Ok(true) => {
            result.url = account.uri(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            result.is_success = true;
            result.response = path.to_string_lossy().into_owned();
        }
        Err(e) => result.errors.push(format!("{}: {e}", path.display())),
    }
    result
}

/// The URL shorteners (`UrlShortenerType`).
pub fn shorten(job: &Job, config: &UploadersConfig, kind: &str, long_url: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    let mut result = UploadResult { url: long_url.to_string(), ..Default::default() };
    if long_url.is_empty() {
        return result;
    }
    let get = |result: &mut UploadResult, url: &str, args: Vec<(String, String)>| -> Option<String> {
        let r = http::request(job, &mut result.errors, Method::Get, &url::with_query(url, &args), &[], Body::None)?;
        result.set_response(&r);
        r.is_success().then_some(r.text)
    };
    let a = |k: &str, v: &str| (k.to_string(), v.to_string());
    match kind {
        "BITLY" => return crate::shorteners::bitly_shorten(job, config, long_url),
        "FirebaseDynamicLinks" => return crate::shorteners::firebase_shorten(job, config, long_url),
        "ISGD" | "VGD" => {
            let api = if kind == "ISGD" { "http://is.gd/create.php" } else { "http://v.gd/create.php" };
            if let Some(text) = get(&mut result, api, vec![a("format", "simple"), a("url", long_url)])
                && !text.to_lowercase().starts_with("error:")
            {
                result.shortened_url = text.trim().to_string();
            }
        }
        "TINYURL" => {
            if let Some(text) = get(&mut result, "http://tinyurl.com/api-create.php", vec![a("url", long_url)]) {
                result.shortened_url = text.trim().to_string();
            }
        }
        "TURL" => {
            if let Some(text) = get(&mut result, "http://turl.ca/api.php", vec![a("url", long_url)]) {
                if let Some(code) = text.strip_prefix("SUCCESS:") {
                    result.shortened_url = format!("http://turl.ca/{code}");
                } else if let Some(e) = text.strip_prefix("ERROR:") {
                    result.errors.push(e.to_string());
                }
            }
        }
        "VURL" => {
            if let Some(text) = get(&mut result, "http://vurl.com/api.php", vec![a("url", long_url)])
                && !text.is_empty()
                && text != "Invalid URL"
            {
                result.shortened_url = text;
            }
        }
        "TwoGP" | "QRnet" => {
            let api = if kind == "TwoGP" { "http://2.gp/api/short" } else { "http://qr.net/api/short" };
            if let Some(text) = get(&mut result, api, vec![a("longurl", long_url)])
                && let Some(u) = json(&text).as_ref().and_then(|v| str_at(v, "url").map(str::to_string))
            {
                result.shortened_url = u;
            }
        }
        "YOURLS" => {
            let mut args = Vec::new();
            if !config.yourls_signature.is_empty() {
                args.push(a("signature", &config.yourls_signature));
            } else if !config.yourls_username.is_empty() && !config.yourls_password.is_empty() {
                args.push(a("username", &config.yourls_username));
                args.push(a("password", &config.yourls_password));
            } else {
                result.errors.push(tr(s::Yourls_Credentials_missing).into());
                return result;
            }
            args.extend([a("action", "shorturl"), a("url", long_url), a("format", "simple")]);
            if let Some(r) = http::request(job, &mut result.errors, Method::Post, &config.yourls_api_url, &[], Body::Multipart(Multipart::new(args))) {
                result.set_response(&r);
                if r.is_success() {
                    result.shortened_url = r.text;
                }
            }
        }
        "Polr" => {
            let host = url::fix_prefix(&config.polr_api_hostname);
            let mut args = Vec::new();
            if !config.polr_api_key.is_empty() {
                args.push(a(if config.polr_use_api_v1 { "apikey" } else { "key" }, &config.polr_api_key));
            }
            if config.polr_use_api_v1 {
                args.push(a("action", "shorten"));
            }
            args.push(a("url", long_url));
            if config.polr_is_secret && !config.polr_use_api_v1 {
                args.push(a("is_secret", "true"));
            }
            if let Some(text) = get(&mut result, &host, args).filter(|t| !t.is_empty()) {
                result.shortened_url = text;
            }
        }
        "Kutt" => {
            let k = &config.kutt_settings;
            let host = match k.host.as_deref().filter(|h| !h.is_empty()) {
                Some(h) => url::fix_prefix(h),
                None => "https://kutt.it".to_string(),
            };
            let body = serde_json::json!({ "target": long_url, "password": k.password, "customurl": null, "reuse": k.reuse, "domain": k.domain });
            let headers = vec![("X-API-KEY".to_string(), k.api_key.clone().unwrap_or_default())];
            let r = http::request(job, &mut result.errors, Method::Post, &url::combine(&host, "/api/v2/links"), &headers, Body::json(body.to_string()));
            if let Some(r) = r.filter(|r| r.is_success()) {
                result.set_response(&r);
                if let Some(link) = json(&r.text).as_ref().and_then(|v| str_at(v, "link").map(str::to_string)) {
                    result.shortened_url = link;
                }
            }
        }
        "ZeroWidthShortener" => {
            let api = if config.zero_width_shortener_url.is_empty() { "https://api.zws.im".to_string() } else { config.zero_width_shortener_url.clone() };
            let headers: Vec<(String, String)> =
                if config.zero_width_shortener_token.is_empty() { Vec::new() } else { vec![("Authorization".into(), format!("Bearer {}", config.zero_width_shortener_token))] };
            let body = serde_json::json!({ "url": long_url }).to_string();
            if let Some(r) = http::request(job, &mut result.errors, Method::Post, &api, &headers, Body::json(body)).filter(|r| r.is_success()) {
                result.set_response(&r);
                if let Some(v) = json(&r.text) {
                    result.shortened_url = match str_at(&v, "url").or_else(|| str_at(&v, "URL")) {
                        Some(u) => u.to_string(),
                        None => url::combine("https://zws.im", str_at(&v, "short").or_else(|| str_at(&v, "Short")).unwrap_or_default()),
                    };
                }
            }
        }
        "CustomURLShortener" => return custom(job, config, CustomUploaderDestinationType::URLShortener, config.custom_url_shortener_selected, None, "", long_url, interaction),
        other => result.errors.push(tr(s::URLShortener_Not_available).replace("{0}", other)),
    }
    result
}

/// Formats the browser URL for a `SimpleURLSharingService` (`ShareX.UploadersLib/SharingServices`).
/// Returns `None` for services that are not browser-redirect sharers (`Email`, `Pushbullet`, `CustomURLSharingService`).
pub fn simple_share_url(kind: &str, target_url: &str) -> Option<String> {
    let encoded = url::url_encode(target_url, false);
    let formatted = match kind {
        "Facebook" => format!("https://www.facebook.com/sharer/sharer.php?u={encoded}"),
        "Reddit" => format!("http://www.reddit.com/submit?url={encoded}"),
        "Pinterest" => format!("http://pinterest.com/pin/create/button/?url={encoded}&media={encoded}"),
        "Tumblr" => format!("https://www.tumblr.com/share?v=3&u={encoded}"),
        "LinkedIn" => format!("https://www.linkedin.com/shareArticle?url={encoded}"),
        "StumbleUpon" => format!("http://www.stumbleupon.com/submit?url={encoded}"),
        "Delicious" => format!("https://delicious.com/save?v=5&url={encoded}"),
        "VK" => format!("http://vk.com/share.php?url={encoded}"),
        "GoogleImageSearch" => format!("https://lens.google.com/uploadbyurl?url={encoded}"),
        "BingVisualSearch" => format!("https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:{encoded}"),
        _ => return None,
    };
    Some(formatted)
}

/// `Pushbullet.PushLinkAsync(url, "ShareX: URL share")`: pushes a link via Pushbullet's REST API.
pub fn pushbullet_push_link(job: &Job, settings: &PushbulletSettings, api_url: &str, target_url: &str) -> UploadResult {
    let mut result = UploadResult { url: target_url.to_string(), is_url_expected: false, ..Default::default() };
    let device_key = settings.current_device().and_then(|d| d.key.as_deref()).unwrap_or("");
    if settings.user_api_key.is_empty() || device_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::URL_SHARING_SERVICES.describe("Pushbullet")));
        return result;
    }
    let headers = vec![basic_auth_header(&settings.user_api_key, "")];
    let args = vec![
        ("device_iden".to_string(), device_key.to_string()),
        ("type".to_string(), "link".to_string()),
        ("title".to_string(), "ShareX: URL share".to_string()),
        ("url".to_string(), target_url.to_string()),
        ("body".to_string(), target_url.to_string()),
    ];
    if let Some(r) = http::request(job, &mut result.errors, Method::Post, api_url, &headers, Body::Multipart(Multipart::new(args))) {
        result.is_success = result.record_response(r);
    }
    result
}

/// Shares `target_url` with a `URLSharingServices` destination (`ShareX.UploadersLib/SharingServices`).
pub fn share_url(job: &Job, config: &UploadersConfig, kind: &str, target_url: &str, interaction: &Arc<dyn Interaction>) -> UploadResult {
    let mut result = UploadResult { url: target_url.to_string(), is_url_expected: false, ..Default::default() };
    if target_url.is_empty() {
        return result;
    }
    if let Some(share_link) = simple_share_url(kind, target_url) {
        sharex_core::shell::open_url(&share_link);
        result.is_success = true;
        return result;
    }
    match kind {
        "CustomURLSharingService" => {
            custom(job, config, CustomUploaderDestinationType::URLSharingService, config.custom_url_sharing_service_selected, None, "", target_url, interaction)
        }
        "Pushbullet" => pushbullet_push_link(job, &config.pushbullet_settings, "https://api.pushbullet.com/v2/pushes", target_url),
        "Email" => crate::email::share_url(job, config, target_url, interaction),
        other => {
            let name = sharex_core::destinations::URL_SHARING_SERVICES.describe(other);
            result.errors.push(tr(s::URLSharingService_Not_available).replace("{0}", name));
            result
        }
    }
}

/// Uploads with the selected custom uploader of a kind (`CustomImageUploader`, `CustomFileUploader`, ...).
#[allow(clippy::too_many_arguments)]
pub fn custom(
    job: &Job,
    config: &UploadersConfig,
    kind: CustomUploaderDestinationType,
    selected: i32,
    data: Option<UploadData>,
    file_name: &str,
    input: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    let mut result = UploadResult::default();
    if kind == CustomUploaderDestinationType::URLSharingService {
        result.is_url_expected = false;
    }
    let Some(item) = config.custom_uploader(selected) else {
        let name = match kind {
            k if k == CustomUploaderDestinationType::ImageUploader => sharex_core::destinations::IMAGE_DESTINATIONS.describe("CustomImageUploader"),
            k if k == CustomUploaderDestinationType::TextUploader => sharex_core::destinations::TEXT_DESTINATIONS.describe("CustomTextUploader"),
            k if k == CustomUploaderDestinationType::URLShortener => sharex_core::destinations::URL_SHORTENERS.describe("CustomURLShortener"),
            k if k == CustomUploaderDestinationType::URLSharingService => sharex_core::destinations::URL_SHARING_SERVICES.describe("CustomURLSharingService"),
            _ => sharex_core::destinations::FILE_DESTINATIONS.describe("CustomFileUploader"),
        };
        result.errors.push(invalid_config(name));
        return result;
    };
    let shortener = kind == CustomUploaderDestinationType::URLShortener || kind == CustomUploaderDestinationType::URLSharingService;
    if shortener {
        result.url = input.to_string();
    }
    // `CustomImageUploader` and `CustomFileUploader`: only these bodies hold a file.
    let file = kind == CustomUploaderDestinationType::ImageUploader || kind == CustomUploaderDestinationType::FileUploader;
    if file && !matches!(item.body, crate::custom::CustomUploaderBody::MultipartFormData | crate::custom::CustomUploaderBody::Binary) {
        result.errors.push(tr(s::CustomUploader_Unsupported_request_format).replace("{0}", item.body.name()));
        return result;
    }
    let input = Input { file_name, input };
    // `CustomTextUploader`: a form data body with no file form name sends the arguments alone, and the text goes where
    // `{input}` is. The image and file uploaders ask for the file form name.
    let arguments_only = kind == CustomUploaderDestinationType::TextUploader && item.body == CustomUploaderBody::MultipartFormData && item.file_form_name.is_empty();
    // A text goes out as UTF-8, whatever the encoding of the file it came from.
    let data = match kind {
        _ if arguments_only => None,
        k if k == CustomUploaderDestinationType::TextUploader => Some(UploadData::from(input.input.as_bytes().to_vec())),
        _ => data,
    };
    if let Some(response) = item.send(job, &input, data, interaction, &mut result) {
        item.parse_response(&mut result, &response, &input, kind == CustomUploaderDestinationType::URLShortener, interaction);
    }
    result
}

/// `GetInvalidConfigResult`.
pub fn invalid_config(service: &str) -> String {
    tr(sharex_l10n::main::WorkerTask_GetInvalidConfigResult__0__configuration_is_invalid_or_missing__Please_check__Destination_settings__window_to_configure_it_)
        .replace("{0}", service)
}

/// `UploaderErrors_Service_login_is_required` for `service`.
pub(crate) fn login_required(service: &str) -> String {
    tr(s::UploaderErrors_Service_login_is_required).replace("{0}", service)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_numbers_are_read_as_servers_write_them() {
        use serde_json::json;
        assert!([json!(true), json!("true"), json!("True"), json!(1)].iter().all(is_true));
        assert!(![json!(false), json!("false"), json!(0), json!(null), json!("1"), json!([true])].iter().any(is_true));
        assert_eq!((integer(&json!(100)), integer(&json!("100")), integer(&json!("ok"))), (Some(100), Some(100), None));
    }

    #[test]
    fn a_shared_folders_link_is_encoded_once() {
        let account = |home: &str, sub: &str| LocalhostAccount {
            localhost_root: Some("root".into()),
            http_home_path: Some(home.into()),
            sub_folder_path: Some(sub.into()),
            http_home_path_auto_add_sub_folder_path: true,
            ..Default::default()
        };
        let a = account("cdn.example.com/⇧ up", "my shots/é");
        assert_eq!(a.uri("a b.png"), "http://cdn.example.com/%e2%87%a7%20up/my%20shots/%C3%A9/a%20b.png");
        // The file goes to the folder the link names.
        assert_eq!(a.local_path("a b.png"), Some(Path::new("root").join("my shots/é").join("a b.png")));
        // Typed encoded already, and with a port.
        assert_eq!(account("cdn.example.com:8080/a%20b", "").uri("x.png"), "http://cdn.example.com:8080/a%20b/x.png");
        assert_eq!(account("example.com", "100%25").uri("x.png"), "http://example.com/100%2525/x.png");
        // The account's own port goes to the host, which may name another one, and not into the link of a file.
        let on_port = |home: &str| LocalhostAccount { port: 8080, ..account(home, "") }.uri("x.png");
        assert_eq!(on_port("example.com/shots"), "http://example.com:8080/shots/x.png");
        assert_eq!(on_port("[::1]"), "http://[::1]:8080/x.png");
        assert_eq!(on_port("example.com:81/shots"), "http://example.com:81/shots/x.png");
        assert!(!on_port("").contains("8080"));
    }

    #[test]
    fn a_shared_folder_copy_reports_and_stops() {
        let dir = sharex_test_support::temp_path("shared-folder");
        let account = LocalhostAccount { localhost_root: Some(dir.to_string_lossy().into_owned()), ..Default::default() };
        let data = UploadData::from(vec![7u8; 200_000]);
        let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let seen = last.clone();
        let job = Job { progress: Some(Arc::new(move |p| seen.store(p.position, std::sync::atomic::Ordering::Relaxed))), ..Job::default() };
        let result = shared_folder(&job, Some(&account), &data, "whole.bin");
        assert!(result.is_success, "{:?}", result.errors);
        assert_eq!(last.load(std::sync::atomic::Ordering::Relaxed), 200_000);
        assert_eq!(std::fs::read(account.local_path("whole.bin").unwrap()).unwrap().len(), 200_000);

        // A file that is in the folder already is shared where it is, and keeps its contents.
        let there = UploadData::from_file(account.local_path("whole.bin").unwrap()).unwrap();
        let result = shared_folder(&job, Some(&account), &there, "whole.bin");
        assert!(result.is_success, "{:?}", result.errors);
        assert!(!result.url.is_empty());
        assert_eq!(std::fs::read(account.local_path("whole.bin").unwrap()).unwrap().len(), 200_000);

        // Stopped by the first report: nothing of the file stays.
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = cancel.clone();
        struct Slow(Arc<std::sync::atomic::AtomicBool>);
        impl std::io::Read for Slow {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(buffer.len())
            }
        }
        let job = Job { cancel, ..Job::default() };
        assert!(!copy_reporting(&job, u64::MAX, &mut Slow(stop), &mut std::io::sink()).unwrap());
    }
}
