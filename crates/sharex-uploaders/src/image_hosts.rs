//! Built-in image uploaders (`ShareX.UploadersLib/ImageUploaders`):
//! ImageShack, Flickr, Chevereto, and vgy.me.

use crate::UploadData;
use crate::config::{ImageShackOptions, UploadersConfig};
use crate::http::{self, Body, Job, Method, Multipart};
use crate::oauth::oauth1;
use crate::oauth::OAuthInfo;
use crate::result::UploadResult;
use crate::url;
use serde::Deserialize;
use serde_json::Value;
use sharex_l10n::{tr, uploaders as s};

pub const VGYME_UPLOAD_URL: &str = "https://vgy.me/upload";
pub const IMAGESHACK_API_BASE: &str = "https://api.imageshack.com/v2";
pub const FLICKR_REQUEST_TOKEN_URL: &str = "https://www.flickr.com/services/oauth/request_token";
pub const FLICKR_AUTHORIZE_URL: &str = "https://www.flickr.com/services/oauth/authorize";
pub const FLICKR_ACCESS_TOKEN_URL: &str = "https://www.flickr.com/services/oauth/access_token";
pub const FLICKR_UPLOAD_URL: &str = "https://up.flickr.com/services/upload/";
pub const FLICKR_REST_URL: &str = "https://api.flickr.com/services/rest";
pub const SHAREX_CALLBACK_URL: &str = "https://getsharex.com/callback/";

use crate::config::de_null_default;

fn de_flex_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(n)) => Ok(n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0)),
        Some(Value::String(s)) => Ok(s.trim().parse::<i64>().unwrap_or(0)),
        Some(Value::Bool(b)) => Ok(i64::from(b)),
        Some(_) => Ok(0),
    }
}

fn de_flex_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(i32::try_from(de_flex_i64(deserializer)?).unwrap_or(0))
}

fn de_flex_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(b),
        Some(Value::Number(n)) => Ok(n.as_i64().is_some_and(|i| i != 0)),
        Some(Value::String(s)) => {
            let t = s.trim();
            Ok(t == "1" || t.eq_ignore_ascii_case("true"))
        }
        Some(_) => Ok(false),
    }
}

// ---- Chevereto (`Chevereto.cs`, `CheveretoUploader.cs`) ----

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CheveretoResponse {
    status_code: Option<i64>,
    image: Option<CheveretoImage>,
    error: Option<CheveretoError>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CheveretoImage {
    #[serde(deserialize_with = "de_null_default")]
    url: String,
    #[serde(deserialize_with = "de_null_default")]
    url_viewer: String,
    image: Option<CheveretoMedia>,
    thumb: Option<CheveretoMedia>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CheveretoMedia {
    #[serde(deserialize_with = "de_null_default")]
    url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CheveretoError {
    #[serde(deserialize_with = "de_null_default")]
    message: String,
}

/// Uploads an image to a Chevereto instance (`Chevereto.UploadCoreAsync`).
pub fn chevereto(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let mut result = UploadResult::default();
    let upload_url = config.chevereto_uploader.upload_url.as_deref().unwrap_or("").trim();
    if upload_url.is_empty() {
        result.errors.push(tr(s::Chevereto_Upload_URL_empty).into());
        return result;
    }
    let api_key = config.chevereto_uploader.api_key.as_deref().unwrap_or("").trim();
    if api_key.is_empty() {
        result.errors.push(tr(s::Common_API_key_is_missing).to_string());
        return result;
    }

    let endpoint = url::fix_prefix(upload_url);
    let form = Multipart::new(vec![
        ("key".into(), api_key.to_string()),
        ("format".into(), "json".into()),
    ])
    .file("source", file_name, data);

    let Some(resp) = http::request(job, &mut result.errors, Method::Post, &endpoint, &[], Body::Multipart(form)) else {
        return result;
    };
    result.set_response(&resp);
    let http_ok = resp.is_success();
    // The body is read on a failed status too, for Chevereto's own error message.
    let parsed = serde_json::from_str::<CheveretoResponse>(&resp.text);
    result.response_info = Some(resp);
    let Ok(parsed) = parsed else {
        return result;
    };

    let status_failed = parsed.status_code.is_some_and(|code| code != 200);
    if !http_ok || status_failed {
        if let Some(msg) = parsed.error.map(|e| e.message).filter(|m| !m.is_empty()) {
            result.errors.push(msg);
        } else if http_ok {
            result.errors.push(tr(s::Chevereto_Upload_failed).replace("{0}", &parsed.status_code.unwrap_or_default().to_string()));
        }
        return result;
    }

    if let Some(img) = parsed.image {
        let direct = img
            .image
            .as_ref()
            .map(|m| m.url.as_str())
            .filter(|u| !u.is_empty())
            .unwrap_or(&img.url);
        result.url = if config.chevereto_direct_url && !direct.is_empty() {
            direct.to_string()
        } else {
            img.url_viewer
        };
        result.thumbnail_url = img.thumb.map(|t| t.url).unwrap_or_default();
        result.is_success = !result.url.is_empty();
    }
    result
}

// ---- vgy.me (`VgymeUploader.cs`) ----

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct VgymeResponse {
    #[serde(deserialize_with = "de_flex_bool")]
    error: bool,
    image: Option<String>,
    delete: Option<String>,
    messages: Option<Value>,
}

fn collect_vgyme_messages(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) if !s.is_empty() => out.push(s.clone()),
        Value::Array(arr) => {
            for item in arr {
                collect_vgyme_messages(item, out);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_vgyme_messages(item, out);
            }
        }
        _ => {}
    }
}

/// Uploads an image to vgy.me (`VgymeUploader.UploadCoreAsync`).
pub fn vgyme(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    vgyme_at(job, config, data, file_name, VGYME_UPLOAD_URL)
}

pub fn vgyme_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    endpoint: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let mut args = Vec::new();
    if !config.vgyme_user_key.is_empty() {
        args.push(("userkey".into(), config.vgyme_user_key.clone()));
    }
    let form = Multipart::new(args).file("file", file_name, data);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, endpoint, &[], Body::Multipart(form)) else {
        return result;
    };
    let http_ok = result.record_response(resp);
    if !http_ok {
        return result;
    }

    let Ok(parsed) = serde_json::from_str::<VgymeResponse>(&result.response) else {
        return result;
    };
    if !parsed.error {
        result.url = parsed.image.unwrap_or_default();
        result.deletion_url = parsed.delete.unwrap_or_default();
        result.is_success = !result.url.is_empty();
    } else {
        let mut msgs = Vec::new();
        if let Some(m) = parsed.messages.as_ref() {
            collect_vgyme_messages(m, &mut msgs);
        }
        if msgs.is_empty() {
            result.errors.push(tr(s::Vgyme_Upload_failed).into());
        } else {
            result.errors.extend(msgs);
        }
    }
    result
}

// ---- ImageShack (`ImageShackUploader.cs`) ----

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackLoginResponse {
    #[serde(deserialize_with = "de_flex_bool")]
    success: bool,
    result: Option<ImageShackLoginResult>,
    error: Option<ImageShackErrorInfo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackLoginResult {
    #[serde(deserialize_with = "de_null_default")]
    auth_token: String,
}

/// ImageShack's error, as C# shows it: the message and the code.
fn imageshack_error(message: &str, code: i64) -> String {
    tr(s::ImageShack_Upload_failed).replace("{0}", message).replace("{1}", &code.to_string())
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackErrorInfo {
    #[serde(deserialize_with = "de_flex_i64")]
    error_code: i64,
    #[serde(deserialize_with = "de_null_default")]
    error_message: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackUploadResponse {
    #[serde(deserialize_with = "de_flex_bool")]
    success: bool,
    result: Option<ImageShackUploadResult>,
    error: Option<ImageShackErrorInfo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackUploadResult {
    #[serde(deserialize_with = "de_null_default")]
    images: Vec<ImageShackImage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ImageShackImage {
    #[serde(deserialize_with = "de_flex_i64")]
    server: i64,
    #[serde(deserialize_with = "de_flex_i64")]
    bucket: i64,
    #[serde(deserialize_with = "de_null_default")]
    filename: String,
    #[serde(deserialize_with = "de_null_default")]
    direct_link: String,
}

/// Logs in to ImageShack to obtain `auth_token` (`ImageShackUploader.GetAccessTokenAsync`).
pub fn imageshack_authenticate(job: &Job, errors: &mut Vec<String>, options: &mut ImageShackOptions) -> bool {
    imageshack_authenticate_at(job, errors, options, IMAGESHACK_API_BASE)
}

pub fn imageshack_authenticate_at(
    job: &Job,
    errors: &mut Vec<String>,
    options: &mut ImageShackOptions,
    api_base: &str,
) -> bool {
    let username = options.username.as_deref().unwrap_or("");
    let password = options.password.as_deref().unwrap_or("");
    if username.is_empty() || password.is_empty() {
        return false;
    }

    let form = Multipart::new(vec![
        ("user".into(), username.to_string()),
        ("password".into(), password.to_string()),
    ]);
    let endpoint = format!("{}/user/login", api_base.trim_end_matches('/'));
    let Some(resp) = http::request(job, errors, Method::Post, &endpoint, &[], Body::Multipart(form)) else {
        return false;
    };
    if !resp.is_success() {
        return false;
    }

    let Ok(parsed) = serde_json::from_str::<ImageShackLoginResponse>(&resp.text) else {
        return false;
    };
    if let Some(token) = parsed
        .result
        .map(|r| r.auth_token)
        .filter(|t| !t.is_empty() && !crate::legacy_secrets::is_protected(t))
    {
        options.auth_token = Some(token);
        return true;
    }
    if let Some(err) = parsed.error {
        errors.push(imageshack_error(&err.error_message, err.error_code));
    }
    false
}

/// Uploads an image to ImageShack (`ImageShackUploader.UploadCoreAsync`).
pub fn imageshack(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    let api_key = crate::api_keys::IMAGESHACK_KEY;
    imageshack_at(job, config, data, file_name, api_key, IMAGESHACK_API_BASE)
}

pub fn imageshack_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    api_key: &str,
    api_base: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let opts = &config.image_shack_settings;
    let auth_token = opts.auth_token.as_deref().unwrap_or("");
    if auth_token.is_empty() {
        result.errors.push(crate::services::login_required("ImageShack"));
        return result;
    }

    let form = Multipart::new(vec![
        ("api_key".into(), api_key.to_string()),
        ("auth_token".into(), auth_token.to_string()),
        ("public".into(), if opts.is_public { "y" } else { "n" }.into()),
    ])
    .file("file", file_name, data);

    let endpoint = format!("{}/images", api_base.trim_end_matches('/'));
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, &endpoint, &[], Body::Multipart(form)) else {
        return result;
    };
    let http_ok = result.record_response(resp);
    if !http_ok {
        return result;
    }

    let Ok(parsed) = serde_json::from_str::<ImageShackUploadResponse>(&result.response) else {
        return result;
    };

    if parsed.success {
        if let Some(image) = parsed.result.and_then(|r| r.images.into_iter().next()) {
            if image.server > 0 && image.bucket > 0 && !image.filename.is_empty() {
                result.url = format!(
                    "https://imagizer.imageshack.com/a/img{}/{}/{}",
                    image.server, image.bucket, image.filename
                );
            } else if !image.direct_link.is_empty() {
                result.url = url::fix_prefix(&image.direct_link);
            }
            if image.server > 0 && !image.filename.is_empty() {
                result.thumbnail_url = format!(
                    "https://imagizer.imageshack.us/v2/{}x{}q90/{}/{}",
                    opts.thumbnail_width, opts.thumbnail_height, image.server, image.filename
                );
            }
            result.is_success = !result.url.is_empty();
        }
    } else if let Some(err) = parsed.error {
        result
            .errors
            .push(imageshack_error(&err.error_message, err.error_code));
    }
    result
}

// ---- Flickr (`FlickrUploader.cs`) ----

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FlickrPhotosGetSizesResponse {
    pub sizes: Option<FlickrPhotosGetSizesSizes>,
    #[serde(deserialize_with = "de_null_default")]
    pub stat: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FlickrPhotosGetSizesSizes {
    #[serde(deserialize_with = "de_flex_i32")]
    pub canblog: i32,
    #[serde(deserialize_with = "de_flex_bool")]
    pub canprint: bool,
    #[serde(deserialize_with = "de_flex_i32")]
    pub candownload: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub size: Vec<FlickrPhotosGetSizesSize>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FlickrPhotosGetSizesSize {
    #[serde(deserialize_with = "de_null_default")]
    pub label: String,
    #[serde(deserialize_with = "de_flex_i32")]
    pub width: i32,
    #[serde(deserialize_with = "de_flex_i32")]
    pub height: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub source: String,
    #[serde(deserialize_with = "de_null_default")]
    pub url: String,
    #[serde(deserialize_with = "de_null_default")]
    pub media: String,
}

/// Requests a Flickr OAuth 1.0a authorization URL (`FlickrUploader.GetAuthorizationURLAsync`).
pub fn flickr_authorization_url(job: &Job, errors: &mut Vec<String>, oauth: &mut OAuthInfo) -> Option<String> {
    flickr_authorization_url_at(job, errors, oauth, FLICKR_REQUEST_TOKEN_URL, FLICKR_AUTHORIZE_URL)
}

pub fn flickr_authorization_url_at(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &mut OAuthInfo,
    request_token_url: &str,
    authorize_url: &str,
) -> Option<String> {
    let url = oauth1::fetch_authorization_url(
        job,
        errors,
        oauth,
        request_token_url,
        authorize_url,
        Some(SHAREX_CALLBACK_URL),
        Method::Get,
    )?;
    Some(format!("{url}&perms=write"))
}

/// Exchanges a Flickr OAuth 1.0a verifier for an access token (`FlickrUploader.GetAccessTokenAsync`).
pub fn flickr_access_token(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &mut OAuthInfo,
    verifier: &str,
) -> bool {
    flickr_access_token_at(job, errors, oauth, verifier, FLICKR_ACCESS_TOKEN_URL)
}

pub fn flickr_access_token_at(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &mut OAuthInfo,
    verifier: &str,
    access_token_url: &str,
) -> bool {
    oauth1::exchange_verifier(job, errors, oauth, access_token_url, verifier, Method::Get).is_some()
}

/// Fetches available sizes for a Flickr photo (`FlickrUploader.PhotosGetSizesAsync`).
pub fn flickr_photos_get_sizes_at(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &OAuthInfo,
    photoid: &str,
    rest_url: &str,
) -> Option<FlickrPhotosGetSizesResponse> {
    let args = vec![
        ("nojsoncallback".into(), "1".into()),
        ("format".into(), "json".into()),
        ("method".into(), "flickr.photos.getSizes".into()),
        ("photo_id".into(), photoid.to_string()),
    ];
    let signed = match oauth1::sign_request(rest_url, &args, Method::Get, oauth) {
        Ok(s) => s,
        Err(e) => {
            errors.push(e);
            return None;
        }
    };
    let resp = http::request(job, errors, Method::Get, &signed.url, &[], Body::None)?;
    resp.json_if_success::<FlickrPhotosGetSizesResponse>()
}

fn parse_flickr_upload_xml(xml: &str, errors: &mut Vec<String>) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let rsp = doc.descendants().find(|n| n.has_tag_name("rsp"))?;
    let stat = rsp.attribute("status").or_else(|| rsp.attribute("stat")).unwrap_or("");
    match stat {
        "ok" => rsp
            .children()
            .find(|n| n.has_tag_name("photoid"))
            .and_then(|n| n.text())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty()),
        "fail" => {
            if let Some(err) = rsp.children().find(|n| n.has_tag_name("err"))
                && let Some(msg) = err.attribute("msg")
                && !msg.is_empty()
            {
                errors.push(msg.to_string());
            }
            None
        }
        _ => None,
    }
}

/// Uploads an image to Flickr (`FlickrUploader.UploadCoreAsync`).
pub fn flickr(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    flickr_at(job, config, data, file_name, FLICKR_UPLOAD_URL, FLICKR_REST_URL)
}

pub fn flickr_at(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    upload_url: &str,
    rest_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(oauth) = config.flickr_oauth_info.as_ref().filter(|o| o.is_authorized()) else {
        result.errors.push(crate::services::login_required("Flickr"));
        return result;
    };

    let fs = &config.flickr_settings;
    let mut args = Vec::new();
    for (key, val) in [
        ("title", fs.title.as_deref()),
        ("description", fs.description.as_deref()),
        ("tags", fs.tags.as_deref()),
        ("is_public", fs.is_public.as_deref()),
        ("is_friend", fs.is_friend.as_deref()),
        ("is_family", fs.is_family.as_deref()),
        ("safety_level", fs.safety_level.as_deref()),
        ("content_type", fs.content_type.as_deref()),
        ("hidden", fs.hidden.as_deref()),
    ] {
        if let Some(v) = val.filter(|v| !v.is_empty()) {
            args.push((key.to_string(), v.to_string()));
        }
    }

    let signed = match oauth1::sign_request(upload_url, &args, Method::Post, oauth) {
        Ok(s) => s,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    let form_fields: Vec<(String, String)> = signed.parameters.into_iter().collect();
    let form = Multipart::new(form_fields).file("photo", file_name, data);

    let Some(resp) = http::request(job, &mut result.errors, Method::Post, upload_url, &[], Body::Multipart(form)) else {
        return result;
    };
    let http_ok = result.record_response(resp);
    if !http_ok {
        return result;
    }

    let Some(photoid) = parse_flickr_upload_xml(&result.response, &mut result.errors) else {
        result.is_success = false;
        return result;
    };

    if let Some(sizes_resp) = flickr_photos_get_sizes_at(job, &mut result.errors, oauth, &photoid, rest_url)
        && let Some(sizes) = sizes_resp.sizes
        && !sizes.size.is_empty()
    {
        let largest = &sizes.size[sizes.size.len() - 1];
        let thumb = sizes
            .size
            .iter()
            .find(|sz| sz.label.eq_ignore_ascii_case("Thumbnail"))
            .or_else(|| sizes.size.first());
        result.url = if fs.direct_link {
            largest.source.clone()
        } else if !largest.url.is_empty() {
            largest.url.clone()
        } else {
            format!("https://www.flickr.com/photo.gne?id={photoid}")
        };
        result.thumbnail_url = thumb.map(|t| t.source.clone()).unwrap_or_default();
        result.is_success = !result.url.is_empty();
    } else if !fs.direct_link {
        result.url = format!("https://www.flickr.com/photo.gne?id={photoid}");
        result.is_success = true;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::config::CheveretoUploader;
    use crate::{DataKind, Destinations, Interaction, NoInteraction, UploaderService, upload, upload_to_service};
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::thread;

    #[derive(Clone, Debug)]
    struct CapturedRequest {
        method: String,
        path: String,
        body: Vec<u8>,
    }

    fn read_http_request(stream: &mut impl std::io::Read) -> CapturedRequest {
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let mut header_end = None;
        let mut content_length = 0usize;

        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if header_end.is_none()
                && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&raw[..pos]);
                for line in head.lines().skip(1) {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            if let Some(end) = header_end
                && raw.len() >= end + content_length
            {
                break;
            }
        }

        let end = header_end.unwrap_or(raw.len());
        let head = String::from_utf8_lossy(&raw[..end]);
        let first = head.lines().next().unwrap_or("");
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let body = raw[end..raw.len().min(end + content_length)].to_vec();
        CapturedRequest { method, path, body }
    }

    fn serve_responses(responses: Vec<(&'static str, String)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<CapturedRequest>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let cap_clone = captured.clone();

        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let req = read_http_request(&mut stream);
                cap_clone.lock().unwrap().push(req);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        (format!("http://127.0.0.1:{}", addr.port()), captured)
    }

    fn sample_png() -> UploadData {
        UploadData::from(b"\x89PNG\r\n\x1a\nMOCK".to_vec())
    }

    #[test]
    fn chevereto_direct_viewer_fallback_and_errors() {
        let (base, reqs) = serve_responses(vec![
            (
                "200 OK",
                serde_json::json!({
                    "status_code": 200,
                    "image": {
                        "image": { "url": "https://img.example.com/i/abc.png" },
                        "thumb": { "url": "https://img.example.com/i/abc.th.png" },
                        "url_viewer": "https://img.example.com/image/abc"
                    }
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "status_code": 200,
                    "image": {
                        "url": "",
                        "thumb": { "url": "https://img.example.com/i/def.th.png" },
                        "url_viewer": "https://img.example.com/image/def"
                    }
                })
                .to_string(),
            ),
            (
                "400 Bad Request",
                serde_json::json!({
                    "status_code": 400,
                    "error": { "message": "Invalid API v1 key." }
                })
                .to_string(),
            ),
            (
                "200 OK",
                "<html><body>502 Bad Gateway</body></html>".to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "status_code": 200,
                    "image": {
                        "url": null,
                        "url_viewer": null
                    }
                })
                .to_string(),
            ),
        ]);

        let job = Job::default();
        let mut cfg = UploadersConfig::default();

        // Missing URL / key validation
        let missing_url = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(missing_url.is_error());

        cfg.chevereto_uploader = CheveretoUploader {
            upload_url: Some(format!("{base}/api/1/upload")),
            api_key: None,
        };
        let missing_key = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(missing_key.is_error());

        cfg.chevereto_uploader.api_key = Some("secret-key".into());
        cfg.chevereto_direct_url = true;
        let res1 = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(res1.is_success);
        assert_eq!(res1.url, "https://img.example.com/i/abc.png");
        assert_eq!(res1.thumbnail_url, "https://img.example.com/i/abc.th.png");

        // Viewer mode + fallback check
        cfg.chevereto_direct_url = false;
        let res2 = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(res2.is_success);
        assert_eq!(res2.url, "https://img.example.com/image/def");
        assert_eq!(res2.thumbnail_url, "https://img.example.com/i/def.th.png");

        // Error response
        let res3 = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(!res3.is_success);
        assert!(res3.errors.iter().any(|e| e.contains("Invalid API v1 key.")));

        // Non-JSON 200 HTML response must not mark upload as successful
        let res4 = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(!res4.is_success);
        assert!(res4.url.is_empty());

        // Nullable fields in 200 JSON without URL must not mark upload as successful
        let res5 = chevereto(&job, &cfg, sample_png(), "shot.png");
        assert!(!res5.is_success);
        assert!(res5.url.is_empty());

        let captured = reqs.lock().unwrap();
        assert_eq!(captured.len(), 5);
        let body_str = String::from_utf8_lossy(&captured[0].body);
        assert!(body_str.contains("name=\"key\"\r\n\r\nsecret-key\r\n"));
        assert!(body_str.contains("name=\"format\"\r\n\r\njson\r\n"));
        assert!(body_str.contains("name=\"source\"; filename=\"shot.png\""));
    }

    #[test]
    fn vgyme_with_and_without_userkey_and_error() {
        let (base, reqs) = serve_responses(vec![
            (
                "200 OK",
                serde_json::json!({
                    "error": false,
                    "image": "https://i.vgy.me/abc123.png",
                    "delete": "https://vgy.me/delete/xyz"
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "error": false,
                    "image": "https://i.vgy.me/def456.png",
                    "delete": "https://vgy.me/delete/uvw"
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "error": true,
                    "messages": ["Invalid user key"]
                })
                .to_string(),
            ),
            ("200 OK", "<html>error</html>".to_string()),
        ]);

        let job = Job::default();
        let mut cfg = UploadersConfig::default();

        let res1 = vgyme_at(&job, &cfg, sample_png(), "a.png", &format!("{base}/upload"));
        assert!(res1.is_success);
        assert_eq!(res1.url, "https://i.vgy.me/abc123.png");
        assert_eq!(res1.deletion_url, "https://vgy.me/delete/xyz");

        cfg.vgyme_user_key = "vgy-user-key".into();
        let res2 = vgyme_at(&job, &cfg, sample_png(), "b.png", &format!("{base}/upload"));
        assert!(res2.is_success);
        assert_eq!(res2.url, "https://i.vgy.me/def456.png");

        let res3 = vgyme_at(&job, &cfg, sample_png(), "c.png", &format!("{base}/upload"));
        assert!(!res3.is_success);
        assert!(res3.errors.iter().any(|e| e.contains("Invalid user key")));

        let res4 = vgyme_at(&job, &cfg, sample_png(), "d.png", &format!("{base}/upload"));
        assert!(!res4.is_success);
        assert!(res4.url.is_empty());

        let captured = reqs.lock().unwrap();
        assert!(!String::from_utf8_lossy(&captured[0].body).contains("name=\"userkey\""));
        assert!(String::from_utf8_lossy(&captured[1].body).contains("name=\"userkey\"\r\n\r\nvgy-user-key\r\n"));
        assert!(String::from_utf8_lossy(&captured[1].body).contains("name=\"file\"; filename=\"b.png\""));
    }

    #[test]
    fn imageshack_login_upload_and_error() {
        let (base, reqs) = serve_responses(vec![
            (
                "200 OK",
                serde_json::json!({
                    "success": true,
                    "result": { "auth_token": "tok-is-123" }
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "success": true,
                    "result": {
                        "images": [{
                            "server": 905,
                            "bucket": 1234,
                            "filename": "shot.png",
                            "direct_link": "imagizer.imageshack.com/a/img905/1234/shot.png"
                        }]
                    }
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "success": false,
                    "error": { "error_code": 1001, "error_message": "Invalid auth_token" }
                })
                .to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({
                    "success": true,
                    "result": { "images": [] }
                })
                .to_string(),
            ),
            ("200 OK", "<html>bad response</html>".to_string()),
        ]);

        let job = Job::default();
        let mut cfg = UploadersConfig::default();

        // Missing auth_token returns error without HTTP call
        let missing = imageshack_at(&job, &cfg, sample_png(), "shot.png", "dev-key", &base);
        assert!(missing.is_error());

        cfg.image_shack_settings.username = Some("alice".into());
        cfg.image_shack_settings.password = Some("pw".into());
        cfg.image_shack_settings.is_public = true;
        cfg.image_shack_settings.thumbnail_width = 300;
        cfg.image_shack_settings.thumbnail_height = 200;

        let mut errs = Vec::new();
        assert!(imageshack_authenticate_at(&job, &mut errs, &mut cfg.image_shack_settings, &base));
        assert_eq!(cfg.image_shack_settings.auth_token.as_deref(), Some("tok-is-123"));

        let res = imageshack_at(&job, &cfg, sample_png(), "shot.png", "dev-key", &base);
        assert!(res.is_success);
        assert_eq!(res.url, "https://imagizer.imageshack.com/a/img905/1234/shot.png");
        assert_eq!(res.thumbnail_url, "https://imagizer.imageshack.us/v2/300x200q90/905/shot.png");

        let err_res = imageshack_at(&job, &cfg, sample_png(), "shot.png", "dev-key", &base);
        assert!(!err_res.is_success);
        assert!(err_res.errors.iter().any(|e| e.contains("Invalid auth_token") && e.contains("1001")));

        let empty_res = imageshack_at(&job, &cfg, sample_png(), "shot.png", "dev-key", &base);
        assert!(!empty_res.is_success);
        assert!(empty_res.url.is_empty());

        let html_res = imageshack_at(&job, &cfg, sample_png(), "shot.png", "dev-key", &base);
        assert!(!html_res.is_success);
        assert!(html_res.url.is_empty());

        let captured = reqs.lock().unwrap();
        assert_eq!(captured[0].path, "/user/login");
        assert_eq!(captured[1].path, "/images");
        let upload_body = String::from_utf8_lossy(&captured[1].body);
        assert!(upload_body.contains("name=\"api_key\"\r\n\r\ndev-key\r\n"));
        assert!(upload_body.contains("name=\"auth_token\"\r\n\r\ntok-is-123\r\n"));
        assert!(upload_body.contains("name=\"public\"\r\n\r\ny\r\n"));
        assert!(upload_body.contains("name=\"file\"; filename=\"shot.png\""));
    }

    #[test]
    fn flickr_oauth_upload_direct_and_web_links() {
        let sizes_json = serde_json::json!({
            "stat": "ok",
            "sizes": {
                "canblog": 0,
                "canprint": false,
                "candownload": 1,
                "size": [
                    {
                        "label": "Thumbnail",
                        "width": "100",
                        "height": "75",
                        "source": "https://live.staticflickr.com/1/thumb.jpg",
                        "url": "https://www.flickr.com/photos/user1/999888/sizes/t/",
                        "media": null
                    },
                    {
                        "label": "Original",
                        "width": "1920",
                        "height": 1080,
                        "source": "https://live.staticflickr.com/1/orig.png",
                        "url": "https://www.flickr.com/photos/user1/999888/sizes/o/",
                        "media": "photo"
                    }
                ]
            }
        })
        .to_string();

        let (base, reqs) = serve_responses(vec![
            ("200 OK", "oauth_token=req_tok&oauth_token_secret=req_sec".into()),
            ("200 OK", "oauth_token=usr_tok&oauth_token_secret=usr_sec".into()),
            ("200 OK", "<rsp stat=\"ok\"><photoid>999888</photoid></rsp>".into()),
            ("200 OK", sizes_json.clone()),
            ("200 OK", "<rsp stat=\"ok\"><photoid>999888</photoid></rsp>".into()),
            ("200 OK", sizes_json),
            ("200 OK", "<rsp stat=\"fail\"><err code=\"99\" msg=\"Insufficient permissions\"/></rsp>".into()),
        ]);

        let job = Job::default();
        let mut cfg = UploadersConfig::default();

        // Unauthorized check
        let unauth = flickr_at(&job, &cfg, sample_png(), "shot.png", &format!("{base}/upload"), &format!("{base}/rest"));
        assert!(unauth.is_error());

        let mut oauth = OAuthInfo::new("ck", "cs");
        let mut errs = Vec::new();
        let auth_url = flickr_authorization_url_at(
            &job,
            &mut errs,
            &mut oauth,
            &format!("{base}/oauth/request_token"),
            &format!("{base}/oauth/authorize"),
        )
        .unwrap();
        assert!(auth_url.contains("oauth_token=req_tok"));
        assert!(auth_url.ends_with("&perms=write"));

        assert!(flickr_access_token_at(&job, &mut errs, &mut oauth, "123-456", &format!("{base}/oauth/access_token")));
        assert!(oauth.is_authorized());

        cfg.flickr_oauth_info = Some(oauth);
        cfg.flickr_settings.title = Some("My Shot".into());
        cfg.flickr_settings.direct_link = true;

        let res_direct = flickr_at(&job, &cfg, sample_png(), "shot.png", &format!("{base}/upload"), &format!("{base}/rest"));
        assert!(res_direct.is_success);
        assert_eq!(res_direct.url, "https://live.staticflickr.com/1/orig.png");
        assert_eq!(res_direct.thumbnail_url, "https://live.staticflickr.com/1/thumb.jpg");

        cfg.flickr_settings.direct_link = false;
        let res_web = flickr_at(&job, &cfg, sample_png(), "shot.png", &format!("{base}/upload"), &format!("{base}/rest"));
        assert!(res_web.is_success);
        assert_eq!(res_web.url, "https://www.flickr.com/photos/user1/999888/sizes/o/");

        let res_fail = flickr_at(&job, &cfg, sample_png(), "shot.png", &format!("{base}/upload"), &format!("{base}/rest"));
        assert!(!res_fail.is_success);
        assert!(res_fail.errors.iter().any(|e| e.contains("Insufficient permissions")));

        let captured = reqs.lock().unwrap();
        let upload_body = String::from_utf8_lossy(&captured[2].body);
        assert!(upload_body.contains("name=\"oauth_signature\""));
        assert!(upload_body.contains("name=\"title\"\r\n\r\nMy Shot\r\n"));
        assert!(upload_body.contains("name=\"photo\"; filename=\"shot.png\""));
        assert_eq!(captured[3].method, "GET");
        assert!(captured[3].path.contains("method=flickr.photos.getSizes"));
        assert!(captured[3].path.contains("photo_id=999888"));
    }

    #[test]
    fn dispatch_routes_all_new_image_hosts() {
        let (base, _reqs) = serve_responses(vec![(
            "200 OK",
            serde_json::json!({
                "status_code": 200,
                "image": {
                    "image": { "url": "https://img.example.com/i/routed.png" },
                    "thumb": { "url": "https://img.example.com/i/routed.th.png" },
                    "url_viewer": "https://img.example.com/image/routed"
                }
            })
            .to_string(),
        )]);

        let job = Job::default();
        let interaction: Arc<dyn Interaction> = Arc::new(NoInteraction);
        let mut cfg = UploadersConfig::default();
        cfg.chevereto_uploader = CheveretoUploader {
            upload_url: Some(format!("{base}/api/1/upload")),
            api_key: Some("k".into()),
        };

        let dests = Destinations {
            image: "Chevereto".into(),
            image_file: "Dropbox".into(),
            text: "Hastebin".into(),
            text_file: "Dropbox".into(),
            file: "Dropbox".into(),
            url_shortener: "Isgd".into(),
        };
        let res = upload(&job, &cfg, &dests, DataKind::Image, sample_png(), "r.png", &interaction);
        assert!(res.is_success);
        assert_eq!(res.url, "https://img.example.com/i/routed.png");

        // Verify none of the 4 hosts fall through to "not available"
        for id in ["ImageShack", "Flickr", "Chevereto", "Vgyme"] {
            let svc = UploaderService::from_identifier(id).unwrap();
            if id != "Vgyme" && id != "Chevereto" {
                let r = upload_to_service(&job, &cfg, svc, sample_png(), "x.png", &interaction);
                assert!(!r.errors.iter().any(|e| e.contains("not available")), "{id}: {:?}", r.errors);
            }
        }
    }

    #[test]
    fn instances_snapshot_and_overlay_cover_image_hosts() {
        use crate::instances::{DestinationInstance, apply_instance_to_config, snapshot_settings_from_config};
        let mut populated = UploadersConfig::default();
        populated.flickr_oauth_info = Some(OAuthInfo::with_user_token("ck", "cs", "ut", "us"));
        populated.flickr_settings.direct_link = false;
        populated.flickr_settings.title = Some("Instance Shot".into());
        populated.image_shack_settings.is_public = true;
        populated.image_shack_settings.thumbnail_width = 512;
        populated.chevereto_uploader = CheveretoUploader {
            upload_url: Some("https://img.example.com/api/1/upload".into()),
            api_key: Some("k".into()),
        };
        populated.chevereto_direct_url = false;
        populated.vgyme_user_key = "vgy-k".into();

        // Base config has default host settings and only OAuth tokens (whose secrets are skipped on JSON serialize).
        let mut base = UploadersConfig::default();
        base.flickr_oauth_info = populated.flickr_oauth_info.clone();

        let apply = |uploader: &str| {
            let settings = snapshot_settings_from_config(uploader, &populated);
            let inst = DestinationInstance {
                id: format!("id-{uploader}"),
                name: uploader.into(),
                uploader: uploader.into(),
                settings,
                accepts: vec![],
                secret_ref: None,
            };
            apply_instance_to_config(&base, &inst).0
        };

        let is_cfg = apply("ImageShack");
        assert!(is_cfg.image_shack_settings.is_public);
        assert_eq!(is_cfg.image_shack_settings.thumbnail_width, 512);

        let fl_cfg = apply("Flickr");
        assert!(!fl_cfg.flickr_settings.direct_link);
        assert_eq!(fl_cfg.flickr_settings.title.as_deref(), Some("Instance Shot"));
        assert_eq!(fl_cfg.flickr_oauth_info, base.flickr_oauth_info);

        let ch_cfg = apply("Chevereto");
        assert_eq!(ch_cfg.chevereto_uploader, populated.chevereto_uploader);
        assert!(!ch_cfg.chevereto_direct_url);
        assert_eq!(ch_cfg.flickr_oauth_info, base.flickr_oauth_info);

        let vg_cfg = apply("Vgyme");
        assert_eq!(vg_cfg.vgyme_user_key, "vgy-k");
        assert_eq!(vg_cfg.flickr_oauth_info, base.flickr_oauth_info);
    }
}
