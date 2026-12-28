//! GitHub Gist OAuth 2.0 text uploader (`ShareX.UploadersLib/TextUploaders/GitHubGist.cs`).

use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method};
use crate::oauth::OAuth2Info;
use crate::result::UploadResult;
use crate::url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_API_URL: &str = "https://api.github.com";
pub const AUTHORIZE_URL: &str = "https://github.com/login/oauth/authorize";
pub const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";

#[derive(Serialize)]
struct GistUpload<'a> {
    description: &'a str,
    public: bool,
    files: BTreeMap<&'a str, GistUploadFile<'a>>,
}

#[derive(Serialize)]
struct GistUploadFile<'a> {
    content: &'a str,
}

#[derive(Deserialize)]
struct GistResponse {
    html_url: Option<String>,
    files: Option<BTreeMap<String, GistResponseFile>>,
}

#[derive(Deserialize)]
struct GistResponseFile {
    raw_url: Option<String>,
}

/// Uploads `text` as `file_name` to GitHub Gist (`GitHubGist.UploadTextCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, text: &str, file_name: &str) -> UploadResult {
    upload_with_auth(job, config, config.gist_oauth2_info.as_ref(), text, file_name, None)
}

/// Uploads to GitHub Gist with an explicit [`OAuth2Info`] and optional API base URL override.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&OAuth2Info>,
    text: &str,
    file_name: &str,
    api_override: Option<&str>,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(access_token) = auth.and_then(|a| a.token.as_ref()).map(|t| t.access_token.as_str()).filter(|t| !t.is_empty()) else {
        result.errors.push(crate::services::login_required("GitHub Gist"));
        return result;
    };
    if text.is_empty() || file_name.is_empty() {
        return result;
    }

    let base = api_override
        .filter(|u| !u.is_empty())
        .or_else(|| (!config.gist_custom_url.is_empty()).then_some(config.gist_custom_url.as_str()))
        .unwrap_or(DEFAULT_API_URL);
    let endpoint = url::combine(base, "gists");

    let mut files = BTreeMap::new();
    files.insert(file_name, GistUploadFile { content: text });
    let payload = GistUpload { description: "", public: config.gist_publish_public, files };
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    let headers = vec![
        ("Authorization".to_string(), format!("token {access_token}")),
        ("Accept".to_string(), "application/json".to_string()),
    ];

    let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        &endpoint,
        &headers,
        Body::json(body),
    ) else {
        return result;
    };
    result.set_response(&resp);
    result.is_success = resp.is_success();
    if !resp.is_success() {
        return result;
    }

    if let Ok(parsed) = serde_json::from_str::<GistResponse>(&resp.text) {
        if config.gist_raw_url {
            if let Some(files_map) = parsed.files {
                let raw = files_map
                    .get(file_name)
                    .and_then(|f| f.raw_url.as_deref())
                    .or_else(|| files_map.values().next().and_then(|f| f.raw_url.as_deref()));
                if let Some(raw_url) = raw {
                    result.url = raw_url.to_string();
                }
            }
        } else if let Some(html_url) = parsed.html_url {
            result.url = html_url;
        }
    }
    result
}
