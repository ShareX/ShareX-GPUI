//! Imgur anonymous and OAuth 2.0 account uploader (`ShareX.UploadersLib/ImageUploaders/Imgur.cs`).

use crate::UploadData;
use crate::config::{AccountType, ImgurAlbumData, ImgurImageData, ImgurThumbnailType, UploadersConfig};
use crate::http::{self, Body, Job, Method, Multipart};
use crate::oauth::{OAuth2Info, OAuth2Token};
use crate::result::UploadResult;
use crate::services::str_at;
use crate::url;
use serde_json::Value;
use sharex_l10n::{tr, uploaders as s};
use std::path::Path;

pub const IMGUR_API_BASE: &str = "https://api.imgur.com";
const INVALID_TOKEN_MESSAGE: &str = "The access token provided is invalid.";

/// Builds Imgur's PIN-based OAuth 2.0 authorization URL (`Imgur.GetAuthorizationURLAsync`).
pub fn authorization_url(client_id: &str) -> String {
    authorization_url_at(client_id, IMGUR_API_BASE)
}

pub fn authorization_url_at(client_id: &str, api_base: &str) -> String {
    let base = api_base.trim_end_matches('/');
    url::with_query(
        &format!("{base}/oauth2/authorize"),
        &[("client_id".into(), client_id.into()), ("response_type".into(), "pin".into())],
    )
}

pub fn exchange_pin_at(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, pin: &str, api_base: &str) -> bool {
    let base = api_base.trim_end_matches('/');
    let form = Multipart::new(vec![
        ("client_id".into(), info.client_id.clone()),
        ("client_secret".into(), info.client_secret.clone()),
        ("grant_type".into(), "pin".into()),
        ("pin".into(), pin.into()),
    ]);
    let Some(resp) = http::request(job, errors, Method::Post, &format!("{base}/oauth2/token"), &[], Body::Multipart(form)) else {
        return false;
    };
    let Some(token) = crate::oauth::oauth2::token_from_response(&resp) else {
        return false;
    };
    info.token = Some(token);
    true
}

/// Refreshes an Imgur OAuth 2.0 access token (`Imgur.RefreshAccessTokenAsync`).
pub fn refresh_access_token(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info) -> bool {
    refresh_access_token_at(job, errors, info, IMGUR_API_BASE)
}

pub fn refresh_access_token_at(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, api_base: &str) -> bool {
    if !info.check_oauth() {
        return false;
    }
    let Some(existing_refresh) = info.refresh_token_value() else {
        return false;
    };
    let base = api_base.trim_end_matches('/');
    let form = Multipart::new(vec![
        ("refresh_token".into(), existing_refresh.clone()),
        ("client_id".into(), info.client_id.clone()),
        ("client_secret".into(), info.client_secret.clone()),
        ("grant_type".into(), "refresh_token".into()),
    ]);
    let Some(resp) = http::request(job, errors, Method::Post, &format!("{base}/oauth2/token"), &[], Body::Multipart(form)) else {
        return false;
    };
    let Some(mut token) = crate::oauth::oauth2::token_from_response(&resp) else {
        return false;
    };
    if token.refresh_token.is_empty() {
        token.refresh_token = existing_refresh;
    }
    info.token = Some(token);
    true
}

/// Verifies Imgur user authorization, refreshing expired tokens automatically (`Imgur.CheckAuthorizationAsync`).
pub fn check_authorization(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, api_base: &str) -> bool {
    if !info.check_oauth() {
        errors.push(crate::services::login_required("Imgur"));
        return false;
    }
    if info.token.as_ref().is_some_and(OAuth2Token::is_expired)
        && !refresh_access_token_at(job, errors, info, api_base)
    {
        errors.push(tr(s::UploaderErrors_Refresh_access_token_failed).to_string());
        return false;
    }
    true
}

/// Fetches the authenticated user's Imgur albums across up to `max_page` pages (`Imgur.GetAlbumsAsync`).
pub fn get_albums(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, max_page: usize, per_page: usize) -> Vec<ImgurAlbumData> {
    get_albums_at(job, errors, info, max_page, per_page, IMGUR_API_BASE)
}

pub fn get_albums_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    max_page: usize,
    per_page: usize,
    api_base: &str,
) -> Vec<ImgurAlbumData> {
    let mut albums = Vec::new();
    let base = api_base.trim_end_matches('/');
    for page in 0..max_page {
        if !check_authorization(job, errors, info, base) {
            break;
        }
        let Some(auth) = info.bearer_header() else { break };
        let req_url = url::with_query(
            &format!("{base}/3/account/me/albums"),
            &[("page".into(), page.to_string()), ("perPage".into(), per_page.to_string())],
        );
        let Some(resp) = http::request(job, errors, Method::Get, &req_url, &[auth], Body::None) else {
            break;
        };
        let Ok(v) = serde_json::from_str::<Value>(&resp.text) else { break };
        if v.get("success").and_then(Value::as_bool) == Some(true) && v.get("status").and_then(Value::as_i64) == Some(200) {
            let page_items: Vec<ImgurAlbumData> =
                v.get("data").cloned().and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default();
            let count = page_items.len();
            albums.extend(page_items);
            if count < per_page {
                break;
            }
        } else {
            record_api_error(errors, &v);
            break;
        }
    }
    albums
}

pub fn get_album_images_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    album_id: &str,
    api_base: &str,
) -> Vec<ImgurImageData> {
    let base = api_base.trim_end_matches('/');
    if !check_authorization(job, errors, info, base) {
        return Vec::new();
    }
    let Some(auth) = info.bearer_header() else { return Vec::new() };
    let req_url = format!("{base}/3/album/{}/images", url::url_encode(album_id, false));
    let Some(resp) = http::request(job, errors, Method::Get, &req_url, &[auth], Body::None) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&resp.text) else { return Vec::new() };
    if v.get("success").and_then(Value::as_bool) == Some(true) && v.get("status").and_then(Value::as_i64) == Some(200) {
        v.get("data").cloned().and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default()
    } else {
        record_api_error(errors, &v);
        Vec::new()
    }
}

/// Uploads an image or video to Imgur using anonymous or authenticated account mode (`Imgur.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::Imgur, config, |auth| upload_with_auth(job, config, auth, data, file_name, IMGUR_API_BASE))
}

/// Uploads to Imgur with an explicit mutable [`OAuth2Info`] (so refreshed tokens can be persisted to a
/// [`crate::oauth::secrets::SecretStore`]) and configurable API base URL.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    api_base: &str,
) -> UploadResult {
    internal_upload(job, config, auth, data, file_name, api_base, true)
}

fn internal_upload(
    job: &Job,
    config: &UploadersConfig,
    mut auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    api_base: &str,
    refresh_token_on_error: bool,
) -> UploadResult {
    let mut result = UploadResult::default();
    let mut args = Vec::new();

    let headers = if config.imgur_account_type == AccountType::User {
        let Some(oauth) = auth.as_deref_mut() else {
            result.errors.push(crate::services::login_required("Imgur"));
            return result;
        };
        if !check_authorization(job, &mut result.errors, oauth, api_base) {
            return result;
        }
        if config.imgur_upload_selected_album
            && let Some(album_id) = config
                .imgur_selected_album
                .as_ref()
                .and_then(|a| a.id.as_deref())
                .filter(|id| !id.is_empty())
        {
            args.push(("album".into(), album_id.into()));
        }
        let Some(bearer) = oauth.bearer_header() else {
            result.errors.push(crate::services::login_required("Imgur"));
            return result;
        };
        vec![bearer]
    } else {
        // Without an account C# uploads with the built-in client (`ImgurImageUploaderService.CreateUploader`). A stored
        // account with an empty client ID (saved by a build without API keys) falls back to it too: Imgur answers an
        // empty `Client-ID` with 429 Too Many Requests.
        let client_id = auth
            .as_deref()
            .map(|a| a.client_id.as_str())
            .filter(|id| !id.is_empty())
            .unwrap_or(crate::api_keys::IMGUR_CLIENT_ID);
        vec![("Authorization".to_string(), format!("Client-ID {client_id}"))]
    };

    let form_name = if sharex_core::files::is_video_file(Path::new(file_name)) { "video" } else { "image" };
    let body = Body::Multipart(Multipart::new(args).file(form_name, file_name, data.clone()));
    let upload_url = format!("{}/3/upload", api_base.trim_end_matches('/'));
    if let Some(resp) = http::request(job, &mut result.errors, Method::Post, &upload_url, &headers, body) {
        result.response = resp.text.clone();
        result.is_success = resp.is_success();
        result.response_info = Some(resp);
    }

    let Ok(response) = serde_json::from_str::<Value>(&result.response) else {
        return result;
    };
    let success = response.get("success").and_then(Value::as_bool).unwrap_or(false);
    let status = response.get("status").and_then(Value::as_i64).unwrap_or(0);
    if success && status == 200 {
        if let Some(image) = response.get("data")
            && let Some(link) = str_at(image, "link")
        {
            let id = str_at(image, "id").unwrap_or_default();
            result.url = if config.imgur_direct_link {
                match str_at(image, "gifv").filter(|_| config.imgur_use_gifv) {
                    Some(gifv) => gifv.to_string(),
                    // WebM uploads return a link with a trailing dot.
                    None => link.trim_end_matches('.').to_string(),
                }
            } else {
                format!("https://imgur.com/{id}")
            };
            let thumb = match config.imgur_thumbnail_type {
                ImgurThumbnailType::Small_Square => "s",
                ImgurThumbnailType::Big_Square => "b",
                ImgurThumbnailType::Small_Thumbnail => "t",
                ImgurThumbnailType::Medium_Thumbnail => "m",
                ImgurThumbnailType::Large_Thumbnail => "l",
                ImgurThumbnailType::Huge_Thumbnail => "h",
            };
            result.thumbnail_url = format!("https://i.imgur.com/{id}{thumb}.jpg");
            result.deletion_url = format!("https://imgur.com/delete/{}", str_at(image, "deletehash").unwrap_or_default());
        }
        return result;
    }

    if let Some((err_msg, _)) = parse_error(&response) {
        if config.imgur_account_type == AccountType::User
            && refresh_token_on_error
            && err_msg.eq_ignore_ascii_case(INVALID_TOKEN_MESSAGE)
            && let Some(oauth) = auth
        {
            let mut refresh_errors = Vec::new();
            if refresh_access_token_at(job, &mut refresh_errors, oauth, api_base) {
                log::info!("Imgur access token refreshed, reuploading image.");
                return internal_upload(job, config, Some(oauth), data, file_name, api_base, false);
            }
        }
        result.is_success = false;
        result.errors.insert(
            0,
            tr(s::Imgur_Upload_failed)
                .replace("{0}", &status.to_string())
                .replace("{1}", &err_msg),
        );
    }
    result
}

fn parse_error(response: &Value) -> Option<(String, String)> {
    let data = response.get("data")?;
    let request = data.get("request").and_then(Value::as_str).unwrap_or_default().to_string();
    let error = data.get("error")?;
    let msg = match error {
        Value::String(s) => s.clone(),
        other => other
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| other.to_string()),
    };
    Some((msg, request))
}

fn record_api_error(errors: &mut Vec<String>, response: &Value) {
    if let Some((err_msg, req)) = parse_error(response) {
        let status = response.get("status").and_then(Value::as_i64).unwrap_or(0);
        errors.push(
            tr(s::Imgur_Error_details)
                .replace("{0}", &status.to_string())
                .replace("{1}", &req)
                .replace("{2}", &err_msg),
        );
    }
}
