//! Dropbox API v2 OAuth 2.0 file uploader (`ShareX.UploadersLib/FileUploaders/Dropbox.cs`).

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method, Multipart};
use crate::oauth::OAuth2Info;
use crate::result::UploadResult;
use crate::url;
use serde::Deserialize;
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};

pub const API_BASE: &str = "https://api.dropboxapi.com";
pub const CONTENT_BASE: &str = "https://content.dropboxapi.com";
pub const AUTHORIZE_URL: &str = "https://www.dropbox.com/oauth2/authorize";
pub const DIRECT_SHARE_PREFIX: &str = "https://dl.dropboxusercontent.com/scl/fi/";
pub const MAX_UPLOAD_BYTES: usize = 150_000_000;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DropboxAccountName {
    pub given_name: String,
    pub surname: String,
    pub familiar_name: String,
    pub display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DropboxAccount {
    pub account_id: String,
    pub name: Option<DropboxAccountName>,
    pub email: String,
    pub email_verified: bool,
    pub disabled: bool,
    pub locale: String,
    pub country: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DropboxMetadata {
    #[serde(rename = ".tag")]
    pub tag: String,
    pub name: String,
    pub id: String,
    pub rev: String,
    pub size: u64,
    pub path_lower: String,
    pub path_display: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DropboxLinkMetadata {
    #[serde(rename = ".tag")]
    pub tag: String,
    pub url: String,
    pub name: String,
    pub id: String,
    pub path_lower: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DropboxListSharedLinksResult {
    pub links: Vec<DropboxLinkMetadata>,
    pub has_more: bool,
    pub cursor: String,
}

/// Builds Dropbox's OAuth 2.0 authorization URL (`Dropbox.GetAuthorizationURLAsync`).
pub fn authorization_url(client_id: &str) -> String {
    url::with_query(
        AUTHORIZE_URL,
        &[("response_type".into(), "code".into()), ("client_id".into(), client_id.into())],
    )
}

/// Exchanges a Dropbox authorization `code` for an access token (`Dropbox.GetAccessTokenAsync`).
pub fn exchange_code(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, code: &str) -> bool {
    exchange_code_at(job, errors, info, code, API_BASE)
}

pub fn exchange_code_at(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, code: &str, api_base: &str) -> bool {
    let form = Multipart::new(vec![
        ("client_id".into(), info.client_id.clone()),
        ("client_secret".into(), info.client_secret.clone()),
        ("grant_type".into(), "authorization_code".into()),
        ("code".into(), code.into()),
    ]);
    let endpoint = format!("{}/oauth2/token", api_base.trim_end_matches('/'));
    let Some(resp) = http::request(job, errors, Method::Post, &endpoint, &[], Body::Multipart(form)) else {
        return false;
    };
    let Some(token) = crate::oauth::oauth2::token_from_response(&resp) else {
        return false;
    };
    info.token = Some(token);
    true
}

/// Normalizes a Dropbox folder/file path (`Dropbox.VerifyPath`).
pub fn verify_path(path: &str, file_name: Option<&str>) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let trimmed = trimmed.trim_matches('/');
    if !trimmed.is_empty() {
        let mut out = format!("/{trimmed}");
        if let Some(name) = file_name.filter(|n| !n.is_empty()) {
            out = url::combine(&out, name);
        }
        return out;
    }
    if let Some(name) = file_name.filter(|n| !n.is_empty()) {
        return format!("/{}", name.trim_start_matches('/'));
    }
    String::new()
}

/// Converts a Dropbox `/scl/fi/` share link into a direct download URL (`Dropbox.GetDirectShareableURL`).
pub fn get_direct_shareable_url(share_url: &str) -> Option<String> {
    const MARKER: &str = "dropbox.com/scl/fi/";
    let idx = share_url.find(MARKER)?;
    let tail = &share_url[idx + MARKER.len()..];
    (!tail.is_empty()).then(|| url::combine(DIRECT_SHARE_PREFIX, tail))
}

pub fn get_current_account_at(job: &Job, errors: &mut Vec<String>, auth: &OAuth2Info, api_base: &str) -> Option<DropboxAccount> {
    let bearer = auth.bearer_header()?;
    let endpoint = format!("{}/2/users/get_current_account", api_base.trim_end_matches('/'));
    let resp = http::request(
        job,
        errors,
        Method::Post,
        &endpoint,
        &[bearer],
        Body::json(b"null".to_vec()),
    )?;
    resp.json_if_success()
}

/// Lists existing shared links for `path` (`Dropbox.ListSharedLinksAsync`).
pub fn list_shared_links_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &OAuth2Info,
    path: &str,
    direct_only: bool,
    api_base: &str,
) -> Option<DropboxListSharedLinksResult> {
    let bearer = auth.bearer_header()?;
    let body = serde_json::json!({
        "path": verify_path(path, None),
        "direct_only": direct_only,
    })
    .to_string()
    .into_bytes();
    let endpoint = format!("{}/2/sharing/list_shared_links", api_base.trim_end_matches('/'));
    let resp = http::request(
        job,
        errors,
        Method::Post,
        &endpoint,
        &[bearer],
        Body::json(body),
    )?;
    resp.json_if_success()
}

/// Creates (or retrieves if already existing) a public shared link for `path` (`Dropbox.CreateShareableLinkAsync`).
pub fn create_shareable_link_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &OAuth2Info,
    path: &str,
    direct_link: bool,
    api_base: &str,
) -> Option<String> {
    let bearer = auth.bearer_header()?;
    let body = serde_json::json!({
        "path": verify_path(path, None),
        "settings": { "requested_visibility": "public" }
    })
    .to_string()
    .into_bytes();
    let endpoint = format!("{}/2/sharing/create_shared_link_with_settings", api_base.trim_end_matches('/'));

    let mut share_errors = Vec::new();
    let resp = http::request(
        job,
        &mut share_errors,
        Method::Post,
        &endpoint,
        &[bearer],
        Body::json(body),
    );

    let link_meta = match resp {
        Some(r) if r.is_success() => serde_json::from_str::<DropboxLinkMetadata>(&r.text).ok(),
        Some(r) if r.text.contains("\"shared_link_already_exists\"") => {
            list_shared_links_at(job, errors, auth, path, true, api_base).and_then(|res| res.links.into_iter().next())
        }
        _ => {
            errors.extend(share_errors);
            None
        }
    }?;

    if link_meta.url.is_empty() {
        return None;
    }
    if direct_link {
        get_direct_shareable_url(&link_meta.url).or(Some(link_meta.url))
    } else {
        Some(link_meta.url)
    }
}

/// Uploads `data` as `file_name` to Dropbox (`Dropbox.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_at(job, config, config.dropbox_oauth2_info.as_ref(), data, file_name, API_BASE, CONTENT_BASE)
}

/// Uploads to Dropbox with explicit auth and configurable API/content base URLs, for tests.
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&OAuth2Info>,
    data: UploadData,
    file_name: &str,
    api_base: &str,
    content_base: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(auth) = auth.filter(|a| a.bearer_header().is_some()) else {
        result.errors.push(crate::services::login_required("Dropbox"));
        return result;
    };
    if data.len() > MAX_UPLOAD_BYTES as u64 {
        result.errors.push(tr(s::Dropbox_API_upload_limit).to_string());
        return result;
    }

    let parsed_dir = NameParser::parse_with(NameParserType::Default, &verify_path(&config.dropbox_upload_path, None));
    let full_path = verify_path(&parsed_dir, Some(file_name));
    let arg_json = serde_json::json!({
        "path": full_path,
        "mode": "overwrite",
        "autorename": false,
        "mute": true,
    })
    .to_string();

    let upload_url = url::with_query(
        &format!("{}/2/files/upload", content_base.trim_end_matches('/')),
        &[("arg".into(), arg_json)],
    );
    let Some(bearer) = auth.bearer_header() else {
        return result;
    };
    let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        &upload_url,
        &[bearer],
        Body::Stream { data, content_type: Some("application/octet-stream".into()) },
    ) else {
        return result;
    };
    result.set_response(&resp);
    if !resp.is_success() {
        return result;
    }

    let Ok(metadata) = serde_json::from_str::<DropboxMetadata>(&resp.text) else {
        return result;
    };
    result.is_success = true;

    if config.dropbox_auto_create_shareable_link {
        let meta_job = job.without_progress();
        let share_path = if metadata.path_display.is_empty() { full_path.as_str() } else { metadata.path_display.as_str() };
        if let Some(link) = create_shareable_link_at(&meta_job, &mut result.errors, auth, share_path, config.dropbox_use_direct_link, api_base) {
            result.url = link;
        }
    } else {
        result.is_url_expected = false;
    }
    result
}
